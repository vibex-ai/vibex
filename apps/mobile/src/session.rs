//! The session shell's service: sessions, a transcript and the composer over
//! the connected runtime.
//!
//! It speaks the backend traits directly (`vibex-backend`): list sessions,
//! fetch a session's timeline, fetch its runtime selection and send a message.
//! The rows are the shared projection `vibex-desktop-model` computes, so the
//! phone shows what the desktop shows for the same timeline.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use base64::Engine as _;
use nsh_core::element::ImageSrc;
use nsh_core::picker::{FilePickRequest, PickRequest, PickedStatus};
use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;
use nsh_core::storage::Storage;
use tokio::{
    sync::{Notify, mpsc},
    task::AbortHandle,
};
use vibex_backend::{
    AgentBackend, BackendError, BackendErrorKind, BackendEvent, BackendProjection, BackendResult,
    BotBackend, FileBackend, GitBackend, MutationRequest, SidebarBackend, TerminalBackend,
    TerminalFrameBatch, TerminalFrameSubscription, WorkspaceBackend, WorkspaceSummary,
};
use vibex_core::{
    AgentCommandDiscoverRequest, AgentCommandEntry, AgentCommandExecuteRequest,
    AgentCommandExecuteStatus, AgentCommandExecutionBehavior, AgentCommandSourceKind,
    AgentCommandTrigger, AgentGoalControlRequest, AgentId, AgentNotificationKind, AgentSession,
    AgentSessionRuntimeSelectionState, AgentSessionState, AgentTokenUsage, ApprovalResponder,
    ContinueAgentTurnRequest, CreateAgentSessionRequest, DelegationTaskPhase,
    ElicitationAnswerValue, ElicitationField, ElicitationFieldKind, ElicitationRequest,
    ElicitationRequestStatus, ElicitationResolution, ElicitationResolutionAction,
    FetchTimelineItemRequest, FetchTimelineRequest, FilePreviewKind, FileReadRequest,
    FileSearchRequest, FileTreeRequest, ForkAgentSessionRequest, GitBranchCheckoutRequest,
    GitChangeKind, GitCommitDetailRequest, GitCommitRequest, GitDiffRequest, GitHistoryRequest,
    GitManagedWorktreeRecord, GitManagedWorktreeStatus, GitRemoteActionKind,
    GitRemoteActionRequest, GitStageRequest, GitStatusSummary, GitWorktreeArchiveRequest,
    GitWorktreeConflictResolveRequest, GitWorktreeConflictVersion, GitWorktreeCreateRequest,
    GitWorktreeDiscardRequest, GitWorktreeMergeRequest, GitWorktreeOperationRequest,
    GitWorktreeOperationStatus, GitWorktreeRestoreRequest, GoalAction, GoalPhase,
    MessageAttachment, MessageProvenance, OpenWorkspaceRequest, PermissionRequest,
    PermissionRequestStatus, PermissionResolution, PermissionResponseKind, PlanStepStatus,
    ProjectId, RemoteServerKind, RemoteSidebarHierarchyMode, RemoteSidebarItemKind,
    RemoteSidebarNewSessionLocation, RemoteSidebarOrganizationMutation,
    RemoteSidebarOrganizationSnapshot, RenameAgentSessionRequest, RequestId,
    ResolveElicitationRequest, ResolvePermissionRequest, RuntimeModelSelection,
    RuntimeOptionAvailability, RuntimeSelectionInteraction, SendAgentMessageRequest,
    SendBotMessageRequest, SessionRuntimeFeatureKind, SessionRuntimeOption,
    SessionRuntimeOptionCatalog, SessionRuntimeSelection, SetDesiredAgentSessionRuntimeRequest,
    TeamSnapshotRequest, TeamTaskAction, TeamTaskControlRequest, TerminalCreateRequest, TerminalId,
    TerminalResizeRequest, TerminalSession, TerminalStatus, TerminalWriteRequest, TimelinePage,
    TimelinePayload, UserMessageDelivery, VibexSessionId, VibexUseMention, VibexUseRef,
    WorkspaceId, unix_timestamp_ms,
};
use vibex_desktop_model::{
    FileIconKind, FileTreeLoadState, FileTreeProjection, GitPathSelectionState, GitQueryKind,
    GitTreeRowKind, GitWorkbenchState, NewSessionLocation, ReasoningDisplayMode,
    SidebarHierarchyMode, SidebarOrganizationView, SidebarProjectAppearance, SidebarProjectLogo,
    SidebarProjectLogoColor, TimelineConversationTurn, TimelineModel, TimelineRow, TimelineRowKind,
};
use vibex_mobile_pairing::MobileCredentialBundle;
use vibex_mobile_ui::screens::terminal::{Terminal, TerminalApi, TerminalSessionStopped};
use vibex_mobile_ui::{
    copy,
    screens::connecting::ConnectionState,
    screens::files::{
        FileEntry, FileGlyph, FilePreview, FilePreviewKindView, FileSearchRow, SearchOptions,
    },
    screens::git::{
        BranchRow, CommitDetailPreview, CommitRow, GitChangeRow, GitDiffPreview, GitRemoteActivity,
        WorktreeConflictRow, WorktreeOperationRow, WorktreeRow,
    },
    screens::new_session::{
        DirectoryEntry, NewSessionFilingChoice, NewSessionFilingTarget, ProjectBrowserHost,
        WorkspaceChoice,
    },
    screens::session::{
        ActivityDetail, ActivityGlyph, ActivityView, AttachmentItem, CommandEntry,
        ComposerHistoryEntry, ConversationState, EntryKind, GoalControl, GoalPhaseView, GoalView,
        MessageDelivery, PaletteStatus, PendingPermission, PendingQuestion, PermissionChoice,
        PermissionOption, PlanStepState, PlanStepView, PlanView, PredictedInputView,
        QuestionAnswer, QuestionField, QuestionFieldKind, QuestionOption, QuestionResponse,
        QueuedMessageView, RuntimeChoiceView, RuntimeFeatureView, RuntimeOptionView,
        RuntimePickerHost, RuntimeSummaryView, ScheduledSendView, SessionHost, SessionState,
        SessionSummary, SessionTerminalHost, SidebarRowKind, SidebarRowView, SidebarSectionKind,
        SidebarSectionView, SidebarSessionFilter, SidebarSessionFilters, SidebarSessionSortMode,
        SidebarTree, TimelineEntry, TokenUsageView, TurnFileChange, VoiceComposerHost,
        mention_query, skill_query, slash_query,
    },
    screens::team::TeamTaskView,
    screens::terminal::TerminalChoice,
};
use vibex_ui::{
    timeline::{self as activity, Activity, ActivityKind, ActivitySummary},
    tool_detail,
};

use crate::{pairing::error_text, runtime_prefs::RuntimePreferences, sidebar};

/// Fallback item count when a timeline read is not bounded by a turn window.
const TIMELINE_LIMIT: u32 = 200;

/// How many whole turns one mobile timeline page asks for.
///
/// Matches desktop's turn-windowed reads so a running or tool-heavy turn does
/// not crowd out earlier turns behind a fixed 200-item tail slice.
const MOBILE_TIMELINE_TURN_WINDOW: u32 = 8;

/// Maximum extra backward pages walked to align a mid-turn cut onto a turn start.
const MOBILE_TIMELINE_WINDOW_TURN_ALIGN_PAGES: usize = 4;

/// Hard cap on items accumulated while aligning a window onto a turn boundary.
const MOBILE_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS: usize = 4_000;

/// How long a session's first page may take before the page says so.
///
/// A remote runtime behind a link that stopped answering leaves the fetch
/// pending forever; without a bound the page keeps its loading hint up and the
/// reader has no way back but to leave the session.
// Slightly longer than `RemoteTimeoutClass::Standard` (30s) so an in-flight
// timeline download over a constrained Relay link finishes or reports the
// transport's own timeout cleanly instead of being aborted mid-transfer.
const OPEN_TIMEOUT: Duration = Duration::from_secs(35);

/// How long one folder in the project picker may take to list.
///
/// Same failure as [`OPEN_TIMEOUT`], with a worse symptom: the picker's busy
/// flag gates every press, so a browse that never returns leaves every folder
/// dead and the sheet saying "Loading…".
const BROWSE_TIMEOUT: Duration = Duration::from_secs(15);

/// How long one directory in the file tree may take to list.
///
/// A directory whose listing never returns keeps its row on a spinner for
/// good, and the row cannot be pressed again while it is loading. Bounding it
/// turns the wait into a failure the row reports and can retry.
const FILE_TREE_LOAD_TIMEOUT: Duration = Duration::from_secs(20);

/// How many commits one page of the history asks for.
///
/// The surface appends the next page as the reader scrolls, so a smaller page
/// opens faster and still walks the whole history.
const GIT_HISTORY_PAGE: u32 = 40;

/// Where the per-session composer drafts are kept.
const DRAFTS_KEY: &str = "vibex.mobile.drafts.v1";
/// Where the newest transcript window of the last few sessions is kept.
const TIMELINE_CACHE_KEY: &str = "vibex.mobile.timeline.v1";
/// Where the sessions the reader pinned are kept.
const PINS_KEY: &str = "vibex.mobile.pins.v1";
/// At most this many conversations are cached on disk.
const TIMELINE_CACHE_SESSIONS: usize = 12;

/// Maximum sessions kept warm in memory across session switches.
const SESSION_MEMORY_CACHE_LIMIT: usize = 24;

/// Maximum workspaces whose file tree and Git state are kept warm in memory.
const WORKSPACE_MEMORY_CACHE_LIMIT: usize = 8;

/// Maximum read-only text/markdown file previews kept in memory.
const FILE_PREVIEW_CACHE_LIMIT: usize = 12;

/// Largest single text preview cached in memory (bytes).
const FILE_PREVIEW_CACHE_MAX_ITEM_BYTES: usize = 256 * 1024;

/// Maximum immutable Git commit detail previews kept in memory.
const COMMIT_DETAIL_CACHE_LIMIT: usize = 16;

/// Maximum forward pages read during an incremental timeline delta sync before
/// falling back to the newest turn window.
const MOBILE_TIMELINE_DELTA_MAX_PAGES: usize = 3;

/// Maximum items accumulated during an incremental timeline delta sync before
/// falling back to the newest turn window.
const MOBILE_TIMELINE_DELTA_MAX_ITEMS: usize = 600;

/// One session's cached transcript window (persisted on disk).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedTimeline {
    saved_at_ms: i64,
    has_older: bool,
    #[serde(default)]
    leading_turn_start: Option<vibex_core::TimelineTurnStart>,
    items: Vec<vibex_core::TimelineItem>,
}

/// Full in-memory snapshot of a recently visited session so switching sessions
/// renders immediately and only fetches incremental deltas.
#[derive(Clone)]
struct CachedSessionState {
    touched_at_ms: i64,
    has_older: bool,
    leading_turn_start: Option<vibex_core::TimelineTurnStart>,
    items: Vec<vibex_core::TimelineItem>,
    needs_authoritative_refetch: bool,
    has_live_gap: bool,
    synced_updated_at_ms: Option<i64>,
    row_details: ActivityDetailsCache,
    expanded_rows: BTreeSet<String>,
    turn_disclosures: BTreeMap<String, bool>,
    runtime_state: Option<AgentSessionRuntimeSelectionState>,
    runtime_stale: bool,
    token_usage: Option<TokenUsageView>,
}

/// Workspace-scoped file tree and Git state kept warm across session switches.
#[derive(Clone)]
struct CachedWorkspaceState {
    touched_at_ms: i64,
    file_tree: FileTreeProjection,
    files_tree_stale: bool,
    git_model: GitWorkbenchState,
    git_branch: Option<SharedString>,
    git_totals: (u32, u32),
    git_branches: Vec<BranchRow>,
    git_history: Vec<CommitRow>,
    git_history_more: bool,
    git_status_stale: bool,
    git_branches_stale: bool,
    git_history_stale: bool,
}

#[derive(Clone)]
struct CachedFilePreview {
    touched_at_ms: i64,
    preview: FilePreview,
}

#[derive(Clone)]
struct CachedCommitDetail {
    touched_at_ms: i64,
    detail: CommitDetailPreview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimelineReloadMode {
    Incremental,
    Full,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MobileTimelineResume {
    after_sequence: i64,
    verify_first: Option<(i64, vibex_core::TimelineItemId)>,
    max_items: usize,
}

#[derive(Clone, Debug)]
enum TimelineFetchOutcome {
    Full(TimelinePage),
    Delta {
        after_sequence: i64,
        items: Vec<vibex_core::TimelineItem>,
    },
}

/// Summary of the current Agent/session state mirrored onto the Android
/// floating status capsule.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapsuleStatusSnapshot {
    pub state: &'static str,
    pub summary: String,
    pub session_id: Option<String>,
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
impl CapsuleStatusSnapshot {
    pub fn idle() -> Self {
        Self {
            state: "idle",
            summary: String::new(),
            session_id: None,
        }
    }
}

/// The wait before the first reconnect attempt, and its ceiling.
const RECONNECT_MIN_MS: u64 = 500;
const RECONNECT_MAX_MS: u64 = 15_000;

/// How often an idle connection is pinged.
///
/// Well under the shortest idle timeout a carrier NAT or a home router is
/// likely to use, and under the runtime's own thirty-second request timeout, so
/// a dead link is found by a ping rather than by a request that mattered.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);

/// Shorter liveness-probe timeout used right after returning to the foreground.
///
/// Periodic idle heartbeats keep the transport's 45s budget so they never tear
/// down a link behind a slow RPC, whereas an explicit resume probe checks
/// whether a backgrounded TCP mapping silently died and must fail over fast.
const RESUME_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Coalescing window for bursty session-list refreshes triggered by projection
/// invalidation or lag events.
const REFRESH_COALESCE_DELAY: Duration = Duration::from_millis(200);

/// Backoff before retrying a session-list refresh after a transient RPC timeout
/// or concurrency limit on an otherwise open WebSocket.
const REFRESH_TRANSIENT_RETRY_DELAY: Duration = Duration::from_secs(2);

/// Whether a backend error leaves a mutation's outcome uncertain (the request
/// may already have reached the desktop authority before the link dropped).
fn is_unknown_mutation_error(error: &BackendError) -> bool {
    matches!(
        error.code.as_str(),
        "remote_rpc_timeout"
            | "remote_rpc_result_unknown"
            | "remote_socket_write_failed"
            | "remote_socket_write_timeout"
    )
}

/// Whether a reconciliation read/retry failed due to a transient or offline
/// transport error and should be retried rather than treated as a permanent
/// failure.
fn is_retryable_reconcile_error(error: &BackendError) -> bool {
    error.kind == BackendErrorKind::Offline
        || is_unknown_mutation_error(error)
        || is_transient_rpc_error(error)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkspaceReloadPolicy {
    /// Always fetch workspaces alongside sessions.
    Always,
    /// Fetch workspaces when empty or marked stale.
    IfStale,
    /// Skip fetching workspaces when cached records already exist (even if
    /// marked stale for the new-session sheet), falling back only when a
    /// returned session references an unknown workspace.
    OnUnknownOnly,
}

/// How an unknown-outcome send should be reconciled against the desktop
/// authority once the connection is live again.
#[derive(Clone)]
enum UnknownSendReconcileMode {
    /// Query `GetMessageSubmission` (via `resolve_unknown_mutation` /
    /// `agent_message_submission`), falling back to a timeline check if the
    /// query operation is unsupported.
    Submission {
        request_id: vibex_core::RequestId,
        message_idempotency_key: String,
    },
    /// Check the authoritative session timeline after `baseline_sequence`
    /// directly (used for bot messages and slash commands that do not register
    /// a `GetMessageSubmission` record).
    TimelineOnly,
}

/// Result of sending a message and optionally fetching the trailing timeline.
///
/// Keeps the send result separate from the follow-up timeline fetch so a
/// network drop during refetch never treats a confirmed send as failed or
/// puts the already-sent text back into the composer.
enum SendAndRefetchOutcome {
    /// The authority accepted the message; the follow-up timeline read may
    /// still have failed if the app backgrounded right after send.
    Sent {
        timeline: BackendResult<TimelineFetchOutcome>,
    },
    /// The send RPC itself did not return a confirmed success.
    SendFailed {
        error: BackendError,
        /// Present when the send ended with an unknown-result transport error
        /// and can be reconciled against the authority after reconnect.
        unknown_reconcile: Option<UnknownSendReconcileMode>,
    },
}

/// An in-flight message send whose RPC ended with an unknown outcome (e.g. the
/// app backgrounded mid-flight). Kept off the composer until reconnect queries
/// the authority so already-sent text is never restored into the input box.
#[derive(Clone)]
struct PendingUnknownSend {
    reconcile_mode: UnknownSendReconcileMode,
    session_id: String,
    composer_snapshot: Option<(String, Vec<AttachmentItem>)>,
    baseline_sequence: Option<i64>,
    pending_token: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingSidebarSendKind {
    Queued,
    Scheduled,
}

/// A queued or scheduled send whose sidebar mutation ended with an unknown
/// outcome. Reconciled against the refreshed sidebar snapshot after reconnect
/// before deciding whether to restore the composer draft.
#[derive(Clone)]
struct PendingUnknownSidebarSend {
    session_id: String,
    text: String,
    raw_draft: String,
    raw_attachments: Vec<AttachmentItem>,
    baseline_sequence: Option<i64>,
    kind: PendingSidebarSendKind,
}

/// A new-session creation whose `create_session` RPC ended with an unknown
/// outcome. Reconciled on reconnect against the authority's session list (or
/// retried once with the same idempotency key) so switching away right after
/// tapping Create does not drop the session or strand an empty session.
#[derive(Clone)]
struct PendingUnknownSessionCreate {
    session_id: VibexSessionId,
    request: CreateAgentSessionRequest,
    idempotency_key: String,
    draft: NewSessionDraft,
    selection: SessionRuntimeSelection,
    raw_new_prompt: String,
    raw_new_attachments: Vec<AttachmentItem>,
    pending_token: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmissionReconcileDecision {
    ConfirmedAccepted,
    ConfirmedAbsent,
    RetryLater,
    FallbackTimelineCheck,
}

/// Classifies the authoritative `GetMessageSubmission` answer for an
/// unknown-outcome send so the mobile client only restores the composer when
/// the server confirms the message was not accepted.
fn classify_submission_reconcile(
    result: &BackendResult<vibex_core::MessageSubmissionState>,
) -> SubmissionReconcileDecision {
    match result {
        Ok(state) => {
            if state.user_message_timeline_item_id.is_some() {
                return SubmissionReconcileDecision::ConfirmedAccepted;
            }
            match state.status {
                vibex_core::MessageSubmissionStatus::Failed
                | vibex_core::MessageSubmissionStatus::Cancelled => {
                    SubmissionReconcileDecision::ConfirmedAbsent
                }
                vibex_core::MessageSubmissionStatus::AwaitingRuntime
                | vibex_core::MessageSubmissionStatus::ReadyToDispatch
                | vibex_core::MessageSubmissionStatus::AboutToPrompt
                | vibex_core::MessageSubmissionStatus::Dispatched
                | vibex_core::MessageSubmissionStatus::Completed
                | vibex_core::MessageSubmissionStatus::AmbiguousPromptDispatch => {
                    SubmissionReconcileDecision::ConfirmedAccepted
                }
            }
        }
        Err(error) => {
            if error.code == "message_submission_not_found" {
                SubmissionReconcileDecision::ConfirmedAbsent
            } else if is_retryable_reconcile_error(error) {
                SubmissionReconcileDecision::RetryLater
            } else {
                SubmissionReconcileDecision::FallbackTimelineCheck
            }
        }
    }
}

fn sidebar_snapshot_confirms_send(
    snapshot: &RemoteSidebarOrganizationSnapshot,
    entry: &PendingUnknownSidebarSend,
) -> bool {
    snapshot.queued_sends.iter().any(|send| {
        send.session_id == entry.session_id
            && send.text == entry.text
            && match entry.kind {
                PendingSidebarSendKind::Scheduled => send.scheduled_at_ms.is_some(),
                PendingSidebarSendKind::Queued => true,
            }
    })
}

/// A user message the composer is replacing.
#[derive(Clone, Debug)]
struct EditState {
    user_sequence: i64,
    expected_end_sequence: i64,
}

/// The session shell's state and actions.
#[derive(Clone)]
pub struct SessionService {
    /// The credential's host id, for the app's runtime bookkeeping.
    bundle_host_id: Rc<String>,
    /// The concrete client, for the one call the traits do not expose:
    /// establishing the route before the first operation.
    web: Arc<vibex_remote_client::WebRemoteBackend>,
    backend: Arc<dyn AgentBackend>,
    terminal_backend: Arc<dyn TerminalBackend>,
    file_backend: Arc<dyn FileBackend>,
    git_backend: Arc<dyn GitBackend>,
    workspace_backend: Arc<dyn WorkspaceBackend>,
    sidebar_backend: Arc<dyn SidebarBackend>,
    bots: crate::bot::BotController,
    sidebar_sync: Rc<futures_util::lock::Mutex<()>>,
    sidebar_snapshot: Rc<RefCell<RemoteSidebarOrganizationSnapshot>>,
    sidebar_collapsed: Rc<RefCell<sidebar::LocalSidebarCollapseState>>,
    sidebar_session_filters: Signal<SidebarSessionFilters>,
    sidebar_session_sort: Signal<SidebarSessionSortMode>,
    sidebar_view: Signal<SidebarOrganizationView>,
    sidebar_detailed: Signal<bool>,
    sidebar_mode_pending: Rc<Cell<Option<bool>>>,
    sidebar_mode_request: Rc<Cell<u64>>,
    sidebar_sections: Signal<Vec<SidebarSectionView>>,
    folder_open: Signal<bool>,
    folder_name: Signal<String>,
    folder_parent: Signal<Option<String>>,
    folder_scope: Signal<(Option<String>, Option<String>)>,
    move_open: Signal<Option<String>>,
    sessions: Signal<Vec<SessionSummary>>,
    session_records: Signal<Vec<AgentSession>>,
    active: Signal<Option<String>>,
    pinned: Signal<Vec<String>>,
    unread: Signal<Vec<String>>,
    auto_continue_sessions: Signal<Vec<String>>,
    timeline: Signal<Vec<TimelineEntry>>,
    conversation: Signal<ConversationState>,
    draft: Signal<String>,
    sending: Signal<bool>,
    error: Signal<Option<SharedString>>,
    runtime: Signal<Option<SharedString>>,
    pending: Signal<Option<PendingPermission>>,
    question: Signal<Option<PendingQuestion>>,
    /// The question the card shows, kept for typed submissions.
    question_request: Rc<RefCell<Option<ElicitationRequest>>>,
    ui_surface: Signal<Option<vibex_mobile_ui::ui::smart_card::SmartCardModel>>,
    /// Prefetched sandboxed HTML documents for inline timeline rendering, keyed by `"{surface_id}:{revision}"`.
    ui_surface_html_cache: Rc<RefCell<BTreeMap<String, String>>>,
    /// Surface keys currently being prefetched for inline HTML rendering.
    ui_surface_html_loading: Rc<RefCell<BTreeSet<String>>>,
    commands: Signal<Vec<CommandEntry>>,
    commands_status: Signal<PaletteStatus>,
    commands_scope: Rc<RefCell<Option<PaletteScope>>>,
    commands_in_flight: Rc<RefCell<Option<PaletteScope>>>,
    commands_generation: Rc<Cell<u64>>,
    /// What the `/` read answered, kept so a prefix the reader left and came
    /// back to fills the palette again without a second request.
    commands_catalog: Rc<RefCell<Vec<CommandEntry>>>,
    mentions: Signal<Vec<CommandEntry>>,
    mentions_status: Signal<PaletteStatus>,
    mentions_scope: Rc<RefCell<Option<(PaletteScope, String)>>>,
    mentions_in_flight: Rc<RefCell<Option<(PaletteScope, String)>>>,
    mentions_generation: Rc<Cell<u64>>,
    mentions_catalog: Rc<RefCell<Vec<CommandEntry>>>,
    skills: Signal<Vec<CommandEntry>>,
    skills_status: Signal<PaletteStatus>,
    skills_scope: Rc<RefCell<Option<PaletteScope>>>,
    skills_in_flight: Rc<RefCell<Option<PaletteScope>>>,
    skills_generation: Rc<Cell<u64>>,
    skills_catalog: Rc<RefCell<Vec<CommandEntry>>>,
    /// The raw entries behind the palettes, for arming a command or reference.
    entry_catalog: Rc<RefCell<BTreeMap<String, AgentCommandEntry>>>,
    armed_command: Rc<RefCell<Option<AgentCommandEntry>>>,
    armed_mentions: Rc<RefCell<Vec<(String, VibexUseMention)>>>,
    new_armed_command: Rc<RefCell<Option<AgentCommandEntry>>>,
    new_armed_mentions: Rc<RefCell<Vec<(String, VibexUseMention)>>>,
    session_terminal_visible: Signal<bool>,
    session_terminal_title: Signal<Option<SharedString>>,
    session_terminal_error: Signal<Option<SharedString>>,
    session_terminal_ref: ComponentRef<Terminal>,
    session_terminal_id: Signal<Option<String>>,
    session_terminal_busy: Signal<bool>,
    session_terminal_output_revision: Signal<u64>,
    session_terminal_stopped: Signal<Option<TerminalSessionStopped>>,
    session_terminal_restarting: Signal<bool>,
    session_terminal_size: Rc<Cell<Option<(u16, u16)>>>,
    session_terminal_tx: Rc<RefCell<Option<mpsc::Sender<TerminalCommand>>>>,
    session_terminal_stream: Rc<RefCell<Option<AbortHandle>>>,
    session_terminal_writer: Rc<RefCell<Option<AbortHandle>>>,
    session_terminal_generation: Rc<Cell<u64>>,
    session_terminal_session_id: Rc<RefCell<Option<String>>>,
    terminal_open: Signal<bool>,
    terminal_visible: Signal<bool>,
    terminal_title: Signal<Option<SharedString>>,
    terminal_error: Signal<Option<SharedString>>,
    terminal_ref: ComponentRef<Terminal>,
    terminal_id: Signal<Option<String>>,
    terminal_busy: Signal<bool>,
    terminal_output_revision: Signal<u64>,
    terminal_size: Rc<Cell<(u16, u16)>>,
    terminal_tx: Rc<RefCell<Option<mpsc::Sender<TerminalCommand>>>>,
    terminal_stream: Rc<RefCell<Option<AbortHandle>>>,
    terminal_writer: Rc<RefCell<Option<AbortHandle>>>,
    terminal_choices: Signal<Vec<TerminalChoice>>,
    /// Bumped when the terminal closes, so its stream stops writing.
    terminal_generation: Rc<Cell<u64>>,
    files_open: Signal<bool>,
    file_tree: Rc<RefCell<FileTreeProjection>>,
    file_read_run: Rc<Cell<u64>>,
    file_search_run: Rc<Cell<u64>>,
    workbench_generation: Rc<Cell<u64>>,
    files_entries: Signal<Vec<FileEntry>>,
    /// Whether the reader asked for the whole tree to be open, so folders a
    /// read reveals keep opening as they arrive.
    expanding_all: Rc<Cell<bool>>,
    files_search: Signal<Vec<FileSearchRow>>,
    files_searching: Signal<bool>,
    files_path: Signal<Option<String>>,
    files_preview: Signal<Option<FilePreview>>,
    files_error: Signal<Option<SharedString>>,
    files_workspace: Rc<RefCell<Option<WorkspaceId>>>,
    git_open: Signal<bool>,
    git_model: Rc<RefCell<GitWorkbenchState>>,
    git_branch: Signal<Option<SharedString>>,
    git_totals: Signal<(u32, u32)>,
    git_changes: Signal<Vec<GitChangeRow>>,
    git_diff: Signal<Option<GitDiffPreview>>,
    git_error: Signal<Option<SharedString>>,
    git_selected: Signal<Vec<String>>,
    git_message: Signal<String>,
    git_committing: Signal<bool>,
    git_amend: Signal<bool>,
    git_push_after: Signal<bool>,
    git_remote_busy: Signal<Option<GitRemoteActivity>>,
    git_branches: Signal<Vec<BranchRow>>,
    git_branch_menu: Signal<bool>,
    git_history_ref: Rc<RefCell<Option<String>>>,
    worktrees: Signal<Vec<WorktreeRow>>,
    worktree_menu: Signal<bool>,
    worktree_busy: Signal<bool>,
    worktree_error: Signal<Option<SharedString>>,
    worktree_operations: Signal<Vec<WorktreeOperationRow>>,
    worktree_records: Rc<RefCell<Vec<GitManagedWorktreeRecord>>>,
    git_history: Signal<Vec<CommitRow>>,
    git_show_history: Signal<bool>,
    /// Whether the history has more pages, and a page is being read.
    git_history_more: Signal<bool>,
    git_history_loading: Signal<bool>,
    /// The commit search, run against the whole history rather than the page.
    git_history_query: Signal<String>,
    git_commit_detail: Signal<Option<CommitDetailPreview>>,
    attachments: Signal<Vec<AttachmentItem>>,
    /// Makes each picked attachment's id unique for the composer.
    attachment_seq: Rc<Cell<u64>>,
    session_actions: Signal<Option<String>>,
    session_rename: Signal<String>,
    session_busy: Signal<bool>,
    auto_continue_paused: Signal<Vec<String>>,
    scheduled_sends: Signal<Vec<ScheduledSendView>>,
    new_session_open: Signal<bool>,
    /// The turn a just-created session is waiting on, drawn before the runtime
    /// has answered.
    ///
    /// Creating a session goes to the paired computer, and over a link that is
    /// still pairing that takes a while. The reader has already sent their
    /// first message by then, so the page shows it at once with a working
    /// header over it, and the runtime's own rows replace it when they arrive.
    pending_turn: Signal<Option<PendingTurn>>,
    pending_turn_seq: Rc<Cell<u64>>,
    /// Synthetic drawer row for a newly created session while `create_session`
    /// is still in flight, so a background `reload_sessions` cannot drop it or
    /// switch the active page away before the desktop answers.
    pending_created_session: Rc<RefCell<Option<SessionSummary>>>,
    /// Per-turn `virtual_list` render keys adopted from optimistic pending turns
    /// for the active session, cleared when switching sessions.
    adopted_turn_keys: Rc<RefCell<BTreeMap<String, AdoptedTurnKeys>>>,
    new_workspaces: Signal<Vec<WorkspaceChoice>>,
    new_runtime_options: Rc<RefCell<Vec<SessionRuntimeOption>>>,
    new_runtime_selection: Rc<RefCell<Option<SessionRuntimeSelection>>>,
    /// Bumped whenever the reader changes the new-session runtime so an
    /// in-flight catalogue refresh cannot overwrite their choice.
    new_runtime_edit_gen: Rc<Cell<u64>>,
    new_runtime_summary: Signal<Option<RuntimeSummaryView>>,
    new_runtime_option_views: Signal<Vec<RuntimeOptionView>>,
    new_runtime_reasoning: Signal<Vec<RuntimeChoiceView>>,
    new_runtime_modes: Signal<Vec<RuntimeChoiceView>>,
    new_runtime_features: Signal<Vec<RuntimeFeatureView>>,
    new_runtime_open: Signal<bool>,
    new_workspace: Signal<Option<String>>,
    new_worktree_branch: Signal<String>,
    new_base_ref: Signal<String>,
    project_dirs: Signal<Vec<DirectoryEntry>>,
    project_browser_open: Signal<bool>,
    project_dir_path: Signal<Option<String>>,
    project_dir_parent: Signal<Option<String>>,
    /// The directories the runtime offers as starting points. A device with
    /// full control sees the host's own roots here; a read-only one sees only
    /// the paths it is allowed to browse.
    project_roots: Signal<Vec<String>>,
    project_busy: Signal<bool>,
    project_error: Signal<Option<SharedString>>,
    new_title: Signal<String>,
    new_prompt: Signal<String>,
    new_attachments: Signal<Vec<AttachmentItem>>,
    /// Folders and session groups offered on the new-session page, in sidebar order.
    new_filing_choices: Signal<Vec<NewSessionFilingChoice>>,
    /// The folder or session group a newly created session is filed into once the
    /// runtime answers (`None` files it at the project root).
    new_session_filing: Signal<Option<NewSessionFilingTarget>>,
    /// The new-session page is working: a create, or the read of the choices
    /// it needs. The page's own controls read this.
    new_busy: Signal<bool>,
    /// A create from the page is in flight, kept apart from the choices read
    /// so one finishing cannot report the other done.
    new_creating: Rc<Cell<bool>>,
    /// A read of the page's choices is in flight.
    new_choices_busy: Rc<Cell<bool>>,
    /// The read that owns the page's choices. Asking for the page again
    /// supersedes an earlier read, which then writes nothing.
    new_choices_gen: Rc<Cell<u64>>,
    new_error: Signal<Option<SharedString>>,
    workspace_records: Signal<Vec<WorkspaceSummary>>,
    resolving: Signal<bool>,
    /// The session's projection, kept for the live stream to append to.
    model: Rc<RefCell<TimelineModel>>,
    /// Where the connection to the runtime stands.
    connection: Signal<ConnectionState>,
    /// Why the last connection attempt failed, when it did.
    connection_error: Signal<Option<SharedString>>,
    /// Whether the transcript has older history, and a read of it is running.
    has_older: Signal<bool>,
    loading_older: Signal<bool>,
    /// The service lives until its runtime is replaced.
    alive: Rc<Cell<bool>>,
    /// A retry asked for by the page, consumed by the connection loop.
    retry_now: Rc<Cell<bool>>,
    /// An immediate liveness probe requested on foreground resume while Online.
    probe_now: Rc<Cell<bool>>,
    /// Wakes `connection_loop` promptly on manual retry, foreground resume, or shutdown.
    connection_wake: Arc<Notify>,
    /// Single-flight + dirty flags coalescing bursty `refresh()` calls.
    refresh_in_flight: Rc<Cell<bool>>,
    refresh_dirty: Rc<Cell<bool>>,
    refresh_retry_scheduled: Rc<Cell<bool>>,
    /// Single-flight + dirty flags coalescing duplicate `reload(session_id)` calls.
    reload_in_flight: Rc<RefCell<Option<String>>>,
    reload_dirty: Rc<Cell<bool>>,
    /// Promotes a coalesced trailing reload pass to a full authoritative read.
    reload_full_pending: Rc<Cell<bool>>,
    /// Whether the active session observed a live timeline sequence gap.
    active_has_live_gap: Rc<Cell<bool>>,
    /// Bounded in-memory cache of visited sessions (timeline, row details,
    /// runtime state, token usage).
    session_cache: Rc<RefCell<BTreeMap<String, CachedSessionState>>>,
    /// Bounded in-memory cache of workspace-scoped file trees and Git state.
    workspace_cache: Rc<RefCell<BTreeMap<String, CachedWorkspaceState>>>,
    /// Bounded in-memory cache of read-only file previews keyed by
    /// `(workspace_id, normalized_path)`.
    file_preview_cache: Rc<RefCell<BTreeMap<(String, String), CachedFilePreview>>>,
    /// Bounded in-memory cache of immutable Git commit details keyed by
    /// `(workspace_id, commit_hash)`.
    commit_detail_cache: Rc<RefCell<BTreeMap<(String, String), CachedCommitDetail>>>,
    /// Bumped when switching active sessions so stale `fetch_timeline_item`
    /// reads from a previous session are discarded even when staying in the
    /// same workspace.
    row_detail_generation: Rc<Cell<u64>>,
    /// Bumped on active-session reset or explicit full reload so stale
    /// in-flight `load_older` responses cannot clobber a newly opened or reset
    /// transcript.
    timeline_generation: Rc<Cell<u64>>,
    /// Live WS timeline events that arrived for the active session while its
    /// initial cold-open page was still in flight (`model.session_id` was
    /// `None`), replayed after the first page lands so running turns are never
    /// dropped during the open race window.
    pending_live_events: Rc<RefCell<Vec<vibex_core::TimelineLiveEvent>>>,
    /// Whether the runtime-wide options catalogue must be re-read before use.
    runtime_catalog_stale: Rc<Cell<bool>>,
    /// Coalesces concurrent `list_runtime_options` reads.
    runtime_catalog_in_flight: Rc<Cell<bool>>,
    /// Whether `workspace_records` must be re-read before use.
    workspaces_stale: Rc<Cell<bool>>,
    /// Whether the next coalesced `refresh()` pass should also fetch workspaces.
    refresh_workspaces_pending: Rc<Cell<bool>>,
    /// Staleness flags for the current workspace's Files and Git surfaces.
    files_tree_stale: Rc<Cell<bool>>,
    git_status_stale: Rc<Cell<bool>>,
    git_branches_stale: Rc<Cell<bool>>,
    git_history_stale: Rc<Cell<bool>>,
    /// Last persisted disk-cache fingerprint `(last_seq, len, has_older)` per
    /// cache key so unchanged incremental syncs avoid redundant disk writes.
    disk_timeline_fingerprints: Rc<RefCell<BTreeMap<String, TimelineCacheFingerprint>>>,
    /// The composer draft of each session this phone has seen.
    drafts: Rc<RefCell<BTreeMap<String, String>>>,
    attachment_drafts: Rc<RefCell<BTreeMap<String, Vec<AttachmentItem>>>>,
    /// The serialized drafts last written, so an unchanged map is not rewritten.
    drafts_snapshot: Rc<RefCell<String>>,
    /// The state the runtime last reported for each session, for turn folds.
    session_states: Rc<RefCell<BTreeMap<String, AgentSessionState>>>,
    /// The turns whose working rows the reader opened.
    turn_disclosures: Rc<RefCell<BTreeMap<String, bool>>>,
    /// The rows whose full detail the reader opened, and the detail itself.
    expanded_rows: Rc<RefCell<std::collections::BTreeSet<String>>>,
    row_details: Rc<RefCell<ActivityDetailsCache>>,
    loading_row_details: Rc<RefCell<std::collections::BTreeSet<(String, i64)>>>,
    /// The open session's runtime selection and the runtime's catalogue.
    runtime_state: Rc<RefCell<Option<AgentSessionRuntimeSelectionState>>>,
    runtime_catalog: Signal<Option<SessionRuntimeOptionCatalog>>,
    /// Remembered Agent, provider, model and run-option preferences for this host.
    runtime_prefs: Rc<RefCell<RuntimePreferences>>,
    /// Bumped on session switches and runtime mutations so stale fetches do not win.
    runtime_generation: Rc<Cell<u64>>,
    runtime_summary: Signal<Option<RuntimeSummaryView>>,
    runtime_option_views: Signal<Vec<RuntimeOptionView>>,
    runtime_reasoning: Signal<Vec<RuntimeChoiceView>>,
    runtime_modes: Signal<Vec<RuntimeChoiceView>>,
    runtime_features: Signal<Vec<RuntimeFeatureView>>,
    runtime_open: Signal<bool>,
    runtime_busy: Signal<bool>,
    token_usage: Signal<Option<TokenUsageView>>,
    needs_continue: Signal<bool>,
    team_open: Signal<bool>,
    team_tasks: Signal<Vec<TeamTaskView>>,
    team_busy: Signal<bool>,
    team_error: Signal<Option<SharedString>>,
    team_revisions: Rc<RefCell<BTreeMap<String, u64>>>,
    attachment_preview: Signal<Option<AttachmentItem>>,
    show_token_usage: Signal<bool>,
    show_plan_goal: Signal<bool>,
    show_generation_status: Signal<bool>,
    show_reasoning: Signal<bool>,
    auto_continue: Signal<bool>,
    auto_continue_armed: Rc<Cell<bool>>,
    /// Sessions whose running turn was explicitly stopped by the user; holds
    /// back auto-continue for that stopped turn without disabling the setting.
    auto_continue_paused_turn_sessions: Rc<RefCell<BTreeSet<String>>>,
    /// Sessions explicitly disabled for auto-continue via per-session override.
    auto_continue_disabled_sessions: Rc<RefCell<BTreeSet<String>>>,
    find_open: Signal<bool>,
    plan: Signal<Option<PlanView>>,
    goal: Signal<Option<GoalView>>,
    predicted_input: Signal<Option<PredictedInputView>>,
    history: Signal<Vec<ComposerHistoryEntry>>,
    history_open: Signal<bool>,
    queued: Signal<Vec<QueuedMessageView>>,
    queue_paused: Signal<bool>,
    queue_manual: Signal<bool>,
    schedule_open: Signal<bool>,
    scheduled: Signal<bool>,
    scheduled_message_id: Rc<RefCell<Option<u64>>>,
    editable_sequence: Signal<i64>,
    editing: Signal<bool>,
    edit_state: Rc<RefCell<Option<EditState>>>,
    /// Notification id -> session id, for a press that arrives later.
    notification_sessions: Rc<RefCell<BTreeMap<String, String>>>,
    /// Bumped when the service stops, so its notification reader ends.
    notification_generation: Rc<Cell<u64>>,
    on_disconnect: Rc<dyn Fn()>,
    on_switch_runtime: Rc<dyn Fn()>,
    on_open_settings: Rc<dyn Fn()>,
    on_runtime_renamed: Rc<dyn Fn(&str)>,
    on_device_renamed: Rc<dyn Fn(&str)>,
    /// Tells the pairing store what kind of runtime the peer reported.
    on_server_kind: Rc<dyn Fn(RemoteServerKind)>,
    /// Hold-to-talk voice recognition state bridged from the platform host.
    voice_available: Signal<bool>,
    voice_listening: Signal<bool>,
    voice_partial: Signal<String>,
    voice_recording_ms: Signal<u64>,
    voice_level: Signal<u8>,
    voice_auto_send: Rc<Cell<bool>>,
    voice_cancelled: Rc<Cell<bool>>,
    voice_last_partial: Rc<RefCell<String>>,
    /// In-flight mutations whose transport result was unknown (e.g. background
    /// drop), reconciled against the desktop authority after reconnect.
    pending_unknown_sends: Rc<RefCell<Vec<PendingUnknownSend>>>,
    pending_unknown_sidebar_sends: Rc<RefCell<Vec<PendingUnknownSidebarSend>>>,
    pending_unknown_session_creates: Rc<RefCell<Vec<PendingUnknownSessionCreate>>>,
    reconciling_unknown: Rc<Cell<bool>>,
    reconcile_unknown_dirty: Rc<Cell<bool>>,
    reconcile_unknown_retry_scheduled: Rc<Cell<bool>>,
}

type ActivityDetailsCache = BTreeMap<String, (i64, Vec<ActivityDetail>)>;

/// `(last sequence, item count, has older)` of the transcript last written to
/// the on-disk cache for one key.
type TimelineCacheFingerprint = (i64, usize, bool);

impl SessionService {
    /// Builds the service for a connected runtime and loads its sessions.
    pub fn new(
        bundle: &MobileCredentialBundle,
        on_disconnect: Rc<dyn Fn()>,
        on_switch_runtime: Rc<dyn Fn()>,
        on_open_settings: Rc<dyn Fn()>,
        on_runtime_renamed: Rc<dyn Fn(&str)>,
        on_device_renamed: Rc<dyn Fn(&str)>,
        on_server_kind: Rc<dyn Fn(RemoteServerKind)>,
    ) -> BackendResult<Self> {
        let service = Self::build_unstarted(
            bundle,
            on_disconnect,
            on_switch_runtime,
            on_open_settings,
            on_runtime_renamed,
            on_device_renamed,
            on_server_kind,
        )?;
        #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
        crate::phone_control::attach_transport(Arc::clone(service.web.transport()));
        service.start_connection();
        service.start_draft_saver();
        service.start_screen_policy();
        service.start_notification_presses();
        Ok(service)
    }

    fn build_unstarted(
        bundle: &MobileCredentialBundle,
        on_disconnect: Rc<dyn Fn()>,
        on_switch_runtime: Rc<dyn Fn()>,
        on_open_settings: Rc<dyn Fn()>,
        on_runtime_renamed: Rc<dyn Fn(&str)>,
        on_device_renamed: Rc<dyn Fn(&str)>,
        on_server_kind: Rc<dyn Fn(RemoteServerKind)>,
    ) -> BackendResult<Self> {
        let web = bundle.backend()?;
        let terminal_backend: Arc<dyn TerminalBackend> = web.clone();
        let file_backend: Arc<dyn FileBackend> = web.clone();
        let git_backend: Arc<dyn GitBackend> = web.clone();
        let workspace_backend: Arc<dyn WorkspaceBackend> = web.clone();
        let sidebar_backend: Arc<dyn SidebarBackend> = web.clone();
        let bot_backend: Arc<dyn BotBackend> = web.clone();
        let backend: Arc<dyn AgentBackend> = web.clone();
        let runtime = bundle.host_label();
        let host_id = bundle.host_id().to_owned();
        let runtime_prefs = RuntimePreferences::load_for_host(&host_id);
        let sidebar_collapsed = sidebar::LocalSidebarCollapseState::load_for_host(&host_id);
        let sidebar_session_sort = sidebar::load_sidebar_session_sort_for_host(&host_id);
        let workspace_records = signal(Vec::new());
        let alive = Rc::new(Cell::new(true));
        let bots = crate::bot::BotController::new(
            bot_backend,
            backend.clone(),
            alive.clone(),
            workspace_records,
        );
        let service = Self {
            bundle_host_id: Rc::new(host_id),
            web,
            backend,
            terminal_backend,
            file_backend,
            git_backend,
            workspace_backend,
            sidebar_backend,
            bots,
            sidebar_sync: Rc::new(futures_util::lock::Mutex::new(())),
            sidebar_snapshot: Rc::new(RefCell::new(Default::default())),
            sidebar_collapsed: Rc::new(RefCell::new(sidebar_collapsed)),
            sidebar_session_filters: signal(SidebarSessionFilters::default()),
            sidebar_session_sort: signal(sidebar_session_sort),
            sidebar_view: signal(SidebarOrganizationView::default()),
            sidebar_detailed: signal(false),
            sidebar_mode_pending: Rc::new(Cell::new(None)),
            sidebar_mode_request: Rc::new(Cell::new(0)),
            sidebar_sections: signal(Vec::new()),
            folder_open: signal(false),
            folder_name: signal(String::new()),
            folder_parent: signal(None),
            folder_scope: signal((None, None)),
            move_open: signal(None),
            sessions: signal(Vec::new()),
            session_records: signal(Vec::new()),
            active: signal(None),
            pinned: signal(load_pins()),
            unread: signal(Vec::new()),
            auto_continue_sessions: signal(Vec::new()),
            timeline: signal(Vec::new()),
            conversation: signal(ConversationState::Ready),
            draft: signal(String::new()),
            sending: signal(false),
            error: signal(None),
            runtime: signal(Some(runtime.into())),
            pending: signal(None),
            question: signal(None),
            question_request: Rc::new(RefCell::new(None)),
            ui_surface: signal(None),
            ui_surface_html_cache: Rc::new(RefCell::new(BTreeMap::new())),
            ui_surface_html_loading: Rc::new(RefCell::new(BTreeSet::new())),
            commands: signal(Vec::new()),
            commands_status: signal(PaletteStatus::Idle),
            commands_scope: Rc::new(RefCell::new(None)),
            commands_in_flight: Rc::new(RefCell::new(None)),
            commands_generation: Rc::new(Cell::new(0)),
            commands_catalog: Rc::new(RefCell::new(Vec::new())),
            mentions: signal(Vec::new()),
            mentions_status: signal(PaletteStatus::Idle),
            mentions_scope: Rc::new(RefCell::new(None)),
            mentions_in_flight: Rc::new(RefCell::new(None)),
            mentions_generation: Rc::new(Cell::new(0)),
            mentions_catalog: Rc::new(RefCell::new(Vec::new())),
            skills: signal(Vec::new()),
            skills_status: signal(PaletteStatus::Idle),
            skills_scope: Rc::new(RefCell::new(None)),
            skills_in_flight: Rc::new(RefCell::new(None)),
            skills_generation: Rc::new(Cell::new(0)),
            skills_catalog: Rc::new(RefCell::new(Vec::new())),
            entry_catalog: Rc::new(RefCell::new(BTreeMap::new())),
            armed_command: Rc::new(RefCell::new(None)),
            armed_mentions: Rc::new(RefCell::new(Vec::new())),
            new_armed_command: Rc::new(RefCell::new(None)),
            new_armed_mentions: Rc::new(RefCell::new(Vec::new())),
            session_terminal_visible: signal(false),
            session_terminal_title: signal(None),
            session_terminal_error: signal(None),
            session_terminal_ref: component_ref::<Terminal>(),
            session_terminal_id: signal(None),
            session_terminal_busy: signal(false),
            session_terminal_output_revision: signal(0),
            session_terminal_stopped: signal(None),
            session_terminal_restarting: signal(false),
            session_terminal_size: Rc::new(Cell::new(None)),
            session_terminal_tx: Rc::new(RefCell::new(None)),
            session_terminal_stream: Rc::new(RefCell::new(None)),
            session_terminal_writer: Rc::new(RefCell::new(None)),
            session_terminal_generation: Rc::new(Cell::new(0)),
            session_terminal_session_id: Rc::new(RefCell::new(None)),
            terminal_open: signal(false),
            terminal_visible: signal(false),
            terminal_title: signal(None),
            terminal_error: signal(None),
            terminal_ref: component_ref::<Terminal>(),
            terminal_id: signal(None),
            terminal_busy: signal(false),
            terminal_output_revision: signal(0),
            terminal_size: Rc::new(Cell::new((80, 24))),
            terminal_tx: Rc::new(RefCell::new(None)),
            terminal_stream: Rc::new(RefCell::new(None)),
            terminal_writer: Rc::new(RefCell::new(None)),
            terminal_choices: signal(Vec::new()),
            terminal_generation: Rc::new(Cell::new(0)),
            files_open: signal(false),
            file_tree: Rc::new(RefCell::new(FileTreeProjection::default())),
            file_read_run: Rc::new(Cell::new(0)),
            file_search_run: Rc::new(Cell::new(0)),
            workbench_generation: Rc::new(Cell::new(0)),
            files_entries: signal(Vec::new()),
            expanding_all: Rc::new(Cell::new(false)),
            files_search: signal(Vec::new()),
            files_searching: signal(false),
            files_path: signal(None),
            files_preview: signal(None),
            files_error: signal(None),
            files_workspace: Rc::new(RefCell::new(None)),
            git_open: signal(false),
            git_model: Rc::new(RefCell::new(GitWorkbenchState::default())),
            git_branch: signal(None),
            git_totals: signal((0, 0)),
            git_changes: signal(Vec::new()),
            git_diff: signal(None),
            git_error: signal(None),
            git_selected: signal(Vec::new()),
            git_message: signal(String::new()),
            git_committing: signal(false),
            git_amend: signal(false),
            git_push_after: signal(false),
            git_remote_busy: signal(None),
            git_branches: signal(Vec::new()),
            git_branch_menu: signal(false),
            git_history_ref: Rc::new(RefCell::new(None)),
            worktrees: signal(Vec::new()),
            worktree_menu: signal(false),
            worktree_busy: signal(false),
            worktree_error: signal(None),
            worktree_operations: signal(Vec::new()),
            worktree_records: Rc::new(RefCell::new(Vec::new())),
            git_history: signal(Vec::new()),
            git_show_history: signal(false),
            git_history_more: signal(false),
            git_history_loading: signal(false),
            git_history_query: signal(String::new()),
            git_commit_detail: signal(None),
            attachments: signal(Vec::new()),
            attachment_seq: Rc::new(Cell::new(0)),
            session_actions: signal(None),
            session_rename: signal(String::new()),
            session_busy: signal(false),
            auto_continue_paused: signal(Vec::new()),
            scheduled_sends: signal(Vec::new()),
            new_session_open: signal(false),
            pending_turn: signal(None),
            pending_turn_seq: Rc::new(Cell::new(0)),
            pending_created_session: Rc::new(RefCell::new(None)),
            adopted_turn_keys: Rc::new(RefCell::new(BTreeMap::new())),
            new_workspaces: signal(Vec::new()),
            new_runtime_options: Rc::new(RefCell::new(Vec::new())),
            new_runtime_selection: Rc::new(RefCell::new(None)),
            new_runtime_edit_gen: Rc::new(Cell::new(0)),
            new_runtime_summary: signal(None),
            new_runtime_option_views: signal(Vec::new()),
            new_runtime_reasoning: signal(Vec::new()),
            new_runtime_modes: signal(Vec::new()),
            new_runtime_features: signal(Vec::new()),
            new_runtime_open: signal(false),
            new_workspace: signal(None),
            new_worktree_branch: signal(String::new()),
            new_base_ref: signal(String::new()),
            project_dirs: signal(Vec::new()),
            project_browser_open: signal(false),
            project_dir_path: signal(None),
            project_dir_parent: signal(None),
            project_roots: signal(Vec::new()),
            project_busy: signal(false),
            project_error: signal(None),
            new_title: signal(String::new()),
            new_prompt: signal(String::new()),
            new_attachments: signal(Vec::new()),
            new_filing_choices: signal(Vec::new()),
            new_session_filing: signal(None),
            new_busy: signal(false),
            new_creating: Rc::new(Cell::new(false)),
            new_choices_busy: Rc::new(Cell::new(false)),
            new_choices_gen: Rc::new(Cell::new(0)),
            new_error: signal(None),
            workspace_records,
            resolving: signal(false),
            model: Rc::new(RefCell::new(TimelineModel::default())),
            connection: signal(ConnectionState::Connecting),
            connection_error: signal(None),
            has_older: signal(false),
            loading_older: signal(false),
            alive,
            retry_now: Rc::new(Cell::new(false)),
            probe_now: Rc::new(Cell::new(false)),
            connection_wake: Arc::new(Notify::new()),
            refresh_in_flight: Rc::new(Cell::new(false)),
            refresh_dirty: Rc::new(Cell::new(false)),
            refresh_retry_scheduled: Rc::new(Cell::new(false)),
            reload_in_flight: Rc::new(RefCell::new(None)),
            reload_dirty: Rc::new(Cell::new(false)),
            reload_full_pending: Rc::new(Cell::new(false)),
            active_has_live_gap: Rc::new(Cell::new(false)),
            session_cache: Rc::new(RefCell::new(BTreeMap::new())),
            workspace_cache: Rc::new(RefCell::new(BTreeMap::new())),
            file_preview_cache: Rc::new(RefCell::new(BTreeMap::new())),
            commit_detail_cache: Rc::new(RefCell::new(BTreeMap::new())),
            row_detail_generation: Rc::new(Cell::new(0)),
            timeline_generation: Rc::new(Cell::new(0)),
            pending_live_events: Rc::new(RefCell::new(Vec::new())),
            runtime_catalog_stale: Rc::new(Cell::new(true)),
            runtime_catalog_in_flight: Rc::new(Cell::new(false)),
            workspaces_stale: Rc::new(Cell::new(true)),
            refresh_workspaces_pending: Rc::new(Cell::new(true)),
            files_tree_stale: Rc::new(Cell::new(true)),
            git_status_stale: Rc::new(Cell::new(true)),
            git_branches_stale: Rc::new(Cell::new(true)),
            git_history_stale: Rc::new(Cell::new(true)),
            disk_timeline_fingerprints: Rc::new(RefCell::new(BTreeMap::new())),
            drafts: Rc::new(RefCell::new(load_drafts())),
            attachment_drafts: Rc::new(RefCell::new(BTreeMap::new())),
            drafts_snapshot: Rc::new(RefCell::new(String::new())),
            session_states: Rc::new(RefCell::new(BTreeMap::new())),
            turn_disclosures: Rc::new(RefCell::new(BTreeMap::new())),
            expanded_rows: Rc::new(RefCell::new(std::collections::BTreeSet::new())),
            row_details: Rc::new(RefCell::new(BTreeMap::new())),
            loading_row_details: Rc::new(RefCell::new(Default::default())),
            runtime_state: Rc::new(RefCell::new(None)),
            runtime_catalog: signal(None),
            runtime_prefs: Rc::new(RefCell::new(runtime_prefs)),
            runtime_generation: Rc::new(Cell::new(0)),
            runtime_summary: signal(None),
            runtime_option_views: signal(Vec::new()),
            runtime_reasoning: signal(Vec::new()),
            runtime_modes: signal(Vec::new()),
            runtime_features: signal(Vec::new()),
            runtime_open: signal(false),
            runtime_busy: signal(false),
            token_usage: signal(None),
            needs_continue: signal(false),
            team_open: signal(false),
            team_tasks: signal(Vec::new()),
            team_busy: signal(false),
            team_error: signal(None),
            team_revisions: Rc::new(RefCell::new(BTreeMap::new())),
            attachment_preview: signal(None),
            show_token_usage: signal(crate::settings::show_token_usage()),
            show_plan_goal: signal(crate::settings::show_plan_goal()),
            show_generation_status: signal(crate::settings::show_generation_status()),
            show_reasoning: signal(crate::settings::show_reasoning()),
            auto_continue: signal(crate::settings::auto_continue()),
            auto_continue_armed: Rc::new(Cell::new(false)),
            auto_continue_paused_turn_sessions: Rc::new(RefCell::new(BTreeSet::new())),
            auto_continue_disabled_sessions: Rc::new(RefCell::new(BTreeSet::new())),
            find_open: signal(false),
            plan: signal(None),
            goal: signal(None),
            predicted_input: signal(None),
            history: signal(Vec::new()),
            history_open: signal(false),
            queued: signal(Vec::new()),
            queue_paused: signal(false),
            queue_manual: signal(false),
            schedule_open: signal(false),
            scheduled: signal(false),
            scheduled_message_id: Rc::new(RefCell::new(None)),
            editable_sequence: signal(0),
            editing: signal(false),
            edit_state: Rc::new(RefCell::new(None)),
            notification_sessions: Rc::new(RefCell::new(BTreeMap::new())),
            notification_generation: Rc::new(Cell::new(0)),
            on_disconnect,
            on_switch_runtime,
            on_open_settings,
            on_runtime_renamed,
            on_device_renamed,
            on_server_kind,
            voice_available: signal(crate::host::voice_available()),
            voice_listening: signal(false),
            voice_partial: signal(String::new()),
            voice_recording_ms: signal(0),
            voice_level: signal(0),
            voice_auto_send: Rc::new(Cell::new(false)),
            voice_cancelled: Rc::new(Cell::new(false)),
            voice_last_partial: Rc::new(RefCell::new(String::new())),
            pending_unknown_sends: Rc::new(RefCell::new(Vec::new())),
            pending_unknown_sidebar_sends: Rc::new(RefCell::new(Vec::new())),
            pending_unknown_session_creates: Rc::new(RefCell::new(Vec::new())),
            reconciling_unknown: Rc::new(Cell::new(false)),
            reconcile_unknown_dirty: Rc::new(Cell::new(false)),
            reconcile_unknown_retry_scheduled: Rc::new(Cell::new(false)),
        };
        Ok(service)
    }

    /// Stops the service's tasks when its runtime is replaced.
    pub fn shutdown(&self) {
        self.alive.set(false);
        self.bots.reset();
        self.connection_wake.notify_one();
        self.notification_generation
            .set(self.notification_generation.get().wrapping_add(1));
        crate::host::set_keep_screen_on(false);
        self.stop_session_terminal_tasks();
        self.stop_terminal_tasks();
        self.stash_active_session();
        self.stash_draft();
        self.persist_drafts();
    }

    /// The runtime this service speaks to.
    pub fn host_id(&self) -> String {
        (*self.bundle_host_id).clone()
    }

    /// Updates the displayed runtime label (for example after a local rename
    /// or when a local custom name overrides the server's published name).
    pub fn set_runtime_label(&self, label: &str) {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            self.runtime.set(Some(trimmed.to_owned().into()));
        }
    }

    /// Reconnects when the app comes back to the foreground.
    pub fn resume(&self) {
        // A stream that survived the background may still have missed events,
        // or a proxy/VPN handoff may have silently broken the underlying TCP
        // mapping. Keep a healthy socket alive while immediately running a
        // liveness heartbeat probe and refreshing the session list.
        if self.connection.get_untracked() == ConnectionState::Online {
            self.probe_now.set(true);
            self.connection_wake.notify_one();
            self.refresh();
        } else {
            self.retry();
        }
    }

    /// Asks the connection loop to tear down any stale socket and try again now.
    pub fn retry(&self) {
        self.connection_error.set(None);
        self.connection.set(ConnectionState::Connecting);
        self.retry_now.set(true);
        self.probe_now.set(false);
        self.connection_wake.notify_one();
    }

    /// Tears down any socket bound to a previous network interface and retries
    /// immediately on the currently active network.
    pub fn network_changed(&self) {
        if !self.alive.get() {
            return;
        }
        self.retry();
    }

    /// The shell's bindings and callbacks.
    pub fn host(&self) -> SessionHost {
        SessionHost {
            sessions: self.sessions,
            active: self.active,
            pinned: self.pinned,
            auto_continue_sessions: self.auto_continue_sessions,
            sidebar: self.sidebar_host(),
            sidebar_sections: self.sidebar_sections,
            folder_open: self.folder_open,
            folder_name: self.folder_name,
            on_open_folder: {
                let service = self.clone();
                Rc::new(move || {
                    service.open_sidebar_folder(None, None, None);
                })
            },
            on_open_subfolder: {
                let service = self.clone();
                Rc::new(move |parent: &str| {
                    let scope = service.sidebar_view.with(|view| {
                        view.organization
                            .folders
                            .get(parent)
                            .map(|folder| (folder.project_id.clone(), folder.workspace_id.clone()))
                            .unwrap_or_default()
                    });
                    service.open_sidebar_folder(scope.0, scope.1, Some(parent.to_owned()));
                })
            },
            on_close_folder: {
                let service = self.clone();
                Rc::new(move || service.folder_open.set(false))
            },
            on_create_folder: {
                let service = self.clone();
                Rc::new(move || service.create_folder())
            },
            on_rename_folder: {
                let service = self.clone();
                Rc::new(move |id: &str, name: &str| service.rename_folder(id, name))
            },
            on_delete_folder: {
                let service = self.clone();
                Rc::new(move |id: &str| service.delete_folder(id))
            },
            on_rename_group: {
                let service = self.clone();
                Rc::new(move |id: &str, name: &str| service.rename_group(id, name))
            },
            on_delete_group: {
                let service = self.clone();
                Rc::new(move |id: &str| service.delete_group(id))
            },
            on_set_group_members: {
                let service = self.clone();
                Rc::new(move |id: &str, members: &[String]| service.set_group_members(id, members))
            },
            on_set_group_pinned: {
                let service = self.clone();
                Rc::new(move |id: &str, pinned: bool| service.set_group_pinned(id, pinned))
            },
            on_set_group_auto_continue: {
                let service = self.clone();
                Rc::new(move |id: &str, enabled: bool| service.set_group_auto_continue(id, enabled))
            },
            on_set_session_auto_continue: {
                let service = self.clone();
                Rc::new(move |id: &str, enabled: bool| {
                    service.set_session_auto_continue(id, enabled)
                })
            },
            on_create_group: {
                let service = self.clone();
                Rc::new(move |name: &str, members: &[String]| service.create_group(name, members))
            },
            move_open: self.move_open,
            on_open_move: {
                let service = self.clone();
                Rc::new(move || {
                    if let Some(id) = service.session_actions.get_untracked() {
                        service.move_open.set(Some(id));
                    }
                })
            },
            on_move_session: {
                let service = self.clone();
                Rc::new(move |id: &str, folder: Option<&str>| {
                    service.move_session_to_folder(id, folder)
                })
            },
            on_close_move: {
                let service = self.clone();
                Rc::new(move || service.move_open.set(None))
            },
            on_toggle_pin: {
                let service = self.clone();
                Rc::new(move |id: &str| service.toggle_pin(id))
            },
            timeline: self.timeline,
            conversation: self.conversation,
            draft: self.draft,
            sending: self.sending,
            error: self.error,
            connection: self.connection,
            connection_error: self.connection_error,
            has_older: self.has_older,
            loading_older: self.loading_older,
            on_retry: {
                let service = self.clone();
                Rc::new(move || service.retry())
            },
            runtime: self.runtime,
            pending: self.pending,
            question: self.question,
            ui_surface: self.ui_surface,
            commands: self.commands,
            commands_status: self.commands_status,
            mentions: self.mentions,
            mentions_status: self.mentions_status,
            skills: self.skills,
            skills_status: self.skills_status,
            on_skill_query: {
                let service = self.clone();
                Rc::new(move |query: &str| service.query_skills(query))
            },
            on_arm_entry: {
                let service = self.clone();
                Rc::new(move |id: &str| service.arm_entry(id))
            },
            session_terminal: SessionTerminalHost {
                visible: self.session_terminal_visible,
                title: self.session_terminal_title,
                error: self.session_terminal_error,
                term_ref: self.session_terminal_ref,
                active: self.session_terminal_id,
                busy: self.session_terminal_busy,
                output_revision: self.session_terminal_output_revision,
                stopped: self.session_terminal_stopped,
                restarting: self.session_terminal_restarting,
                on_data: {
                    let service = self.clone();
                    Rc::new(move |data: &str| service.session_terminal_input(data))
                },
                on_resize: {
                    let service = self.clone();
                    Rc::new(move |cols: u32, rows: u32| service.session_terminal_resize(cols, rows))
                },
                on_title: {
                    let service = self.clone();
                    Rc::new(move |title: &str| {
                        if !title.trim().is_empty() {
                            service
                                .session_terminal_title
                                .set(Some(title.to_owned().into()));
                        }
                    })
                },
                on_retry: {
                    let service = self.clone();
                    Rc::new(move || service.retry_session_terminal())
                },
                on_restart: {
                    let service = self.clone();
                    Rc::new(move || service.restart_session_terminal())
                },
            },
            terminal_open: self.terminal_open,
            terminal_visible: self.terminal_visible,
            terminal_title: self.terminal_title,
            terminal_error: self.terminal_error,
            terminal_ref: self.terminal_ref,
            terminal_choices: self.terminal_choices,
            terminal_id: self.terminal_id,
            terminal_busy: self.terminal_busy,
            terminal_output_revision: self.terminal_output_revision,
            files_open: self.files_open,
            files_entries: self.files_entries,
            files_search: self.files_search,
            files_searching: self.files_searching,
            files_path: self.files_path,
            on_search_files: {
                let service = self.clone();
                Rc::new(move |query: &str, options| service.search_files(query, options))
            },
            files_preview: self.files_preview,
            files_error: self.files_error,
            git_open: self.git_open,
            git_branch: self.git_branch,
            git_totals: self.git_totals,
            git_changes: self.git_changes,
            git_diff: self.git_diff,
            git_error: self.git_error,
            git_selected: self.git_selected,
            on_toggle_git_selection: {
                let service = self.clone();
                Rc::new(move |path| {
                    let mut model = service.git_model.borrow_mut();
                    let selected =
                        model.path_selection_state(path) != GitPathSelectionState::Checked;
                    model.select_path_prefix(path, selected);
                    drop(model);
                    service.publish_git_changes();
                })
            },
            on_toggle_git_directory: {
                let service = self.clone();
                Rc::new(move |paths| {
                    service
                        .git_model
                        .borrow_mut()
                        .toggle_change_directories(paths);
                    service.publish_git_changes();
                })
            },
            on_toggle_git_directories: {
                let service = self.clone();
                Rc::new(move || {
                    service
                        .git_model
                        .borrow_mut()
                        .toggle_all_change_directories();
                    service.publish_git_changes();
                })
            },
            on_revert_git_selection: {
                let service = self.clone();
                Rc::new(move |paths| service.revert_paths(paths.to_vec()))
            },
            git_message: self.git_message,
            git_committing: self.git_committing,
            git_amend: self.git_amend,
            git_push_after: self.git_push_after,
            git_remote_busy: self.git_remote_busy,
            git_branches: self.git_branches,
            git_branch_menu: self.git_branch_menu,
            on_prime_git: {
                let service = self.clone();
                Rc::new(move || service.prime_git())
            },
            on_open_git_branches: {
                let service = self.clone();
                Rc::new(move || service.open_git_branches())
            },
            on_close_git_branches: {
                let service = self.clone();
                Rc::new(move || service.git_branch_menu.set(false))
            },
            on_select_git_branch: {
                let service = self.clone();
                Rc::new(move |name: &str| service.select_git_branch(name))
            },
            worktrees: self.worktrees,
            worktree_menu: self.worktree_menu,
            worktree_busy: self.worktree_busy,
            worktree_error: self.worktree_error,
            on_open_worktrees: {
                let service = self.clone();
                Rc::new(move || service.open_worktrees())
            },
            on_close_worktrees: {
                let service = self.clone();
                Rc::new(move || service.worktree_menu.set(false))
            },
            on_archive_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str| service.archive_worktree(id))
            },
            on_merge_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str| service.merge_worktree(id))
            },
            on_discard_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str| service.discard_worktree(id))
            },
            worktree_operations: self.worktree_operations,
            on_continue_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str| service.continue_worktree_merge(id))
            },
            on_abort_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str| service.abort_worktree_merge(id))
            },
            on_resolve_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str, path: &str, source: bool| {
                    service.resolve_worktree_conflict(id, path, source)
                })
            },
            on_restore_worktree: {
                let service = self.clone();
                Rc::new(move |id: &str| service.restore_worktree(id))
            },
            on_toggle_git_amend: {
                let service = self.clone();
                Rc::new(move || service.git_amend.update(|amend| *amend = !*amend))
            },
            on_toggle_git_push_after: {
                let service = self.clone();
                Rc::new(move || service.git_push_after.update(|push| *push = !*push))
            },
            on_git_push: {
                let service = self.clone();
                Rc::new(move || service.git_remote(GitRemoteActionKind::Push))
            },
            on_git_pull: {
                let service = self.clone();
                Rc::new(move || service.git_remote(GitRemoteActionKind::Pull))
            },
            on_git_fetch: {
                let service = self.clone();
                Rc::new(move || service.git_remote(GitRemoteActionKind::Fetch))
            },
            git_history: self.git_history,
            git_show_history: self.git_show_history,
            git_history_more: self.git_history_more,
            git_history_loading: self.git_history_loading,
            git_history_query: self.git_history_query,
            on_load_more_git_history: {
                let service = self.clone();
                Rc::new(move || service.load_git_history_more())
            },
            on_search_git_history: {
                let service = self.clone();
                Rc::new(move |query: &str| service.search_git_history(query))
            },
            git_commit_detail: self.git_commit_detail,
            attachments: self.attachments,
            session_actions: self.session_actions,
            session_rename: self.session_rename,
            session_busy: self.session_busy,
            auto_continue_paused: self.auto_continue_paused,
            scheduled_sends: self.scheduled_sends,
            on_resume_auto_continue: {
                let service = self.clone();
                Rc::new(move |id: &str| service.resume_auto_continue(id))
            },
            on_cancel_scheduled_send: {
                let service = self.clone();
                Rc::new(move |id: &str, message: u64| service.cancel_scheduled_send(id, message))
            },
            on_reschedule_scheduled_send: {
                let service = self.clone();
                Rc::new(move |id: &str, message: u64, seconds: u64| {
                    service.reschedule_scheduled_send(id, message, seconds)
                })
            },
            on_set_folder_auto_archive: {
                let service = self.clone();
                Rc::new(move |id: &str, days: Option<u8>| service.set_folder_auto_archive(id, days))
            },
            on_toggle_project_new_session_location: {
                let service = self.clone();
                Rc::new(move |id: &str| service.toggle_project_new_session_location(id))
            },
            on_remove_project: {
                let service = self.clone();
                Rc::new(move |id: &str| service.remove_project(id))
            },
            new_session_open: self.new_session_open,
            new_workspaces: self.new_workspaces,
            new_workspace: self.new_workspace,
            new_filing_choices: self.new_filing_choices,
            new_filing_target: self.new_session_filing,
            new_runtime: RuntimePickerHost {
                summary: self.new_runtime_summary,
                options: self.new_runtime_option_views,
                reasoning: self.new_runtime_reasoning,
                modes: self.new_runtime_modes,
                features: self.new_runtime_features,
                open: self.new_runtime_open,
                busy: self.new_busy,
                on_open: {
                    let service = self.clone();
                    Rc::new(move || service.new_runtime_open.set(true))
                },
                on_close: {
                    let service = self.clone();
                    Rc::new(move || service.new_runtime_open.set(false))
                },
                on_choose_agent: Some({
                    let service = self.clone();
                    Rc::new(move |agent_id: &str| service.choose_new_agent(agent_id))
                }),
                on_choose_runtime: {
                    let service = self.clone();
                    Rc::new(move |id: &str| service.choose_new_runtime(id))
                },
                on_choose_reasoning: {
                    let service = self.clone();
                    Rc::new(move |value: &str| service.choose_new_reasoning(value))
                },
                on_choose_mode: {
                    let service = self.clone();
                    Rc::new(move |value: &str| service.choose_new_mode(value))
                },
                on_choose_feature: {
                    let service = self.clone();
                    Rc::new(move |id: &str, value: Option<&str>| {
                        service.choose_new_feature(id, value)
                    })
                },
            },
            new_worktree_branch: self.new_worktree_branch,
            new_base_ref: self.new_base_ref,
            new_title: self.new_title,
            new_prompt: self.new_prompt,
            new_attachments: self.new_attachments,
            on_attach_new_image: {
                let service = self.clone();
                Rc::new(move || service.attach_new_images())
            },
            on_attach_new_file: {
                let service = self.clone();
                Rc::new(move || service.attach_new_files())
            },
            on_remove_new_attachment: {
                let service = self.clone();
                Rc::new(move |id: &str| {
                    service
                        .new_attachments
                        .update(|items| items.retain(|item| item.id != id));
                })
            },
            new_busy: self.new_busy,
            new_error: self.new_error,
            resolving: self.resolving,
            on_select: {
                let service = self.clone();
                Rc::new(move |id: &str| service.open(id))
            },
            on_send: {
                let service = self.clone();
                Rc::new(move |text: &str| service.send(text))
            },
            on_refresh: {
                let service = self.clone();
                Rc::new(move || {
                    if let Some(id) = service
                        .active
                        .get_untracked()
                        .and_then(|id| VibexSessionId::parse(id).ok())
                    {
                        let force_full = service.conversation.get_untracked()
                            != ConversationState::Ready
                            || service.model.borrow().items.is_empty();
                        if force_full {
                            service.reload_full(&id);
                        } else {
                            service.reload(&id);
                        }
                        service.refresh_runtime_forced(&id, true);
                    }
                })
            },
            on_disconnect: self.on_disconnect.clone(),
            on_open_settings: self.on_open_settings.clone(),
            runtime_summary: self.runtime_summary,
            runtime_options: self.runtime_option_views,
            runtime_reasoning: self.runtime_reasoning,
            runtime_modes: self.runtime_modes,
            runtime_features: self.runtime_features,
            runtime_open: self.runtime_open,
            runtime_busy: self.runtime_busy,
            token_usage: self.token_usage,
            needs_continue: self.needs_continue,
            on_continue_turn: {
                let service = self.clone();
                Rc::new(move || service.continue_turn())
            },
            team_open: self.team_open,
            team_tasks: self.team_tasks,
            team_busy: self.team_busy,
            team_error: self.team_error,
            on_open_team: {
                let service = self.clone();
                Rc::new(move || service.open_team())
            },
            on_close_team: {
                let service = self.clone();
                Rc::new(move || service.team_open.set(false))
            },
            on_refresh_team: {
                let service = self.clone();
                Rc::new(move || service.refresh_team())
            },
            on_accept_team: {
                let service = self.clone();
                Rc::new(move |id: &str| service.control_team(id, TeamTaskAction::Accept))
            },
            on_cancel_team: {
                let service = self.clone();
                Rc::new(move |id: &str| {
                    service.control_team(id, TeamTaskAction::Cancel { cascade: true })
                })
            },
            on_interrupt_team: {
                let service = self.clone();
                Rc::new(move |id: &str| service.control_team(id, TeamTaskAction::Interrupt))
            },
            attachment_preview: self.attachment_preview,
            on_open_attachment: {
                let service = self.clone();
                Rc::new(move |item: &AttachmentItem| {
                    service.attachment_preview.set(Some(item.clone()))
                })
            },
            on_close_attachment: {
                let service = self.clone();
                Rc::new(move || service.attachment_preview.set(None))
            },
            show_token_usage: self.show_token_usage,
            show_plan_goal: self.show_plan_goal,
            show_generation_status: self.show_generation_status,
            show_reasoning: self.show_reasoning,
            auto_continue: self.auto_continue,
            on_toggle_auto_continue: {
                let service = self.clone();
                Rc::new(move || {
                    let next = !service.auto_continue.get_untracked();
                    service.set_auto_continue(next);
                    if let Some(active) = service.active.get_untracked() {
                        service.set_session_auto_continue(&active, next);
                    }
                })
            },
            find_open: self.find_open,
            on_toggle_find: {
                let service = self.clone();
                Rc::new(move || service.find_open.update(|open| *open = !*open))
            },
            plan: self.plan,
            goal: self.goal,
            predicted_input: self.predicted_input,
            history: self.history,
            history_open: self.history_open,
            queued: self.queued,
            queue_paused: self.queue_paused,
            queue_manual: self.queue_manual,
            on_toggle_queue_manual: {
                let service = self.clone();
                Rc::new(move || service.toggle_queue_manual())
            },
            editable_sequence: self.editable_sequence,
            editing: self.editing,
            on_edit_message: {
                let service = self.clone();
                Rc::new(move |sequence: i64, text: &str| service.edit_message(sequence, text))
            },
            on_cancel_edit: {
                let service = self.clone();
                Rc::new(move || service.cancel_edit())
            },
            on_replace_message: {
                let service = self.clone();
                Rc::new(move |text: &str| service.replace_message(text))
            },
            on_send_queued: {
                let service = self.clone();
                Rc::new(move |id: u64| service.send_queued(id))
            },
            on_remove_queued: {
                let service = self.clone();
                Rc::new(move |id: u64| service.remove_queued(id))
            },
            on_move_queued: {
                let service = self.clone();
                Rc::new(move |id: u64, delta: isize| service.move_queued(id, delta))
            },
            on_edit_queued: {
                let service = self.clone();
                Rc::new(move |id: u64, text: String| service.edit_queued(id, text))
            },
            on_schedule_queued: {
                let service = self.clone();
                Rc::new(move |id: u64, delay_seconds: Option<u64>| {
                    service.schedule_queued(id, delay_seconds)
                })
            },
            schedule_open: self.schedule_open,
            scheduled: self.scheduled,
            on_open_schedule: {
                let service = self.clone();
                Rc::new(move || service.schedule_open.set(true))
            },
            on_close_schedule: {
                let service = self.clone();
                Rc::new(move || service.schedule_open.set(false))
            },
            on_schedule: {
                let service = self.clone();
                Rc::new(move |seconds: u64| service.schedule_message(seconds))
            },
            on_cancel_schedule: {
                let service = self.clone();
                Rc::new(move || service.cancel_scheduled())
            },
            on_clear_queue: {
                let service = self.clone();
                Rc::new(move || service.clear_queue())
            },
            on_toggle_queue_paused: {
                let service = self.clone();
                Rc::new(move || service.toggle_queue_paused())
            },
            on_open_history: {
                let service = self.clone();
                Rc::new(move || service.open_history())
            },
            on_close_history: {
                let service = self.clone();
                Rc::new(move || service.history_open.set(false))
            },
            on_recall_history: {
                let service = self.clone();
                Rc::new(move |text: &str| {
                    service.draft.update(|draft| {
                        if draft.trim().is_empty() {
                            draft.clear();
                        }
                        draft.push_str(text);
                    });
                    service.history_open.set(false);
                })
            },
            on_goal_control: {
                let service = self.clone();
                Rc::new(move |control: GoalControl| service.control_goal(control))
            },
            on_open_runtime: {
                let service = self.clone();
                Rc::new(move || service.open_runtime())
            },
            on_close_runtime: {
                let service = self.clone();
                Rc::new(move || service.runtime_open.set(false))
            },
            on_choose_runtime: {
                let service = self.clone();
                Rc::new(move |id: &str| service.choose_runtime(id))
            },
            on_choose_reasoning: {
                let service = self.clone();
                Rc::new(move |value: &str| service.choose_reasoning(value))
            },
            on_choose_mode: {
                let service = self.clone();
                Rc::new(move |value: &str| service.choose_mode(value))
            },
            on_choose_feature: {
                let service = self.clone();
                Rc::new(move |id: &str, value: Option<&str>| service.choose_feature(id, value))
            },
            on_toggle_turn: {
                let service = self.clone();
                Rc::new(move |turn_id: &str| service.toggle_turn(turn_id))
            },
            on_reveal_row: {
                let service = self.clone();
                Rc::new(move |row_id: &str, detail| service.reveal_row(row_id, detail))
            },
            on_toggle_detail: {
                let service = self.clone();
                Rc::new(move |row_id: &str, sequence: i64| {
                    service.toggle_row_detail(row_id, sequence)
                })
            },
            on_load_older: {
                let service = self.clone();
                Rc::new(move || service.load_older())
            },
            on_fork: {
                let service = self.clone();
                Rc::new(move |sequence: i64| service.fork_at(sequence))
            },
            on_permission: {
                let service = self.clone();
                Rc::new(move |request_id: &str, choice: PermissionChoice| {
                    service.resolve_permission(request_id, choice)
                })
            },
            on_question: {
                let service = self.clone();
                Rc::new(move |request_id: &str, response: QuestionResponse| {
                    service.resolve_question(request_id, response)
                })
            },
            on_ui_surface: {
                let service = self.clone();
                Rc::new(move |event| service.handle_ui_surface_action(event))
            },
            on_command_query: {
                let service = self.clone();
                Rc::new(move |query: &str| service.query_commands(query))
            },
            on_mention_query: {
                let service = self.clone();
                Rc::new(move |query: &str| service.query_mentions(query))
            },
            on_attach_image: {
                let service = self.clone();
                Rc::new(move || service.attach_images())
            },
            on_attach_camera: {
                let service = self.clone();
                Rc::new(move || service.attach_camera())
            },
            on_attach_file: {
                let service = self.clone();
                Rc::new(move || service.attach_files())
            },
            on_remove_attachment: {
                let service = self.clone();
                Rc::new(move |id: &str| {
                    service
                        .attachments
                        .update(|items| items.retain(|item| item.id != id));
                })
            },
            on_new_session: {
                let service = self.clone();
                Rc::new(move || service.open_new_session())
            },
            on_new_project: {
                let service = self.clone();
                Rc::new(move || {
                    service.project_browser_open.set(true);
                    service.browse_project_dirs(None);
                })
            },
            on_create_session: {
                let service = self.clone();
                Rc::new(move || service.create_new_session())
            },
            on_create_temporary_session: {
                let service = self.clone();
                Rc::new(move || service.create_temporary_session())
            },
            project_browser: ProjectBrowserHost {
                open: self.project_browser_open,
                dirs: self.project_dirs,
                current: self.project_dir_path,
                parent: self.project_dir_parent,
                roots: self.project_roots,
                busy: self.project_busy,
                error: self.project_error,
                on_open: {
                    let service = self.clone();
                    Rc::new(move |path| service.open_project(path))
                },
                on_browse: {
                    let service = self.clone();
                    Rc::new(move |path| service.browse_project_dirs(path.map(str::to_owned)))
                },
            },
            on_session_menu: {
                let service = self.clone();
                Rc::new(move |id: &str, title: &str| {
                    service.session_rename.set(title.to_owned());
                    service.session_actions.set(Some(id.to_owned()));
                })
            },
            on_pin_sessions: {
                let service = self.clone();
                Rc::new(move |ids| {
                    let pinned = service.pinned.get_untracked();
                    let target = !ids.iter().all(|id| pinned.contains(id));
                    for id in ids.iter().filter(|id| pinned.contains(id) != target) {
                        service.toggle_pin(id);
                    }
                })
            },
            on_fork_sessions: {
                let service = self.clone();
                Rc::new(move |ids| service.fork_sessions(ids))
            },
            on_archive_sessions: {
                let service = self.clone();
                Rc::new(move |ids: &[String]| service.archive_sessions(ids))
            },
            on_delete_sessions: {
                let service = self.clone();
                Rc::new(move |ids: &[String]| service.delete_sessions(ids))
            },
            on_close_session_actions: {
                let service = self.clone();
                Rc::new(move || service.session_actions.set(None))
            },
            on_rename_session: {
                let service = self.clone();
                Rc::new(move || service.rename_open_session())
            },
            on_archive_session: {
                let service = self.clone();
                Rc::new(move || service.archive_open_session())
            },
            on_delete_session: {
                let service = self.clone();
                Rc::new(move || service.delete_open_session())
            },
            on_close_new_session: {
                let service = self.clone();
                Rc::new(move || {
                    service.new_runtime_open.set(false);
                    service.new_session_open.set(false);
                    service.clear_visible_palettes();
                    service.refresh_active_palettes();
                })
            },
            on_create_worktree_session: {
                let service = self.clone();
                Rc::new(move || service.create_worktree_session())
            },
            on_open_terminal: {
                let service = self.clone();
                Rc::new(move || service.open_terminal())
            },
            on_terminal_data: {
                let service = self.clone();
                Rc::new(move |data: &str| service.terminal_input(data))
            },
            on_terminal_resize: {
                let service = self.clone();
                Rc::new(move |cols: u32, rows: u32| service.terminal_resize(cols, rows))
            },
            on_switch_runtime: self.on_switch_runtime.clone(),
            on_interrupt: {
                let service = self.clone();
                Rc::new(move || service.interrupt_active())
            },
            on_retry_terminal: {
                let service = self.clone();
                Rc::new(move || service.retry_terminal())
            },
            on_kill_terminal: {
                let service = self.clone();
                Rc::new(move |id| service.kill_terminal(id))
            },
            on_select_terminal: {
                let service = self.clone();
                Rc::new(move |id: &str| service.select_terminal(id))
            },
            on_new_terminal: {
                let service = self.clone();
                Rc::new(move || service.new_terminal())
            },
            on_terminal_title: {
                let service = self.clone();
                Rc::new(move |title: &str| {
                    if !title.trim().is_empty() {
                        service.terminal_title.set(Some(title.to_owned().into()));
                    }
                })
            },
            on_open_files: {
                let service = self.clone();
                Rc::new(move || service.open_files())
            },
            on_refresh_files: {
                let service = self.clone();
                Rc::new(move || service.force_refresh_files())
            },
            on_collapse_files: {
                let service = self.clone();
                Rc::new(move || service.toggle_all_folders())
            },
            on_open_dir: {
                let service = self.clone();
                Rc::new(move |path: &str| service.toggle_directory(path))
            },
            on_open_file: {
                let service = self.clone();
                Rc::new(move |path: &str, line| service.open_file(path.to_owned(), line))
            },
            on_files_back: {
                let service = self.clone();
                Rc::new(move || service.files_back())
            },
            on_open_git: {
                let service = self.clone();
                Rc::new(move || service.open_git())
            },
            on_open_git_diff: {
                let service = self.clone();
                Rc::new(move |path: &str, staged: bool| service.open_git_diff(path, staged))
            },
            on_stage_git: {
                let service = self.clone();
                Rc::new(move |path: &str| service.stage_path(path, true))
            },
            on_unstage_git: {
                let service = self.clone();
                Rc::new(move |path: &str| service.stage_path(path, false))
            },
            on_commit_git: {
                let service = self.clone();
                Rc::new(move || service.commit_changes())
            },
            on_toggle_git_history: {
                let service = self.clone();
                Rc::new(move || service.toggle_git_history())
            },
            on_open_git_commit: {
                let service = self.clone();
                Rc::new(move |hash: &str| service.open_git_commit(hash))
            },
            on_revert_git: {
                let service = self.clone();
                Rc::new(move |path: &str| service.revert_paths(vec![path.to_owned()]))
            },
            on_git_back: {
                let service = self.clone();
                Rc::new(move || service.git_back())
            },
            on_refresh_git: {
                let service = self.clone();
                Rc::new(move || service.force_refresh_git())
            },
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            phone_control: None,
            voice: Some(VoiceComposerHost {
                available: self.voice_available,
                listening: self.voice_listening,
                partial: self.voice_partial,
                recording_ms: self.voice_recording_ms,
                level: self.voice_level,
                on_start: {
                    let service = self.clone();
                    Rc::new(move || service.start_voice_input())
                },
                on_stop: {
                    let service = self.clone();
                    Rc::new(move |auto_send: bool| service.stop_voice_input(auto_send))
                },
                on_cancel: {
                    let service = self.clone();
                    Rc::new(move || service.cancel_voice_input())
                },
            }),
            bot: self.bots.host(crate::bot::BotNavigationCallbacks {
                on_open_session: {
                    let service = self.clone();
                    Rc::new(move |id: &str| service.open(id))
                },
                on_open_session_diff: {
                    let service = self.clone();
                    Rc::new(move |id: &str| {
                        service.open(id);
                        service.open_git();
                    })
                },
                on_reload_and_open_session: {
                    let service = self.clone();
                    Rc::new(move |id: String| {
                        let service = service.clone();
                        detach(async move {
                            let _ = service.reload_sessions_with_options(false).await;
                            if service.alive.get() {
                                service.open(&id);
                            }
                        });
                    })
                },
            }),
        }
    }

    /// Reloads the session list without disturbing the live stream.
    ///
    /// Bursts of projection invalidations or lag notices collapse into a single
    /// in-flight reload plus at most one trailing pass so the mobile client
    /// never saturates the gateway's per-connection RPC slot limit.
    fn refresh(&self) {
        self.refresh_workspaces_pending.set(true);
        self.schedule_refresh();
    }

    /// Refreshes sessions and sidebar layout without unconditionally re-reading
    /// the workspace list when it is already populated and fresh.
    fn refresh_sidebar_sessions(&self) {
        self.schedule_refresh();
    }

    fn schedule_refresh(&self) {
        self.refresh_dirty.set(true);
        if self.refresh_in_flight.get() {
            return;
        }
        self.refresh_in_flight.set(true);
        let service = self.clone();
        detach(async move {
            struct ClearInFlight(Rc<Cell<bool>>);
            impl Drop for ClearInFlight {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _guard = ClearInFlight(service.refresh_in_flight.clone());
            while service.alive.get() && service.refresh_dirty.get() {
                timer(REFRESH_COALESCE_DELAY).await;
                if !service.alive.get() {
                    break;
                }
                service.refresh_dirty.set(false);
                let include_workspaces = service.refresh_workspaces_pending.replace(false);
                service
                    .reload_sessions_with_options(include_workspaces)
                    .await;
            }
        });
    }

    fn schedule_transient_refresh_retry(&self) {
        if !self.alive.get() || self.refresh_retry_scheduled.replace(true) {
            return;
        }
        let service = self.clone();
        detach(async move {
            struct ClearRetry(Rc<Cell<bool>>);
            impl Drop for ClearRetry {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _guard = ClearRetry(service.refresh_retry_scheduled.clone());
            timer(REFRESH_TRANSIENT_RETRY_DELAY).await;
            if service.alive.get() {
                service.refresh();
            }
        });
    }

    fn handle_reload_sessions_error(&self, error: &BackendError) {
        if is_transient_rpc_error(error) {
            // Transient RPC timeouts ("without changing socket state") and
            // concurrency limits leave the WebSocket open: keep the live
            // connection status intact and retry once after a short backoff.
            log::warn!(
                "session refresh deferred: {} ({})",
                error.code,
                error.message
            );
            self.schedule_transient_refresh_retry();
        } else {
            log::warn!("session connect failed: {} ({})", error.code, error.message);
            self.connection.set(ConnectionState::Offline);
            self.connection_error.set(Some(error_text(error)));
            if error.kind == BackendErrorKind::Offline {
                // Wake the connection loop to immediately probe the socket so a
                // dead link reconnects right away instead of waiting for the
                // next periodic heartbeat tick, and a silently recovered socket
                // refreshes back to Online.
                self.probe_now.set(true);
                self.connection_wake.notify_one();
            }
        }
    }

    /// Opens the runtime's event stream and keeps it open.
    ///
    /// A phone that loses the desktop has to find it again by itself: the loop
    /// re-subscribes with a capped backoff, refetches the session list on every
    /// attempt, and leaves the connecting page (or the banner) up while it
    /// does. The service's own tasks stop with it when the runtime is replaced.
    fn start_connection(&self) {
        let service = self.clone();
        spawn(async move {
            service.connection_loop().await;
        });
    }

    async fn connection_loop(&self) {
        let mut delay = RECONNECT_MIN_MS;
        while self.alive.get() {
            if self.retry_now.replace(false) {
                delay = RECONNECT_MIN_MS;
            }
            self.probe_now.set(false);
            self.connection.set(ConnectionState::Connecting);
            // The transport's operations reuse a selected route; only
            // `connect` opens one. Without it the first session list asks for a
            // route that was never selected and comes back
            // "remote_reselection_canceled".
            let web = self.web.clone();
            let mut connect_task =
                crate::runtime::handle().spawn(async move { web.connect().await });
            let connected = loop {
                tokio::select! {
                    result = &mut connect_task => break Some(result),
                    () = self.connection_wake.notified() => {
                        if !self.alive.get() || self.retry_now.get() {
                            connect_task.abort();
                            break None;
                        }
                    }
                }
            };
            if !self.alive.get() {
                break;
            }
            let Some(connected) = connected else {
                // Interrupted by a manual retry or a network handoff (e.g.
                // leaving a dead/captive Wi-Fi back to cellular): tear down any
                // partially established transport state and retry immediately
                // on the active network.
                let web = self.web.clone();
                let _ = crate::runtime::handle()
                    .spawn(async move { web.transport().disconnect().await })
                    .await;
                delay = RECONNECT_MIN_MS;
                continue;
            };
            if let Ok(Err(error)) = &connected {
                log::warn!("session connect failed: {} ({})", error.code, error.message);
            }
            if let Ok(Ok(info)) = &connected {
                if info.server_kind != RemoteServerKind::Unknown {
                    (self.on_server_kind)(info.server_kind);
                }
                let name = info.server_display_name.trim();
                if !name.is_empty() {
                    self.runtime.set(Some(name.to_owned().into()));
                    (self.on_runtime_renamed)(name);
                }
            }
            let (failed, wait_for_manual_retry) = match &connected {
                Ok(Ok(_)) => (false, false),
                Ok(Err(error)) => {
                    self.connection.set(ConnectionState::Offline);
                    self.connection_error.set(Some(error_text(error)));
                    (true, Self::is_relay_traffic_limit_error(error))
                }
                Err(error) => {
                    self.connection.set(ConnectionState::Offline);
                    self.connection_error.set(Some(
                        format!("connecting to the runtime did not finish: {error}").into(),
                    ));
                    (true, false)
                }
            };
            if failed {
                if wait_for_manual_retry {
                    self.wait_for_retry_request().await;
                } else {
                    delay = (delay * 2).min(RECONNECT_MAX_MS);
                    self.wait_before_retry(delay).await;
                }
                continue;
            }
            let subscription = match self.backend.subscribe() {
                Ok(subscription) => subscription,
                Err(error) => {
                    self.connection.set(ConnectionState::Offline);
                    self.connection_error.set(Some(error_text(&error)));
                    delay = (delay * 2).min(RECONNECT_MAX_MS);
                    self.wait_before_retry(delay).await;
                    continue;
                }
            };
            let had_active = self.active.get_untracked();
            let is_reconnect = self.workspace_records.with_untracked(|w| !w.is_empty());
            let mut kicked_active_reload = false;
            if let Some(active) = had_active.as_deref() {
                self.mark_caches_stale_after_reconnect();
                if !self.has_pending_unknown_session_create(active)
                    && let Ok(session_id) = VibexSessionId::parse(active)
                {
                    // Start catching up the open conversation in parallel with
                    // the session/sidebar listing so the visible chat updates
                    // as soon as the socket reconnects.
                    self.reload(&session_id);
                    kicked_active_reload = true;
                }
            }
            let listed = {
                let workspace_policy = if is_reconnect {
                    WorkspaceReloadPolicy::OnUnknownOnly
                } else {
                    WorkspaceReloadPolicy::Always
                };
                let mut reload = std::pin::pin!(self.reload_sessions_with_policy(workspace_policy));
                loop {
                    tokio::select! {
                        listed = &mut reload => break Some(listed),
                        () = self.connection_wake.notified() => {
                            if !self.alive.get() || self.retry_now.get() {
                                break None;
                            }
                        }
                    }
                }
            };
            if !self.alive.get() {
                break;
            }
            let Some(listed) = listed else {
                #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
                crate::phone_control::on_transport_disconnected();
                let web = self.web.clone();
                let _ = crate::runtime::handle()
                    .spawn(async move { web.transport().disconnect().await })
                    .await;
                delay = RECONNECT_MIN_MS;
                continue;
            };
            if !listed && self.connection.get_untracked() == ConnectionState::Offline {
                // Do not enter the idle stream loop stuck in `Offline` when the
                // initial session listing failed with a non-transient transport
                // error; tear down the broken socket and reconnect.
                #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
                crate::phone_control::on_transport_disconnected();
                let web = self.web.clone();
                let _ = crate::runtime::handle()
                    .spawn(async move { web.transport().disconnect().await })
                    .await;
                if self.retry_now.get() {
                    delay = RECONNECT_MIN_MS;
                    continue;
                }
                delay = (delay * 2).min(RECONNECT_MAX_MS);
                self.wait_before_retry(delay).await;
                continue;
            }
            if listed {
                // Clear any stale liveness-probe request raised while the old
                // socket was tearing down; we just verified this fresh socket.
                self.probe_now.set(false);
                self.connection.set(ConnectionState::Online);
                self.connection_error.set(None);
                // On reconnect, incrementally catch up the open session if it
                // remained active across the disconnect and was not already
                // queued above.
                if !kicked_active_reload
                    && let Some(active) = had_active
                    && self.active.get_untracked().as_deref() == Some(active.as_str())
                    && !self.has_pending_unknown_session_create(&active)
                    && let Ok(session_id) = VibexSessionId::parse(active)
                {
                    self.reload(&session_id);
                }
            }
            let mut got_event = false;
            let mut force_disconnect = false;
            let mut immediate_reconnect = false;
            let mut subscription = subscription;
            // A socket that goes quiet is not a socket that is gone: a carrier
            // NAT, a router, or a tunnel in between can drop the mapping while
            // both ends still believe the connection is open. Nothing arrives
            // to say so — the next request simply never gets an answer, and
            // thirty seconds later the page reports a timeout on a link it
            // never suspected. The ping is what keeps the mapping alive, and
            // its failure is what tells us the link died while we were idle.
            enum ConnectionWake {
                Event(Box<BackendResult<Option<BackendEvent>>>),
                Heartbeat,
                Control,
            }
            #[derive(Clone, Copy, PartialEq, Eq)]
            enum HeartbeatMode {
                Periodic,
                ResumeProbe,
            }
            let mut heartbeat = timer(HEARTBEAT_INTERVAL);
            while self.alive.get() {
                let next = if self.retry_now.get() || self.probe_now.get() {
                    ConnectionWake::Control
                } else {
                    tokio::select! {
                        event = subscription.next() => ConnectionWake::Event(Box::new(event)),
                        () = &mut heartbeat => ConnectionWake::Heartbeat,
                        () = self.connection_wake.notified() => ConnectionWake::Control,
                    }
                };
                let heartbeat_mode = match next {
                    ConnectionWake::Heartbeat => Some(HeartbeatMode::Periodic),
                    ConnectionWake::Control => {
                        if !self.alive.get() {
                            break;
                        }
                        if self.retry_now.get() {
                            force_disconnect = true;
                            break;
                        }
                        self.probe_now
                            .replace(false)
                            .then_some(HeartbeatMode::ResumeProbe)
                    }
                    ConnectionWake::Event(event) => match *event {
                        Ok(Some(event)) => {
                            got_event = true;
                            let lost = matches!(event, BackendEvent::Disconnected);
                            self.apply_event(event);
                            if lost {
                                break;
                            }
                            None
                        }
                        _ => break,
                    },
                };
                let Some(heartbeat_mode) = heartbeat_mode else {
                    continue;
                };
                // Due a ping (either periodic or an immediate foreground resume
                // probe). Foreground resume probes use a tight budget so a
                // silently dead TCP socket fails over in seconds instead of
                // blocking behind the 45s periodic heartbeat timeout.
                let web = self.web.clone();
                let mut beat_task = crate::runtime::handle().spawn(async move {
                    match heartbeat_mode {
                        HeartbeatMode::Periodic => web.transport().heartbeat().await,
                        HeartbeatMode::ResumeProbe => {
                            web.transport()
                                .heartbeat_with_timeout(RESUME_PROBE_TIMEOUT)
                                .await
                        }
                    }
                });
                let beat = loop {
                    tokio::select! {
                        result = &mut beat_task => break Some(result),
                        () = self.connection_wake.notified() => {
                            if !self.alive.get() || self.retry_now.get() {
                                beat_task.abort();
                                break None;
                            }
                        }
                    }
                };
                match beat {
                    None => {
                        if self.retry_now.get() {
                            force_disconnect = true;
                        }
                        break;
                    }
                    Some(Ok(Err(error))) => {
                        log::warn!("heartbeat failed: {} ({})", error.code, error.message);
                        if heartbeat_mode == HeartbeatMode::ResumeProbe {
                            immediate_reconnect = true;
                        }
                        break;
                    }
                    Some(Err(error)) => {
                        log::warn!("heartbeat task failed: {error}");
                        if heartbeat_mode == HeartbeatMode::ResumeProbe {
                            immediate_reconnect = true;
                        }
                        break;
                    }
                    Some(Ok(Ok(()))) => {
                        if self.connection.get_untracked() != ConnectionState::Online {
                            self.refresh();
                        } else if self.has_pending_unknown_mutations() {
                            self.reconcile_unknown_mutations();
                        }
                    }
                }
                heartbeat = timer(HEARTBEAT_INTERVAL);
            }
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            crate::phone_control::on_transport_disconnected();
            if !self.alive.get() {
                break;
            }
            if force_disconnect {
                let web = self.web.clone();
                let _ = crate::runtime::handle()
                    .spawn(async move { web.transport().disconnect().await })
                    .await;
            }
            self.connection.set(ConnectionState::Connecting);
            if self.retry_now.get() || immediate_reconnect {
                delay = RECONNECT_MIN_MS;
                continue;
            }
            // A stream that carried events gets a fresh, short delay; one that
            // dropped at once backs off, as an unreachable runtime does.
            delay = if got_event {
                RECONNECT_MIN_MS
            } else {
                (delay * 2).min(RECONNECT_MAX_MS)
            };
            self.wait_before_retry(delay).await;
        }
        // Cleanly close any lingering socket when this SessionService is shut
        // down (for example during re-pairing, route switch, or runtime switch).
        // Going through `web.disconnect()` honors active `acquire_disconnect_guard`
        // holders so in-flight create/send submissions finish before teardown.
        let web = self.web.clone();
        let _ = crate::runtime::handle()
            .spawn(async move { web.disconnect().await })
            .await;
    }

    /// Sleeps `delay` while listening for a manual retry or shutdown wake.
    async fn wait_before_retry(&self, delay: u64) {
        if !self.alive.get() || self.retry_now.get() {
            return;
        }
        let mut sleep = timer(Duration::from_millis(delay));
        while self.alive.get() && !self.retry_now.get() {
            tokio::select! {
                () = &mut sleep => break,
                () = self.connection_wake.notified() => {}
            }
        }
    }

    /// Waits until the user explicitly triggers a retry or the service stops.
    async fn wait_for_retry_request(&self) {
        while self.alive.get() && !self.retry_now.get() {
            self.connection_wake.notified().await;
        }
    }

    fn is_relay_traffic_limit_error(error: &BackendError) -> bool {
        error.code == vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE
            || error.code == vibex_core::RelayErrorCode::TrafficLimitExceeded.as_str()
    }

    /// Lists the runtime's sessions, workspaces, and sidebar layout.
    async fn reload_sessions(&self) -> bool {
        self.reload_sessions_with_options(true).await
    }

    async fn reload_sessions_with_options(&self, include_workspaces: bool) -> bool {
        let policy = if include_workspaces {
            WorkspaceReloadPolicy::Always
        } else {
            WorkspaceReloadPolicy::IfStale
        };
        self.reload_sessions_with_policy(policy).await
    }

    async fn reload_sessions_with_policy(&self, workspace_policy: WorkspaceReloadPolicy) -> bool {
        let existing_spaces = self.workspace_records.get_untracked();
        let fetch_workspaces = match workspace_policy {
            WorkspaceReloadPolicy::Always => true,
            WorkspaceReloadPolicy::IfStale => {
                existing_spaces.is_empty() || self.workspaces_stale.get()
            }
            WorkspaceReloadPolicy::OnUnknownOnly => existing_spaces.is_empty(),
        };
        let backend = self.backend.clone();
        let workspaces = self.workspace_backend.clone();
        let sessions_fut =
            crate::runtime::handle().spawn(async move { backend.list_sessions(false).await });
        let workspaces_fut = async move {
            if !fetch_workspaces {
                return None;
            }
            crate::runtime::handle()
                .spawn(async move { workspaces.list_workspaces().await })
                .await
                .ok()
                .and_then(Result::ok)
        };
        let sidebar_fut = self.reload_sidebar();
        let (result, fetched_spaces, _sidebar_result) =
            tokio::join!(sessions_fut, workspaces_fut, sidebar_fut);
        match result {
            Ok(Ok(sessions)) => {
                let spaces = if let Some(spaces) = fetched_spaces {
                    self.workspaces_stale.set(false);
                    self.workspace_records.set(spaces.clone());
                    spaces
                } else {
                    let has_unknown_workspace = sessions.iter().any(|session| {
                        !existing_spaces
                            .iter()
                            .any(|space| space.workspace.id == session.workspace_id)
                    });
                    if has_unknown_workspace {
                        let workspaces = self.workspace_backend.clone();
                        let refreshed = crate::runtime::handle()
                            .spawn(async move { workspaces.list_workspaces().await })
                            .await
                            .ok()
                            .and_then(Result::ok);
                        if let Some(refreshed) = refreshed {
                            self.workspaces_stale.set(false);
                            self.workspace_records.set(refreshed.clone());
                            refreshed
                        } else {
                            existing_spaces
                        }
                    } else {
                        existing_spaces
                    }
                };
                self.reconcile_cached_sessions_from_listing(&sessions);
                let pending = self.pending_turn.get_untracked();
                let pending_created = self.pending_created_session.borrow().clone();
                let mut rows = sessions
                    .iter()
                    .map(|session| {
                        let mut row = summary(session, &spaces);
                        if let Some(pending) = pending.as_ref()
                            && pending.session_id == session.id.as_str()
                        {
                            if is_placeholder_session_title(session)
                                && !pending.title.trim().is_empty()
                            {
                                row.title = pending.title.clone();
                            }
                            if !self
                                .has_response_after(&pending.session_id, pending.baseline_sequence)
                            {
                                row.state = SessionState::Running;
                            }
                        }
                        row
                    })
                    .collect::<Vec<_>>();
                if let Some(created) = pending_created.as_ref()
                    && !rows.iter().any(|row| row.id == created.id)
                {
                    rows.insert(0, created.clone());
                }
                let active_exists = self.active.get_untracked().is_some_and(|active| {
                    sessions.iter().any(|session| session.id.as_str() == active)
                        || pending
                            .as_ref()
                            .is_some_and(|pending| pending.session_id == active)
                        || pending_created
                            .as_ref()
                            .is_some_and(|created| created.id == active)
                });
                self.sessions.set(rows);
                {
                    let mut states = self.session_states.borrow_mut();
                    let mut paused_turns = self.auto_continue_paused_turn_sessions.borrow_mut();
                    for session in &sessions {
                        if states.get(session.id.as_str()).is_some_and(|prev| {
                            session_snapshot_starts_a_turn(*prev, session.state)
                        }) {
                            paused_turns.remove(session.id.as_str());
                        }
                    }
                    *states = sessions
                        .iter()
                        .map(|session| (session.id.as_str().to_owned(), session.state))
                        .collect();
                }
                self.session_records.set(sessions.clone());
                // The transcript is projected from these records (the Agent
                // that ran a turn is one of them), and it was projected before
                // the first listing arrived: project it again so a turn's
                // header draws its Agent's logo rather than the default one.
                self.publish();
                if !active_exists {
                    if let Some(first) = sessions.first() {
                        self.open(first.id.as_str());
                    } else {
                        self.clear_active_session();
                    }
                } else if let Some(active) = self.active.get_untracked()
                    && let Ok(session_id) = VibexSessionId::parse(&active)
                {
                    if let Some(active_session) =
                        sessions.iter().find(|session| session.id == session_id)
                        && active_session.is_terminal()
                    {
                        if self.session_terminal_session_id.borrow().as_deref()
                            != Some(active_session.id.as_str())
                        {
                            self.open_session_terminal(&session_id);
                        } else {
                            self.apply_session_terminal_snapshot(active_session);
                        }
                    } else if self.runtime_state.borrow().is_none() {
                        self.refresh_runtime(&session_id);
                    }
                }
                self.bots.refresh_overview(self.active.get_untracked());
                let was_online = self.connection.get_untracked() == ConnectionState::Online;
                self.connection.set(ConnectionState::Online);
                self.connection_error.set(None);
                if !was_online {
                    // Reconcile any messages or new-session creations whose RPC
                    // outcome became unknown before the connection came back.
                    self.reconcile_unknown_mutations();
                }
                self.refresh_active_palettes();
                true
            }
            Ok(Err(error)) => {
                self.handle_reload_sessions_error(&error);
                false
            }
            Err(error) => {
                self.connection.set(ConnectionState::Offline);
                self.connection_error.set(Some(
                    format!("listing the sessions did not finish: {error}").into(),
                ));
                false
            }
        }
    }

    /// Keeps the per-session draft map on the device.
    fn start_draft_saver(&self) {
        let service = self.clone();
        spawn(async move {
            loop {
                timer(Duration::from_secs(1)).await;
                if !service.alive.get() {
                    break;
                }
                service.stash_draft();
                service.persist_drafts();
            }
        });
    }

    /// Holds the display awake while a turn runs or the terminal is open, when
    /// the reader asked for it.
    fn start_screen_policy(&self) {
        let service = self.clone();
        spawn(async move {
            loop {
                timer(Duration::from_millis(500)).await;
                if !service.alive.get() {
                    break;
                }
                let running = service.sessions.with(|sessions| {
                    sessions
                        .iter()
                        .any(|session| session.state == SessionState::Running)
                });
                let awake = crate::settings::keep_screen_on()
                    && (running
                        || service.terminal_visible.get_untracked()
                        || service.session_terminal_visible.get_untracked());
                crate::host::set_keep_screen_on(awake);
            }
        });
    }

    /// Presents a notification and keeps its session for a later tap.
    fn present_notification(&self, intent: vibex_core::AgentNotificationIntent) {
        let kind = match intent.kind {
            AgentNotificationKind::TurnCompleted => crate::settings::NotificationKind::Completed,
            AgentNotificationKind::ApprovalRequired { .. }
            | AgentNotificationKind::InputRequired { .. } => {
                crate::settings::NotificationKind::NeedsInput
            }
            AgentNotificationKind::TurnFailed => crate::settings::NotificationKind::Failed,
        };
        if !crate::settings::notification_allowed(kind) {
            return;
        }
        let background = nsh_core::element::lifecycle() != Lifecycle::Active;
        let active = self.active.get_untracked().as_deref() == Some(intent.session_id.as_str());
        if active && !background {
            return;
        }
        if intent.expires_at_ms <= unix_timestamp_ms() {
            return;
        }
        let body = match intent.kind {
            AgentNotificationKind::ApprovalRequired { .. } => copy::text(
                "An Agent operation is waiting for approval",
                "有一项 Agent 操作等待批准",
                "有一項 Agent 操作等待批准",
            ),
            AgentNotificationKind::InputRequired { .. } => copy::text(
                "An Agent is waiting for your input",
                "Agent 正在等待你的输入",
                "Agent 正在等待你的輸入",
            ),
            AgentNotificationKind::TurnFailed => copy::text(
                "An Agent turn failed",
                "Agent 回合执行失败",
                "Agent 回合執行失敗",
            ),
            AgentNotificationKind::TurnCompleted => copy::text(
                "An Agent completed its work",
                "Agent 已完成工作",
                "Agent 已完成工作",
            ),
        };
        let id = intent.notification_id.clone();
        self.notification_sessions
            .borrow_mut()
            .insert(id.clone(), intent.session_id.as_str().to_owned());
        spawn(async move {
            let _ = request_notification_permission().await;
            let _ = show_notification(nsh_core::notifications::Notification::new(
                id, "Vibex", body,
            ))
            .await;
        });
    }

    /// Opens the session a notification tap names.
    fn start_notification_presses(&self) {
        self.notification_generation
            .set(self.notification_generation.get().wrapping_add(1));
        let generation = self.notification_generation.get();
        let service = self.clone();
        spawn(async move {
            loop {
                let id = next_notification_press().await;
                if !service.alive.get() || service.notification_generation.get() != generation {
                    break;
                }
                // A platform without notifications answers at once with no
                // id; do not spin on it.
                if id.is_empty() {
                    timer(Duration::from_secs(1)).await;
                    continue;
                }
                let session = service.notification_sessions.borrow_mut().remove(&id);
                if let Some(session) = session {
                    service.open(&session);
                }
            }
        });
    }

    /// Moves the open composer's text into the draft map.
    fn stash_draft(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let text = self.draft.get_untracked();
        let mut drafts = self.drafts.borrow_mut();
        if text.is_empty() {
            drafts.remove(&active);
        } else {
            drafts.insert(active, text);
        }
    }

    fn persist_drafts(&self) {
        let Ok(text) = serde_json::to_string(&*self.drafts.borrow()) else {
            return;
        };
        if *self.drafts_snapshot.borrow() == text {
            return;
        }
        if Storage::set_item(DRAFTS_KEY, text.clone()).is_ok() {
            *self.drafts_snapshot.borrow_mut() = text;
        }
    }

    /// Applies one backend event to what the shell shows.
    fn apply_event(&self, event: BackendEvent) {
        match event {
            BackendEvent::Timeline(live) => {
                self.note_online();
                if self.active.get_untracked().as_deref() == Some(live.session_id.as_str()) {
                    let mut model = self.model.borrow_mut();
                    if model.session_id.as_ref() != Some(&live.session_id) {
                        drop(model);
                        let mut queue = self.pending_live_events.borrow_mut();
                        if queue.len() >= 512 {
                            queue.remove(0);
                        }
                        queue.push(live);
                    } else {
                        let was_flagged = model.needs_authoritative_refetch;
                        let changed = model.apply_live(live);
                        if !was_flagged && model.needs_authoritative_refetch {
                            self.active_has_live_gap.set(true);
                        }
                        drop(model);
                        if changed {
                            self.publish();
                        }
                    }
                } else {
                    self.apply_live_to_cached_session(live);
                }
            }
            BackendEvent::SessionUpdated(session) => {
                self.note_online();
                let previous_state = self
                    .session_states
                    .borrow_mut()
                    .insert(session.id.as_str().to_owned(), session.state);
                let has_pending_turn = self
                    .pending_turn
                    .get_untracked()
                    .is_some_and(|pending| pending.session_id == session.id.as_str());
                if previous_state
                    .is_some_and(|prev| session_snapshot_starts_a_turn(prev, session.state))
                    && !has_pending_turn
                {
                    self.clear_paused_turn_auto_continue(session.id.as_str());
                }
                self.record_sidebar_session(&session);
                let mut row = self
                    .workspace_records
                    .with(|workspaces| summary(&session, workspaces));
                let live_state = matches!(
                    session.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
                if let Some(pending) = self.pending_turn.get_untracked()
                    && pending.session_id == session.id.as_str()
                {
                    if is_placeholder_session_title(&session) && !pending.title.trim().is_empty() {
                        row.title = pending.title.clone();
                    }
                    if !live_state
                        && !self.has_response_after(&pending.session_id, pending.baseline_sequence)
                    {
                        row.state = SessionState::Running;
                    }
                }
                self.sessions.update(|sessions| {
                    if let Some(existing) =
                        sessions.iter_mut().find(|existing| existing.id == row.id)
                    {
                        *existing = row;
                    } else {
                        sessions.insert(0, row);
                    }
                });
                if self.active.get_untracked().as_deref() == Some(session.id.as_str())
                    && let Ok(session_id) = VibexSessionId::parse(session.id.as_str())
                {
                    if session.is_terminal() {
                        self.apply_session_terminal_snapshot(&session);
                    } else {
                        if live_state {
                            self.sending.set(false);
                        }
                        self.publish();
                        if !live_state || self.token_usage.get_untracked().is_none() {
                            self.refresh_token_usage(&session_id);
                        }
                        let needs_runtime_refresh = self
                            .runtime_state
                            .borrow()
                            .as_ref()
                            .is_none_or(|state| state.desired.agent_id != session.agent_id);
                        if needs_runtime_refresh {
                            self.refresh_runtime_forced(&session_id, true);
                        }
                        if !live_state {
                            self.flush_queue();
                        }
                    }
                } else {
                    self.note_background_session_updated(&session);
                }
            }
            BackendEvent::SessionsRemoved(removed) => {
                self.note_online();
                let ids = removed
                    .iter()
                    .map(|id| id.as_str().to_owned())
                    .collect::<Vec<_>>();
                self.sessions
                    .update(|sessions| sessions.retain(|session| !ids.contains(&session.id)));
                self.session_records.update(|sessions| {
                    sessions.retain(|session| !removed.contains(&session.id));
                });
                self.session_states
                    .borrow_mut()
                    .retain(|id, _| !ids.contains(id));
                self.auto_continue_paused_turn_sessions
                    .borrow_mut()
                    .retain(|id| !ids.contains(id));
                self.session_cache
                    .borrow_mut()
                    .retain(|id, _| !ids.contains(id));
                self.drafts.borrow_mut().retain(|id, _| !ids.contains(id));
                self.attachment_drafts
                    .borrow_mut()
                    .retain(|id, _| !ids.contains(id));
                self.persist_drafts();
                let active = self.active.get_untracked();
                if active.as_ref().is_some_and(|active| ids.contains(active)) {
                    self.clear_active_session();
                }
            }
            // A gap in the stream is not a reason to trust what is on screen:
            // the projection has moved on without this phone, so both the list
            // and the open transcript are read again.
            BackendEvent::Lagged { refetch, .. } => {
                self.connection.set(ConnectionState::Connecting);
                self.mark_caches_stale_after_lag();
                let target_session = refetch.session_id.clone().or_else(|| {
                    self.active
                        .get_untracked()
                        .and_then(|active| VibexSessionId::parse(active).ok())
                });
                if let Some(session_id) = target_session {
                    if self.is_terminal_session(session_id.as_str()) {
                        self.open_session_terminal(&session_id);
                    } else {
                        self.reload(&session_id);
                        self.refresh_runtime_forced(&session_id, true);
                    }
                }
                self.refresh();
            }
            BackendEvent::ProjectionInvalidated(projection) => match projection {
                BackendProjection::Files => {
                    self.invalidate_file_caches(None);
                    if self.files_open.get_untracked() {
                        self.load_tree(String::new());
                    }
                }
                BackendProjection::Git => {
                    self.invalidate_git_caches(None);
                    if self.git_open.get_untracked() {
                        self.refresh_git();
                    }
                }
                BackendProjection::Sidebar => {
                    self.refresh_sidebar_sessions();
                }
                BackendProjection::Management => {
                    // Provider/model availability changed: mark the catalogue
                    // stale and only fetch now if a runtime picker or the
                    // new-session sheet is currently visible.
                    self.runtime_catalog_stale.set(true);
                    if self.runtime_open.get_untracked()
                        && let Some(active) = self.active.get_untracked()
                        && let Ok(session_id) = VibexSessionId::parse(active)
                    {
                        self.refresh_runtime(&session_id);
                    } else if self.new_session_open.get_untracked() {
                        self.refresh_runtime_catalog_only();
                    }
                }
                BackendProjection::Usage => {
                    // Mobile does not render the usage-analytics screen; avoid
                    // triggering a full session/workspace reload after every turn.
                }
            },
            BackendEvent::RuntimeRenamed(renamed) => {
                let name = renamed.display_name.clone();
                self.runtime.set(Some(name.clone().into()));
                (self.on_runtime_renamed)(&name);
            }
            BackendEvent::DeviceRenamed(renamed) => {
                (self.on_device_renamed)(&renamed.display_name);
            }
            BackendEvent::RuntimeSelection(event) => {
                self.note_online();
                self.apply_runtime_selection(&event.session_id, event.state);
            }
            BackendEvent::Notification(intent) => {
                self.note_online();
                self.present_notification(intent);
            }
            BackendEvent::SessionInterrupted(session_id) => {
                self.note_online();
                self.pause_next_auto_continue(session_id.as_str());
            }
            BackendEvent::Disconnected => {
                self.connection.set(ConnectionState::Connecting);
            }
            _ => {}
        }
    }

    fn note_online(&self) {
        if self.connection.get_untracked() != ConnectionState::Online {
            self.connection.set(ConnectionState::Online);
            self.connection_error.set(None);
        }
    }

    /// Opens `id`: its transcript replaces what is shown.
    fn open(&self, id: &str) {
        self.open_session(id, true);
    }

    /// Switches the active session locally without firing immediate backend
    /// fetches (used for an in-flight newly created session before `create_session`
    /// completes or while its first prompt is about to be sent).
    fn open_local_session(&self, id: &str) {
        self.open_session(id, false);
    }

    fn open_session(&self, id: &str, fetch_from_backend: bool) {
        let Ok(session_id) = VibexSessionId::parse(id) else {
            self.fail(&BackendError::failed(
                "session_id_invalid",
                "the session id is not a Vibex session id",
            ));
            return;
        };
        self.mark_read(id);
        // Each session owns its draft; switching saves the one being left
        // behind and brings back what the new one had.
        let previous = self.active.get_untracked();
        let switching_session = previous.as_deref() != Some(session_id.as_str());
        let previous_workspace = self.current_workspace_id();
        let next_workspace = self.session_workspace_id(session_id.as_str());
        let same_workspace = previous_workspace.is_some() && previous_workspace == next_workspace;

        if switching_session {
            self.stash_active_session();
            self.stash_draft();
            self.attachments.set(swap_attachment_draft(
                &mut self.attachment_drafts.borrow_mut(),
                previous.as_deref(),
                id,
                self.attachments.get_untracked(),
            ));
            let stored = self
                .drafts
                .borrow()
                .get(session_id.as_str())
                .cloned()
                .unwrap_or_default();
            self.draft.set(stored);
        }

        // Always close transient workbench drawers/overlays on session switch.
        self.files_open.set(false);
        self.file_search_run
            .set(self.file_search_run.get().wrapping_add(1));
        self.files_search.set(Vec::new());
        self.files_searching.set(false);
        self.files_back();
        self.git_open.set(false);
        self.git_diff.set(None);
        self.git_error.set(None);
        self.git_remote_busy.set(None);
        self.git_branch_menu.set(false);
        self.git_message.set(String::new());
        self.git_committing.set(false);
        self.git_commit_detail.set(None);
        self.git_show_history.set(false);
        self.close_terminal();
        self.terminal_choices.set(Vec::new());

        // Files and Git belong to the session's workspace: preserve them when
        // staying in the same workspace, and stash/restore from the workspace
        // cache when switching to another worktree or project.
        if !same_workspace {
            self.stash_active_workspace();
            self.workbench_generation
                .set(self.workbench_generation.get().wrapping_add(1));
            if let Some(target_workspace) = next_workspace.as_ref()
                && self.restore_cached_workspace(target_workspace)
            {
                *self.files_workspace.borrow_mut() = Some(target_workspace.clone());
            } else {
                *self.files_workspace.borrow_mut() = next_workspace.clone();
                self.file_tree.replace(FileTreeProjection::default());
                self.files_entries.set(Vec::new());
                self.git_model.replace(GitWorkbenchState::default());
                self.git_changes.set(Vec::new());
                self.git_branch.set(None);
                self.git_branches.set(Vec::new());
                self.git_selected.set(Vec::new());
                self.git_totals.set((0, 0));
                self.git_history.set(Vec::new());
                self.git_history_more.set(false);
                self.files_tree_stale.set(true);
                self.git_status_stale.set(true);
                self.git_branches_stale.set(true);
                self.git_history_stale.set(true);
            }
        }

        self.reset_session_terminal();
        self.active.set(Some(session_id.as_str().to_owned()));
        self.bots.sync_active_session(Some(session_id.as_str()));
        self.clear_active_session_chrome();
        if self.is_terminal_session(session_id.as_str()) {
            self.conversation.set(ConversationState::Ready);
            self.open_session_terminal(&session_id);
            return;
        }
        if !fetch_from_backend {
            // Prime the empty model with `session_id` so live WS timeline events
            // arriving right after `create_session` are applied immediately instead
            // of being dropped while `model.session_id` is `None`.
            self.model.borrow_mut().session_id = Some(session_id.clone());
            self.conversation.set(ConversationState::Ready);
            if self
                .pending_turn
                .get_untracked()
                .is_some_and(|pending| pending.session_id == session_id.as_str())
            {
                self.publish();
            }
            return;
        }
        let restored = self.restore_cached_session(&session_id);
        let has_cached_items = !self.model.borrow().items.is_empty();
        if has_cached_items {
            self.conversation.set(ConversationState::Ready);
        } else {
            self.conversation.set(ConversationState::Loading);
        }
        if self
            .pending_turn
            .get_untracked()
            .is_some_and(|pending| pending.session_id == session_id.as_str())
        {
            self.publish();
        }
        // Queue the transcript read first so it does not sit behind metadata
        // RPCs on the single Relay WebSocket stream.
        self.reload(&session_id);
        self.refresh_runtime(&session_id);
        if !restored && self.token_usage.get_untracked().is_none() {
            self.refresh_token_usage(&session_id);
        }
    }

    /// Clears the active session pointer and all session-scoped composer,
    /// transcript, and sheet state.
    fn clear_active_session(&self) {
        self.reset_session_terminal();
        self.active.set(None);
        self.bots.sync_active_session(None);
        self.draft.set(String::new());
        self.attachments.set(Vec::new());
        self.conversation.set(ConversationState::Ready);
        self.clear_active_session_chrome();
    }

    /// Resets all transcript, composer-bar, runtime, and sheet state scoped to
    /// the currently open session.
    fn clear_active_session_chrome(&self) {
        self.row_detail_generation
            .set(self.row_detail_generation.get().wrapping_add(1));
        self.timeline_generation
            .set(self.timeline_generation.get().wrapping_add(1));
        self.pending_live_events.borrow_mut().clear();
        self.active_has_live_gap.set(false);
        *self.model.borrow_mut() = TimelineModel::default();
        self.adopted_turn_keys.borrow_mut().clear();
        self.turn_disclosures.borrow_mut().clear();
        self.expanded_rows.borrow_mut().clear();
        self.row_details.borrow_mut().clear();
        self.loading_row_details.borrow_mut().clear();
        self.timeline.set(Vec::new());
        self.has_older.set(false);
        self.loading_older.set(false);
        self.pending.set(None);
        self.question.set(None);
        *self.question_request.borrow_mut() = None;
        self.plan.set(None);
        self.goal.set(None);
        self.predicted_input.set(None);
        self.needs_continue.set(false);
        self.auto_continue_armed.set(false);
        self.schedule_open.set(false);
        self.history_open.set(false);
        self.history.set(Vec::new());
        self.find_open.set(false);
        self.team_open.set(false);
        self.team_tasks.set(Vec::new());
        self.team_busy.set(false);
        self.team_error.set(None);
        self.attachment_preview.set(None);
        self.sending.set(false);
        self.resolving.set(false);
        self.reset_palettes();
        self.armed_command.borrow_mut().take();
        self.armed_mentions.borrow_mut().clear();
        self.error.set(None);
        self.runtime_generation
            .set(self.runtime_generation.get().wrapping_add(1));
        self.runtime_state.replace(None);
        self.runtime_summary.set(None);
        self.runtime_option_views.set(Vec::new());
        self.runtime_reasoning.set(Vec::new());
        self.runtime_modes.set(Vec::new());
        self.runtime_features.set(Vec::new());
        self.runtime_open.set(false);
        self.runtime_busy.set(false);
        self.token_usage.set(None);
        self.editable_sequence.set(0);
        self.editing.set(false);
        *self.edit_state.borrow_mut() = None;
        self.sync_queue();
    }

    /// Puts `text` in the composer as a replacement for `sequence`.
    fn edit_message(&self, sequence: i64, text: &str) {
        let expected = self.model.borrow().authoritative_end_sequence.unwrap_or(0);
        *self.edit_state.borrow_mut() = Some(EditState {
            user_sequence: sequence,
            expected_end_sequence: expected,
        });
        self.editing.set(true);
        self.draft.set(text.to_owned());
        self.attachments.set(Vec::new());
    }

    fn cancel_edit(&self) {
        *self.edit_state.borrow_mut() = None;
        self.editing.set(false);
        self.draft.set(String::new());
    }

    /// Replaces the message the composer was opened on.
    fn replace_message(&self, text: &str) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let text = text.trim().to_owned();
        if text.is_empty() || self.sending.get_untracked() {
            return;
        }
        let Some(edit) = self.edit_state.borrow_mut().take() else {
            return;
        };
        let mentions = self.armed_mentions_for(&text);
        self.editing.set(false);
        self.clear_paused_turn_auto_continue(session_id.as_str());
        let (raw_draft, raw_attachments) = self.clear_composer_for_send();
        self.sending.set(true);
        self.error.set(None);
        let (pending_token, baseline_sequence) =
            self.begin_existing_pending_turn(&session_id, &text, &[]);
        let cached_selection = self
            .runtime_state
            .borrow()
            .as_ref()
            .map(|state| state.desired.clone());
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let selection = if let Some(selection) = cached_selection {
                Ok(Ok(selection))
            } else {
                let selection_backend = backend.clone();
                let selection_id = session_id.clone();
                crate::runtime::handle()
                    .spawn(async move {
                        selection_backend
                            .runtime_selection(selection_id)
                            .await
                            .map(|state| state.desired)
                    })
                    .await
            };
            let selection = match selection {
                Ok(Ok(selection)) => selection,
                Ok(Err(error)) => {
                    service.sending.set(false);
                    service.finish_pending_turn(pending_token);
                    if !service.has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        *service.edit_state.borrow_mut() = Some(edit);
                        service.editing.set(true);
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&error);
                    return;
                }
                Err(error) => {
                    service.sending.set(false);
                    service.finish_pending_turn(pending_token);
                    if !service.has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        *service.edit_state.borrow_mut() = Some(edit);
                        service.editing.set(true);
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&BackendError::failed(
                        "session_task_failed",
                        format!("reading the runtime did not finish: {error}"),
                    ));
                    return;
                }
            };
            let request_session = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .replace_user_message(MutationRequest::new(
                            build_replace_user_message_payload(
                                edit.user_sequence,
                                edit.expected_end_sequence,
                                request_session,
                                selection,
                                text,
                                mentions,
                            ),
                        ))
                        .await
                })
                .await;
            let is_active = service.active.get_untracked().as_deref() == Some(session_id.as_str());
            if is_active {
                service.sending.set(false);
            }
            service.finish_pending_turn(pending_token);
            match result {
                Ok(Ok(_)) => {
                    service.reload_full(&session_id);
                }
                Ok(Err(error)) => {
                    if !service.has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        if is_active {
                            *service.edit_state.borrow_mut() = Some(edit);
                            service.editing.set(true);
                        }
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&error);
                }
                Err(error) => {
                    if !service.has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        if is_active {
                            *service.edit_state.borrow_mut() = Some(edit);
                            service.editing.set(true);
                        }
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&BackendError::failed(
                        "session_task_failed",
                        format!("replacing the message did not finish: {error}"),
                    ));
                }
            }
        });
    }

    /// Collects the session's earlier prompts and opens the history sheet.
    fn open_history(&self) {
        let model = self.model.borrow();
        let mut history = Vec::new();
        for turn in model.turns().iter().rev() {
            let Some(item) = turn.user_item.as_ref() else {
                continue;
            };
            let TimelinePayload::UserMessage(message) = &item.payload else {
                continue;
            };
            if message.text.trim().is_empty() {
                continue;
            }
            history.push(ComposerHistoryEntry {
                id: item.id.as_str().to_owned(),
                text: message.text.clone(),
                sequence: item.sequence,
            });
            if history.len() >= 50 {
                break;
            }
        }
        drop(model);
        self.history.set(history);
        self.history_open.set(true);
    }

    /// Opens the runtime sheet, loading its choices when they are not held.
    fn open_runtime(&self) {
        self.runtime_open.set(true);
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        if self.runtime_state.borrow().is_none()
            || self
                .runtime_catalog
                .with_untracked(|catalog| catalog.is_none())
            || self.runtime_catalog_stale.get()
        {
            self.refresh_runtime(&session_id);
        }
    }

    /// Reads the open session's selection and/or the runtime's catalogue only
    /// when missing or marked stale.
    fn refresh_runtime(&self, session_id: &VibexSessionId) {
        self.refresh_runtime_forced(session_id, false);
    }

    fn refresh_runtime_forced(&self, session_id: &VibexSessionId, force_selection: bool) {
        let need_selection = force_selection || self.runtime_state.borrow().is_none();
        let need_catalog = (self
            .runtime_catalog
            .with_untracked(|catalog| catalog.is_none())
            || self.runtime_catalog_stale.get())
            && !self.runtime_catalog_in_flight.get();
        if !need_selection && !need_catalog {
            return;
        }
        let generation = self.runtime_generation.get().wrapping_add(1);
        self.runtime_generation.set(generation);
        if need_catalog {
            self.runtime_catalog_in_flight.set(true);
        }
        let session_id = session_id.clone();
        let service = self.clone();
        let backend = self.backend.clone();
        // `open` is commonly called from a drawer row whose reactive owner is
        // torn down the moment the drawer closes. Detaching keeps the runtime
        // fetch alive so the composer chip populates immediately on arrival.
        detach(async move {
            struct ClearCatalogInFlight(Rc<Cell<bool>>, bool);
            impl Drop for ClearCatalogInFlight {
                fn drop(&mut self) {
                    if self.1 {
                        self.0.set(false);
                    }
                }
            }
            let _catalog_guard =
                ClearCatalogInFlight(service.runtime_catalog_in_flight.clone(), need_catalog);

            // Launch only the reads that are missing or stale, concurrently.
            let state_task = need_selection.then(|| {
                let requested = session_id.clone();
                let backend = backend.clone();
                crate::runtime::handle()
                    .spawn(async move { backend.runtime_selection(requested).await })
            });
            let catalog_task = need_catalog.then(|| {
                let backend = backend.clone();
                crate::runtime::handle().spawn(async move { backend.list_runtime_options().await })
            });

            if let Some(state_task) = state_task
                && let Ok(Ok(state)) = state_task.await
            {
                if !service.alive.get() {
                    return;
                }
                if service.runtime_generation.get() == generation {
                    service.apply_runtime_selection(&session_id, state);
                } else {
                    service.update_cached_runtime_selection(&session_id, state);
                }
            }
            if let Some(catalog_task) = catalog_task
                && let Ok(Ok(catalog)) = catalog_task.await
            {
                if !service.alive.get() {
                    return;
                }
                service.runtime_catalog_stale.set(false);
                if service.runtime_generation.get() != generation {
                    // The catalogue is runtime-wide, so keep the fresher copy
                    // cached without mutating a newer session's views.
                    service.runtime_catalog.set(Some(catalog));
                    return;
                }
                service.apply_runtime_catalog(&session_id, catalog);
            }
        });
    }

    fn refresh_runtime_catalog_only(&self) {
        if self.runtime_catalog_in_flight.get() {
            return;
        }
        self.runtime_catalog_in_flight.set(true);
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            struct ClearCatalogInFlight(Rc<Cell<bool>>);
            impl Drop for ClearCatalogInFlight {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _guard = ClearCatalogInFlight(service.runtime_catalog_in_flight.clone());
            if let Ok(Ok(catalog)) = crate::runtime::handle()
                .spawn(async move { backend.list_runtime_options().await })
                .await
            {
                if !service.alive.get() {
                    return;
                }
                service.runtime_catalog_stale.set(false);
                service.runtime_catalog.set(Some(catalog.clone()));
                if let Some(active) = service.active.get_untracked()
                    && let Ok(session_id) = VibexSessionId::parse(active)
                {
                    service.apply_runtime_catalog(&session_id, catalog);
                }
            }
        });
    }

    /// Takes the session's selection: enough for the composer's chip.
    ///
    /// The chip names the Agent and the model and draws the model's mark, all
    /// of which this read answers. The picker's lists wait for the catalogue,
    /// so the chip no longer waits behind a read it does not need.
    fn apply_runtime_selection(
        &self,
        session_id: &VibexSessionId,
        state: AgentSessionRuntimeSelectionState,
    ) {
        self.update_cached_runtime_selection(session_id, state.clone());
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        self.runtime_state.replace(Some(state.clone()));
        // A catalogue already held is reused, so a selection that arrives
        // second still resolves its labels against the options on hand.
        if let Some(catalog) = self.runtime_catalog.get_untracked() {
            self.rebuild_runtime_views(&state.desired, &catalog);
        } else {
            self.rebuild_runtime_summary(&state.desired, &[]);
        }
        self.refresh_active_palettes();
    }

    /// Takes the runtime's catalogue: the picker's lists, and the labels and
    /// marks a held selection resolves against.
    fn apply_runtime_catalog(
        &self,
        session_id: &VibexSessionId,
        catalog: SessionRuntimeOptionCatalog,
    ) {
        self.runtime_catalog_stale.set(false);
        self.runtime_catalog.set(Some(catalog.clone()));
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        // The selection is cloned out before anything writes: the rebuild
        // touches signals, and a borrow held across it would panic if one of
        // their subscribers read the state back.
        let desired = self
            .runtime_state
            .borrow()
            .as_ref()
            .map(|state| state.desired.clone());
        if let Some(desired) = desired {
            self.rebuild_runtime_views(&desired, &catalog);
        }
    }

    /// Records and persists `selection` as the default, per-Agent, and per-model choice.
    fn remember_runtime_selection(
        &self,
        selection: &SessionRuntimeSelection,
        options: &[SessionRuntimeOption],
    ) {
        let mut prefs = self.runtime_prefs.borrow_mut();
        prefs.remember(selection, options);
        prefs.save_for_host(&self.bundle_host_id);
    }

    /// Resolves the preferred new-session selection from persisted preferences,
    /// falling back to the open session and then the catalogue default.
    fn resolve_new_runtime_selection(
        &self,
        options: &[SessionRuntimeOption],
        agent_id: Option<&AgentId>,
    ) -> Option<SessionRuntimeSelection> {
        let active = self.current_selection();
        self.runtime_prefs.borrow().resolve_new_session_selection(
            options,
            active.as_ref(),
            agent_id,
        )
    }

    /// Writes the chip's summary from the selection alone.
    fn rebuild_runtime_summary(
        &self,
        selection: &SessionRuntimeSelection,
        options: &[SessionRuntimeOption],
    ) {
        let views = {
            let prefs = self.runtime_prefs.borrow();
            build_runtime_views(Some(selection), options, Some(&prefs))
        };
        self.runtime_summary.set(views.summary);
    }

    fn rebuild_runtime_views(
        &self,
        selection: &SessionRuntimeSelection,
        catalog: &SessionRuntimeOptionCatalog,
    ) {
        let views = {
            let prefs = self.runtime_prefs.borrow();
            build_runtime_views(Some(selection), &catalog.options, Some(&prefs))
        };
        self.runtime_summary.set(views.summary);
        self.runtime_option_views.set(views.options);
        self.runtime_reasoning.set(views.reasoning);
        self.runtime_modes.set(views.modes);
        self.runtime_features.set(views.features);
    }

    fn rebuild_new_runtime_views(&self) {
        let views = {
            let selection = self.new_runtime_selection.borrow().clone();
            let options = self.new_runtime_options.borrow();
            let prefs = self.runtime_prefs.borrow();
            build_runtime_views(selection.as_ref(), &options, Some(&prefs))
        };
        self.new_runtime_summary.set(views.summary);
        self.new_runtime_option_views.set(views.options);
        self.new_runtime_reasoning.set(views.reasoning);
        self.new_runtime_modes.set(views.modes);
        self.new_runtime_features.set(views.features);
    }

    /// Switches the new-session draft Agent immediately to that Agent's last
    /// remembered provider, model and options (matching Desktop).
    fn choose_new_agent(&self, agent_id: &str) {
        let Ok(agent_id) = AgentId::parse(agent_id) else {
            return;
        };
        if self
            .new_runtime_selection
            .borrow()
            .as_ref()
            .is_some_and(|current| current.agent_id == agent_id)
        {
            return;
        }
        let options = self.new_runtime_options.borrow().clone();
        let Some(next) = self.resolve_new_runtime_selection(&options, Some(&agent_id)) else {
            return;
        };
        self.new_runtime_edit_gen
            .set(self.new_runtime_edit_gen.get().wrapping_add(1));
        *self.new_runtime_selection.borrow_mut() = Some(next.clone());
        self.remember_runtime_selection(&next, &options);
        self.rebuild_new_runtime_views();
        self.refresh_active_palettes();
    }

    fn choose_new_runtime(&self, id: &str) {
        let Ok(index) = id.parse::<usize>() else {
            return;
        };
        let options = self.new_runtime_options.borrow().clone();
        let Some(option) = options.get(index) else {
            return;
        };
        if option.availability != RuntimeOptionAvailability::Available {
            return;
        }
        if let Some(current) = self.new_runtime_selection.borrow().as_ref()
            && current.agent_id == option.selection.agent_id
            && current.auth_source == option.selection.auth_source
            && current.model == option.selection.model
        {
            return;
        }
        let next = self.runtime_prefs.borrow().with_remembered_options(option);
        self.new_runtime_edit_gen
            .set(self.new_runtime_edit_gen.get().wrapping_add(1));
        *self.new_runtime_selection.borrow_mut() = Some(next.clone());
        self.remember_runtime_selection(&next, &options);
        self.rebuild_new_runtime_views();
        self.refresh_active_palettes();
    }

    fn choose_new_reasoning(&self, value: &str) {
        let updated = {
            let mut slot = self.new_runtime_selection.borrow_mut();
            let Some(selection) = slot.as_mut() else {
                return;
            };
            selection.reasoning_effort = (value != "default").then(|| value.to_owned());
            selection.clone()
        };
        self.new_runtime_edit_gen
            .set(self.new_runtime_edit_gen.get().wrapping_add(1));
        let options = self.new_runtime_options.borrow().clone();
        self.remember_runtime_selection(&updated, &options);
        self.rebuild_new_runtime_views();
    }

    fn choose_new_mode(&self, value: &str) {
        let updated = {
            let mut slot = self.new_runtime_selection.borrow_mut();
            let Some(selection) = slot.as_mut() else {
                return;
            };
            selection.mode_id = (value != "default").then(|| value.to_owned());
            selection.clone()
        };
        self.new_runtime_edit_gen
            .set(self.new_runtime_edit_gen.get().wrapping_add(1));
        let options = self.new_runtime_options.borrow().clone();
        self.remember_runtime_selection(&updated, &options);
        self.rebuild_new_runtime_views();
    }

    fn choose_new_feature(&self, id: &str, value: Option<&str>) {
        let updated = {
            let mut slot = self.new_runtime_selection.borrow_mut();
            let Some(selection) = slot.as_mut() else {
                return;
            };
            if let Some(value) = value {
                selection
                    .config_values
                    .insert(id.to_owned(), value.to_owned());
            } else {
                selection.config_values.remove(id);
            }
            selection.clone()
        };
        self.new_runtime_edit_gen
            .set(self.new_runtime_edit_gen.get().wrapping_add(1));
        let options = self.new_runtime_options.borrow().clone();
        self.remember_runtime_selection(&updated, &options);
        self.rebuild_new_runtime_views();
    }

    fn choose_runtime(&self, id: &str) {
        let Ok(index) = id.parse::<usize>() else {
            return;
        };
        let catalog = self.runtime_catalog.get_untracked();
        let Some(option) = catalog.and_then(|catalog| catalog.options.get(index).cloned()) else {
            return;
        };
        if option.availability != RuntimeOptionAvailability::Available {
            return;
        }
        if let Some(current) = self.current_selection()
            && current.agent_id == option.selection.agent_id
            && current.auth_source == option.selection.auth_source
            && current.model == option.selection.model
        {
            return;
        }
        let next = self.runtime_prefs.borrow().with_remembered_options(&option);
        self.apply_selection(next);
    }

    fn choose_reasoning(&self, value: &str) {
        let Some(mut selection) = self.current_selection() else {
            return;
        };
        selection.reasoning_effort = (value != "default").then(|| value.to_owned());
        self.apply_selection(selection);
    }

    fn choose_mode(&self, value: &str) {
        let Some(mut selection) = self.current_selection() else {
            return;
        };
        selection.mode_id = (value != "default").then(|| value.to_owned());
        self.apply_selection(selection);
    }

    fn choose_feature(&self, id: &str, value: Option<&str>) {
        let Some(mut selection) = self.current_selection() else {
            return;
        };
        if let Some(value) = value {
            selection
                .config_values
                .insert(id.to_owned(), value.to_owned());
        } else {
            selection.config_values.remove(id);
        }
        self.apply_selection(selection);
    }

    /// Puts text another app shared into the composer, or starts a session
    /// with it when none is open.
    pub fn receive_shared_text(&self, text: String) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.active.get_untracked().is_some() {
            let current = self.draft.get_untracked();
            let next = if current.trim().is_empty() {
                trimmed.to_owned()
            } else {
                format!("{current}\n{trimmed}")
            };
            self.draft.set(next);
        } else {
            // Opening the page clears what a session before it left behind,
            // so the shared text is written after unless the composer is already open.
            if !self.new_session_open.get_untracked() {
                self.open_new_session();
            }
            let current = self.new_prompt.get_untracked();
            let next = if current.trim().is_empty() {
                trimmed.to_owned()
            } else {
                format!("{current}\n{trimmed}")
            };
            self.new_prompt.set(next);
        }
    }

    /// Reads staged files (images, screenshots, documents) shared from another
    /// app or captured by the screen overlay and attaches them to the active
    /// composer draft.
    pub fn receive_shared_attachments(&self, items: Vec<crate::host::SharedAttachment>) {
        if items.is_empty() {
            return;
        }
        let target_active = self.active.get_untracked().is_some();
        if !target_active && !self.new_session_open.get_untracked() {
            self.open_new_session();
        }
        let mut too_large: Option<String> = None;
        let mut read_error: Option<String> = None;
        for item in items.into_iter().take(crate::host::MAX_SHARED_ATTACHMENTS) {
            let meta = std::fs::metadata(&item.path);
            let bytes = match meta {
                Ok(m) if m.len() as usize > crate::host::MAX_SHARED_ATTACHMENT_BYTES => {
                    too_large = Some(item.label.clone());
                    let _ = std::fs::remove_file(&item.path);
                    continue;
                }
                Ok(_) => match std::fs::read(&item.path) {
                    Ok(bytes) => {
                        let _ = std::fs::remove_file(&item.path);
                        bytes
                    }
                    Err(error) => {
                        read_error = Some(format!("{}: {error}", item.label));
                        continue;
                    }
                },
                Err(error) => {
                    read_error = Some(format!("{}: {error}", item.label));
                    continue;
                }
            };
            if bytes.is_empty() {
                continue;
            }
            let seq = self.attachment_seq.get().wrapping_add(1);
            self.attachment_seq.set(seq);
            let uri = format!(
                "data:{};base64,{}",
                item.mime_type,
                base64::engine::general_purpose::STANDARD.encode(bytes)
            );
            let attachment = AttachmentItem {
                id: if target_active {
                    format!("attachment-{seq}")
                } else {
                    format!("new-attachment-{seq}")
                },
                label: item.label,
                mime_type: item.mime_type,
                uri,
            };
            if target_active {
                self.attachments.update(|list| list.push(attachment));
            } else {
                self.new_attachments.update(|list| list.push(attachment));
            }
        }
        let err_msg = if let Some(name) = too_large {
            Some(format!(
                "{name}: {}",
                copy::text(
                    "too large to attach",
                    "文件太大，无法附加",
                    "檔案太大，無法附加",
                )
            ))
        } else {
            read_error.map(|detail| {
                format!(
                    "{}: {detail}",
                    copy::text(
                        "reading shared file failed",
                        "读取分享文件失败",
                        "讀取分享檔案失敗"
                    )
                )
            })
        };
        if let Some(msg) = err_msg {
            if target_active {
                self.error.set(Some(msg.into()));
            } else {
                self.new_error.set(Some(msg.into()));
            }
        }
    }

    pub fn sync_voice_available(&self, available: bool) {
        if self.voice_available.get_untracked() != available {
            self.voice_available.set(available);
        }
    }

    pub fn start_voice_input(&self) {
        self.error.set(None);
        self.voice_cancelled.set(false);
        self.voice_auto_send.set(false);
        self.voice_partial.set(String::new());
        self.voice_recording_ms.set(0);
        self.voice_level.set(0);
        self.voice_last_partial.borrow_mut().clear();
        if crate::host::request_voice_start() {
            self.voice_listening.set(true);
        } else {
            self.voice_listening.set(false);
            self.fail_text(copy::text(
                "Voice input is unavailable on this device.",
                "当前设备暂不支持语音输入。",
                "目前裝置暫不支援語音輸入。",
            ));
        }
    }

    pub fn stop_voice_input(&self, auto_send: bool) {
        self.voice_auto_send.set(auto_send);
        self.voice_listening.set(false);
        self.voice_recording_ms.set(0);
        self.voice_level.set(0);
        crate::host::request_voice_stop();
    }

    pub fn cancel_voice_input(&self) {
        self.voice_cancelled.set(true);
        self.voice_auto_send.set(false);
        self.voice_listening.set(false);
        self.voice_partial.set(String::new());
        self.voice_recording_ms.set(0);
        self.voice_level.set(0);
        self.voice_last_partial.borrow_mut().clear();
        crate::host::request_voice_cancel();
    }

    pub fn handle_voice_event(&self, event: crate::host::VoiceEvent) {
        match event {
            crate::host::VoiceEvent::Partial(text) => {
                if self.voice_cancelled.get() {
                    return;
                }
                if !text.is_empty() {
                    *self.voice_last_partial.borrow_mut() = text.clone();
                    self.voice_partial.set(text);
                }
            }
            crate::host::VoiceEvent::Recording { elapsed_ms, level } => {
                if self.voice_cancelled.get() || !self.voice_listening.get_untracked() {
                    return;
                }
                self.voice_recording_ms.set(elapsed_ms);
                self.voice_level.set(level);
            }
            crate::host::VoiceEvent::AudioClip(clip) => {
                self.voice_listening.set(false);
                self.voice_partial.set(String::new());
                self.voice_recording_ms.set(0);
                self.voice_level.set(0);
                self.voice_last_partial.borrow_mut().clear();
                let auto_send = self.voice_auto_send.replace(false);
                if self.voice_cancelled.replace(false) {
                    let _ = std::fs::remove_file(&clip.path);
                    return;
                }
                self.receive_shared_attachments(vec![clip]);
                if auto_send
                    && self.active.get_untracked().is_some()
                    && !self.editing.get_untracked()
                    && !self.sending.get_untracked()
                {
                    let draft = self.draft.get_untracked();
                    self.send(&draft);
                }
            }
            crate::host::VoiceEvent::Final(text) => {
                self.voice_listening.set(false);
                self.voice_partial.set(String::new());
                self.voice_recording_ms.set(0);
                self.voice_level.set(0);
                let fallback = std::mem::take(&mut *self.voice_last_partial.borrow_mut());
                let auto_send = self.voice_auto_send.replace(false);
                if self.voice_cancelled.replace(false) {
                    return;
                }
                let resolved = if text.trim().is_empty() {
                    fallback.trim().to_owned()
                } else {
                    text.trim().to_owned()
                };
                if !resolved.is_empty() {
                    self.apply_voice_transcript(&resolved, auto_send);
                }
            }
            crate::host::VoiceEvent::Error(reason) => {
                self.voice_listening.set(false);
                self.voice_partial.set(String::new());
                self.voice_recording_ms.set(0);
                self.voice_level.set(0);
                self.voice_last_partial.borrow_mut().clear();
                self.voice_auto_send.set(false);
                if !self.voice_cancelled.replace(false) {
                    self.fail_text(&reason);
                }
            }
            crate::host::VoiceEvent::Ended => {
                self.voice_listening.set(false);
                self.voice_partial.set(String::new());
                self.voice_recording_ms.set(0);
                self.voice_level.set(0);
                let fallback = std::mem::take(&mut *self.voice_last_partial.borrow_mut());
                let auto_send = self.voice_auto_send.replace(false);
                if self.voice_cancelled.replace(false) {
                    return;
                }
                let trimmed = fallback.trim();
                if !trimmed.is_empty() {
                    self.apply_voice_transcript(trimmed, auto_send);
                }
            }
        }
    }

    fn apply_voice_transcript(&self, text: &str, auto_send: bool) {
        if self.active.get_untracked().is_some() {
            let current = self.draft.get_untracked();
            let combined = if current.trim().is_empty() {
                text.to_owned()
            } else {
                format!("{current} {text}")
            };
            self.draft.set(combined.clone());
            if auto_send && !self.editing.get_untracked() && !self.sending.get_untracked() {
                self.send(&combined);
            }
        } else {
            if !self.new_session_open.get_untracked() {
                self.open_new_session();
            }
            let current = self.new_prompt.get_untracked();
            let combined = if current.trim().is_empty() {
                text.to_owned()
            } else {
                format!("{current} {text}")
            };
            self.new_prompt.set(combined);
        }
    }

    /// Handles a prompt submitted from the Android floating quick-ask overlay.
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    pub fn receive_capsule_quick_ask(&self, text: String, new_session: bool) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if !new_session && self.active.get_untracked().is_some() {
            if !self.editing.get_untracked() && !self.sending.get_untracked() {
                self.draft.set(trimmed.to_owned());
                self.send(trimmed);
            } else {
                self.receive_shared_text(trimmed.to_owned());
            }
        } else {
            if !self.new_session_open.get_untracked() {
                self.open_new_session();
            }
            self.new_prompt.set(trimmed.to_owned());
        }
    }

    /// Opens the session associated with the floating status capsule and
    /// dismisses transient session overlays so the conversation is immediately visible.
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    pub fn open_capsule_session(&self, requested_id: Option<&str>) {
        self.new_session_open.set(false);
        self.team_open.set(false);
        self.schedule_open.set(false);
        self.history_open.set(false);
        self.find_open.set(false);

        let sessions = self.sessions.get_untracked();
        let active_id = self.active.get_untracked();
        let requested_valid = requested_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .filter(|id| active_id.as_deref() == Some(*id) || sessions.iter().any(|s| s.id == *id))
            .map(str::to_owned);

        let target_id = requested_valid
            .or_else(|| self.capsule_status().session_id)
            .or(active_id.clone());

        if let Some(target_id) = target_id
            && active_id.as_deref() != Some(target_id.as_str())
        {
            self.open(&target_id);
        }
    }

    /// Summarizes the current Agent/session state, title, and target session id
    /// for the floating status capsule.
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    pub fn capsule_status(&self) -> CapsuleStatusSnapshot {
        let active_id = self.active.get_untracked();
        let sessions = self.sessions.get_untracked();
        let active = active_id
            .as_deref()
            .and_then(|id| sessions.iter().find(|s| s.id == id));
        let active_title = active
            .map(|s| s.title.trim())
            .filter(|t| !t.is_empty())
            .map(str::to_owned);

        if let Some(pending) = self.pending.get_untracked() {
            let summary = active_title.unwrap_or(pending.title);
            return CapsuleStatusSnapshot {
                state: "approval_needed",
                summary,
                session_id: active_id,
            };
        }
        if let Some(question) = self.question.get_untracked() {
            let summary = active_title.unwrap_or_else(|| {
                if question.title.trim().is_empty() {
                    question.message
                } else {
                    question.title
                }
            });
            return CapsuleStatusSnapshot {
                state: "question_needed",
                summary,
                session_id: active_id,
            };
        }
        if let Some(active) = active {
            let title = active.title.clone();
            match active.state {
                SessionState::Running => {
                    return CapsuleStatusSnapshot {
                        state: "running",
                        summary: title,
                        session_id: Some(active.id.clone()),
                    };
                }
                SessionState::Waiting => {
                    return CapsuleStatusSnapshot {
                        state: "approval_needed",
                        summary: title,
                        session_id: Some(active.id.clone()),
                    };
                }
                SessionState::Failed => {
                    return CapsuleStatusSnapshot {
                        state: "failed",
                        summary: title,
                        session_id: Some(active.id.clone()),
                    };
                }
                SessionState::Idle => {
                    if let Some(running) =
                        sessions.iter().find(|s| s.state == SessionState::Running)
                    {
                        let summary = if running.title.trim().is_empty() {
                            active_title.unwrap_or_default()
                        } else {
                            running.title.clone()
                        };
                        return CapsuleStatusSnapshot {
                            state: "running",
                            summary,
                            session_id: Some(running.id.clone()),
                        };
                    }
                    if let Some(waiting) =
                        sessions.iter().find(|s| s.state == SessionState::Waiting)
                    {
                        let summary = if waiting.title.trim().is_empty() {
                            active_title.unwrap_or_default()
                        } else {
                            waiting.title.clone()
                        };
                        return CapsuleStatusSnapshot {
                            state: "approval_needed",
                            summary,
                            session_id: Some(waiting.id.clone()),
                        };
                    }
                    return CapsuleStatusSnapshot {
                        state: "idle",
                        summary: title,
                        session_id: Some(active.id.clone()),
                    };
                }
            }
        }
        if let Some(running) = sessions.iter().find(|s| s.state == SessionState::Running) {
            return CapsuleStatusSnapshot {
                state: "running",
                summary: running.title.clone(),
                session_id: Some(running.id.clone()),
            };
        }
        if let Some(waiting) = sessions.iter().find(|s| s.state == SessionState::Waiting) {
            return CapsuleStatusSnapshot {
                state: "approval_needed",
                summary: waiting.title.clone(),
                session_id: Some(waiting.id.clone()),
            };
        }
        CapsuleStatusSnapshot {
            state: "idle",
            summary: String::new(),
            session_id: active_id,
        }
    }

    pub fn set_show_token_usage(&self, enabled: bool) {
        self.show_token_usage.set(enabled);
        if enabled
            && self.token_usage.get_untracked().is_none()
            && let Some(active) = self.active.get_untracked()
            && let Ok(session_id) = VibexSessionId::parse(active)
        {
            self.refresh_token_usage(&session_id);
        }
    }

    pub fn set_show_plan_goal(&self, enabled: bool) {
        self.show_plan_goal.set(enabled);
    }

    pub fn set_show_generation_status(&self, enabled: bool) {
        self.show_generation_status.set(enabled);
        self.publish();
    }

    pub fn set_show_reasoning(&self, enabled: bool) {
        self.show_reasoning.set(enabled);
        self.publish();
    }

    pub fn set_auto_continue(&self, enabled: bool) {
        self.auto_continue.set(enabled);
        if enabled {
            self.auto_continue_paused_turn_sessions.borrow_mut().clear();
        } else {
            self.auto_continue_armed.set(false);
        }
        self.publish();
    }

    fn auto_continue_blocked_for_session(&self, session_id: &str) -> bool {
        self.auto_continue_paused_turn_sessions
            .borrow()
            .contains(session_id)
            || self
                .auto_continue_disabled_sessions
                .borrow()
                .contains(session_id)
            || self
                .auto_continue_paused
                .get_untracked()
                .iter()
                .any(|candidate| candidate == session_id)
    }

    fn pause_next_auto_continue(&self, session_id: &str) {
        self.auto_continue_paused_turn_sessions
            .borrow_mut()
            .insert(session_id.to_owned());
        if self.active.get_untracked().as_deref() == Some(session_id) {
            self.auto_continue_armed.set(false);
        }
    }

    fn clear_paused_turn_auto_continue(&self, session_id: &str) {
        self.auto_continue_paused_turn_sessions
            .borrow_mut()
            .remove(session_id);
    }

    fn open_team(&self) {
        self.team_open.set(true);
        self.refresh_team();
    }

    fn refresh_team(&self) {
        if self.team_busy.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        self.team_busy.set(true);
        self.team_error.set(None);
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .team_snapshot(TeamSnapshotRequest::new(session_id))
                        .await
                })
                .await;
            service.team_busy.set(false);
            match result {
                Ok(Ok(snapshot)) => {
                    let mut revisions = service.team_revisions.borrow_mut();
                    revisions.clear();
                    let tasks = snapshot
                        .tasks
                        .into_iter()
                        .map(|task| {
                            let id = task.task_ref.as_uri();
                            revisions.insert(id.clone(), task.revision);
                            TeamTaskView {
                                id,
                                title: task.title,
                                phase: team_phase_label(task.phase).to_owned(),
                                detail: if task.task_summary.trim().is_empty() {
                                    task.error_code.unwrap_or_default()
                                } else {
                                    task.task_summary
                                },
                                can_accept: task.phase == DelegationTaskPhase::AwaitingReview,
                                can_cancel: task.phase.is_active()
                                    && task.phase != DelegationTaskPhase::Cancelling,
                                can_interrupt: task.phase.is_active(),
                            }
                        })
                        .collect();
                    drop(revisions);
                    service.team_tasks.set(tasks);
                }
                Ok(Err(error)) => service.team_error.set(Some(error_text(&error))),
                Err(error) => service.team_error.set(Some(
                    format!("reading the team did not finish: {error}").into(),
                )),
            }
        });
    }

    fn control_team(&self, id: &str, action: TeamTaskAction) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let reference = VibexUseRef::parse(id);
        let Some(task_id) = reference.as_ref().and_then(VibexUseRef::task_id) else {
            return;
        };
        let revision = self.team_revisions.borrow().get(id).copied();
        if self.team_busy.get_untracked() {
            return;
        }
        self.team_busy.set(true);
        self.team_error.set(None);
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .control_team_task(MutationRequest::new(TeamTaskControlRequest {
                            session_id,
                            task_id,
                            action,
                            expected_revision: revision,
                        }))
                        .await
                })
                .await;
            service.team_busy.set(false);
            match result {
                Ok(Ok(_)) => service.refresh_team(),
                Ok(Err(error)) => service.team_error.set(Some(error_text(&error))),
                Err(error) => service.team_error.set(Some(
                    format!("the task action did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Starts the next turn the runtime was waiting to continue.
    fn continue_turn(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        self.clear_paused_turn_auto_continue(session_id.as_str());
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let request_session = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .continue_turn(MutationRequest::new(ContinueAgentTurnRequest {
                            session_id: request_session,
                            correlation_id: None,
                        }))
                        .await
                })
                .await;
            match result {
                Ok(Ok(_)) => service.reload(&session_id),
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("continuing the turn did not finish: {error}"),
                )),
            }
        });
    }

    /// Pauses, resumes or clears the session's goal.
    fn control_goal(&self, control: GoalControl) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let action = match control {
            GoalControl::Pause => GoalAction::Pause,
            GoalControl::Resume => GoalAction::Resume,
            GoalControl::Clear => GoalAction::Clear,
        };
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let target = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .control_goal(MutationRequest::new(AgentGoalControlRequest {
                            session_id: target,
                            action,
                            objective: None,
                            expected_revision: None,
                            correlation_id: None,
                        }))
                        .await
                })
                .await;
            match result {
                Ok(Ok(result)) => {
                    if let Some(goal) = result.goal {
                        service.goal.set(goal_view_from_snapshot(&goal));
                    }
                    service.reload(&session_id);
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("controlling the goal did not finish: {error}"),
                )),
            }
        });
    }

    fn current_selection(&self) -> Option<SessionRuntimeSelection> {
        self.runtime_state
            .borrow()
            .as_ref()
            .map(|state| state.desired.clone())
    }

    fn apply_selection(&self, desired: SessionRuntimeSelection) {
        if self.runtime_busy.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let Some(state) = self.runtime_state.borrow().clone() else {
            return;
        };
        let previous_agent_id = state.desired.agent_id.clone();
        let generation = self.runtime_generation.get().wrapping_add(1);
        self.runtime_generation.set(generation);
        self.runtime_busy.set(true);
        let service = self.clone();
        let backend = self.backend.clone();
        // Choosing reasoning, mode, or an option closes the runtime sheet right
        // after invoking this callback; detaching ensures the mutation finishes
        // instead of being cancelled with the sheet's owner.
        detach(async move {
            let requested = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .set_desired_runtime(MutationRequest::new(
                            SetDesiredAgentSessionRuntimeRequest {
                                session_id: requested,
                                idempotency_key: RequestId::new().into_string(),
                                expected_revision: state.session_revision,
                                expected_selection_revision: state.selection_revision,
                                desired,
                                interaction: RuntimeSelectionInteraction::Seamless,
                            },
                        ))
                        .await
                })
                .await;
            if !service.alive.get()
                || service.active.get_untracked().as_deref() != Some(session_id.as_str())
                || service.runtime_generation.get() != generation
            {
                return;
            }
            service.runtime_busy.set(false);
            match result {
                Ok(Ok(state)) => {
                    service.runtime_state.replace(Some(state.clone()));
                    service.update_cached_runtime_selection(&session_id, state.clone());
                    if let Some(catalog) = service.runtime_catalog.get_untracked() {
                        service.remember_runtime_selection(&state.desired, &catalog.options);
                        service.rebuild_runtime_views(&state.desired, &catalog);
                    } else {
                        service.remember_runtime_selection(&state.desired, &[]);
                        service.rebuild_runtime_summary(&state.desired, &[]);
                    }
                    if state.desired.agent_id != previous_agent_id {
                        service.refresh_sidebar_sessions();
                    }
                    service.refresh_active_palettes();
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("changing the runtime did not finish: {error}"),
                )),
            }
        });
    }

    /// Sends `text` to the open session, or queues it while a turn is live.
    fn send(&self, text: &str) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let text = text.trim().to_owned();
        let attachments = self.attachments.get_untracked();
        if text.is_empty() && attachments.is_empty() {
            return;
        }
        if let Some(command) = matching_armed_command(self.armed_command.borrow().as_ref(), &text) {
            if self.sending.get_untracked() && !self.turn_live() {
                return;
            }
            self.execute_command(command, text, attachments, true);
            return;
        }
        let mentions = self.armed_mentions_for(&text);
        if self.turn_live() {
            self.enqueue(active, text, attachments, mentions);
            return;
        }
        if self.sending.get_untracked() {
            return;
        }
        self.deliver(text, attachments, mentions, true);
    }

    fn turn_live(&self) -> bool {
        let Some(active) = self.active.get_untracked() else {
            return false;
        };
        self.session_states
            .borrow()
            .get(&active)
            .is_some_and(|state| {
                matches!(
                    state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
            })
            || self
                .pending_turn
                .get_untracked()
                .is_some_and(|pending| pending.session_id == active)
    }

    fn armed_mentions_for(&self, text: &str) -> Vec<VibexUseMention> {
        armed_mentions_matching(&self.armed_mentions.borrow(), text)
    }

    /// Runs the `/` command the draft names instead of sending it as prose.
    fn execute_command(
        &self,
        entry: AgentCommandEntry,
        text: String,
        attachments: Vec<AttachmentItem>,
        from_composer: bool,
    ) {
        self.execute_command_with_fallback(entry, text, attachments, from_composer, None);
    }

    fn execute_command_with_fallback(
        &self,
        entry: AgentCommandEntry,
        text: String,
        attachments: Vec<AttachmentItem>,
        from_composer: bool,
        fallback_restore: Option<(String, Vec<AttachmentItem>)>,
    ) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let Some((name, arguments)) = parse_slash_command_invocation(&text) else {
            return;
        };
        self.clear_paused_turn_auto_continue(session_id.as_str());
        let composer_snapshot = if from_composer {
            Some(self.clear_composer_for_send())
        } else {
            self.armed_command.borrow_mut().take();
            self.armed_mentions.borrow_mut().clear();
            fallback_restore
        };
        self.sending.set(true);
        self.error.set(None);
        let (pending_token, baseline_sequence) = if from_composer {
            self.begin_existing_pending_turn(&session_id, &text, &attachments)
        } else {
            self.existing_or_new_pending_turn(&session_id, &text, &attachments)
        };
        let service = self.clone();
        let web = self.web.clone();
        let backend = self.backend.clone();
        // A slash command can be dispatched from the composer or from the
        // new-session handover after its sheet closes, so the task must outlive
        // the transient view scope.
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let sends = attachments
                .iter()
                .map(|item| MessageAttachment {
                    label: item.label.clone(),
                    mime_type: Some(item.mime_type.clone()),
                    uri: Some(item.uri.clone()),
                    inline_text_offset: None,
                })
                .collect::<Vec<_>>();
            let request_session = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .execute_agent_command(MutationRequest::new(AgentCommandExecuteRequest {
                            session_id: request_session,
                            command_id: Some(entry.id),
                            trigger: AgentCommandTrigger::Slash,
                            source_kind: entry.source_kind,
                            command_text: text,
                            command_name: Some(name),
                            arguments,
                            prompt_id: entry.prompt_id,
                            attachments: sends,
                            reasoning_effort: None,
                            correlation_id: None,
                        }))
                        .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            if service.active.get_untracked().as_deref() == Some(session_id.as_str()) {
                service.sending.set(false);
            }
            match result {
                Ok(Ok(result)) => {
                    service.finish_pending_turn(pending_token);
                    if result.status == AgentCommandExecuteStatus::Failed {
                        if let Some((raw_draft, raw_attachments)) = composer_snapshot
                            && !service.has_authoritative_turn_after(
                                session_id.as_str(),
                                baseline_sequence,
                            )
                        {
                            service.restore_composer_after_failed_send(
                                session_id.as_str(),
                                raw_draft,
                                raw_attachments,
                            );
                        }
                        service.publish();
                        service.fail_text(result.message.as_deref().unwrap_or(copy::text(
                            "The command could not run.",
                            "命令无法执行。",
                            "命令無法執行。",
                        )));
                    }
                    service.reload(&session_id);
                }
                Ok(Err(error)) => {
                    if is_unknown_mutation_error(&error)
                        && !service
                            .has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        // The slash command may already have reached the
                        // desktop before the link dropped. Keep the draft out
                        // of the composer until reconnect reconciles against
                        // the authoritative timeline.
                        service.queue_unknown_send(PendingUnknownSend {
                            reconcile_mode: UnknownSendReconcileMode::TimelineOnly,
                            session_id: session_id.as_str().to_owned(),
                            composer_snapshot,
                            baseline_sequence,
                            pending_token,
                        });
                        return;
                    }
                    service.finish_pending_turn(pending_token);
                    if let Some((raw_draft, raw_attachments)) = composer_snapshot
                        && !service
                            .has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&error);
                }
                Err(error) => {
                    service.finish_pending_turn(pending_token);
                    if let Some((raw_draft, raw_attachments)) = composer_snapshot
                        && !service
                            .has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&BackendError::failed(
                        "session_task_failed",
                        format!("running the command did not finish: {error}"),
                    ));
                }
            }
        });
    }

    fn schedule_message(&self, seconds: u64) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let text = self.draft.get_untracked().trim().to_owned();
        let attachments = self.attachments.get_untracked();
        if text.is_empty() && attachments.is_empty() {
            return;
        }
        let mentions = self.armed_mentions_for(&text);
        let due = unix_timestamp_ms() + (seconds as i64) * 1000;
        self.schedule_open.set(false);
        let (raw_draft, raw_attachments) = self.clear_composer_for_send();
        let service = self.clone();
        let web = self.web.clone();
        let session_id = active.clone();
        let expected_text = text.clone();
        let baseline_sequence = self
            .model
            .borrow()
            .items
            .iter()
            .filter(|item| item.session_id.as_str() == active)
            .map(|item| item.sequence)
            .max();
        // Detach from the delay sheet's owner: closing the sheet immediately
        // disposes its scope and would cancel a task tied to it before polling.
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let mutation = RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                session_id: session_id.clone(),
                text,
                attachments: attachments
                    .iter()
                    .map(|attachment| MessageAttachment {
                        label: attachment.label.clone(),
                        mime_type: Some(attachment.mime_type.clone()),
                        uri: Some(attachment.uri.clone()),
                        inline_text_offset: None,
                    })
                    .collect(),
                mentions,
                scheduled_at_ms: due,
                desired_runtime: None,
            };
            if let Err(error) = service.submit_sidebar(mutation, None).await {
                if !service.alive.get() {
                    return;
                }
                if is_unknown_mutation_error(&error) {
                    service.queue_unknown_sidebar_send(PendingUnknownSidebarSend {
                        session_id: active,
                        text: expected_text,
                        raw_draft,
                        raw_attachments,
                        baseline_sequence,
                        kind: PendingSidebarSendKind::Scheduled,
                    });
                } else {
                    service.restore_composer_after_failed_send(&active, raw_draft, raw_attachments);
                    service.fail(&error);
                }
            }
        });
    }

    fn cancel_scheduled(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Some(message_id) = *self.scheduled_message_id.borrow() else {
            return;
        };
        self.cancel_scheduled_send(&active, message_id);
    }

    /// Takes the deadline off one queued message, leaving it queued.
    fn cancel_scheduled_send(&self, session_id: &str, message_id: u64) {
        let service = self.clone();
        let session_id = session_id.to_owned();
        detach(async move {
            let mutation = RemoteSidebarOrganizationMutation::SetScheduledSend {
                session_id,
                message_id,
                scheduled_at_ms: None,
            };
            if let Err(error) = service.submit_sidebar(mutation, None).await {
                service.fail(&error);
            }
        });
    }

    /// Moves one queued message's deadline to `seconds` from now.
    fn reschedule_scheduled_send(&self, session_id: &str, message_id: u64, seconds: u64) {
        let service = self.clone();
        let session_id = session_id.to_owned();
        let due = unix_timestamp_ms() + (seconds as i64) * 1000;
        detach(async move {
            let mutation = RemoteSidebarOrganizationMutation::SetScheduledSend {
                session_id,
                message_id,
                scheduled_at_ms: Some(due),
            };
            if let Err(error) = service.submit_sidebar(mutation, None).await {
                service.fail(&error);
            }
        });
    }

    fn set_folder_auto_archive(&self, folder_id: &str, days: Option<u8>) {
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetFolderAutoArchive {
            folder_id: folder_id.to_owned(),
            days,
        });
    }

    fn toggle_project_new_session_location(&self, project_id: &str) {
        let next = match self
            .sidebar_view
            .with(|view| view.project_location_preferences.get(project_id).copied())
        {
            Some(NewSessionLocation::NewWorktree) => {
                RemoteSidebarNewSessionLocation::CurrentCheckout
            }
            _ => RemoteSidebarNewSessionLocation::NewWorktree,
        };
        self.sidebar_mutation(
            RemoteSidebarOrganizationMutation::SetProjectNewSessionLocation {
                project_id: project_id.to_owned(),
                location: next,
            },
        );
    }

    fn resume_auto_continue(&self, id: &str) {
        self.clear_paused_turn_auto_continue(id);
        self.sidebar_mutation(
            RemoteSidebarOrganizationMutation::SetSessionAutoContinuePaused {
                session_ids: vec![id.to_owned()],
                paused: false,
            },
        );
    }

    /// Removes a project from the workbench, after the caller confirmed it.
    ///
    /// The row leaves the drawer at once and the authority is asked
    /// afterwards: the request crosses the network, and a list that only
    /// changed once it answered looked like the command had done nothing. A
    /// failure puts the project back, so the drawer never claims a removal the
    /// runtime did not make.
    fn remove_project(&self, id: &str) {
        let Ok(project_id) = ProjectId::parse(id) else {
            return;
        };
        let service = self.clone();
        let backend = self.workspace_backend.clone();
        let removed = id.to_owned();
        self.forget_project(&removed);
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .delete_project(MutationRequest::new(project_id))
                        .await
                })
                .await;
            match result {
                Ok(Ok(())) => {
                    service.reload_sessions().await;
                }
                Ok(Err(error)) => {
                    service.fail(&error);
                    service.reload_sessions().await;
                }
                Err(error) => {
                    service.fail(&BackendError::failed(
                        "project_remove_task_failed",
                        format!("removing the project did not finish: {error}"),
                    ));
                    service.reload_sessions().await;
                }
            }
        });
    }

    /// Drops a project's rows from the drawer before the authority answers.
    fn forget_project(&self, project_id: &str) {
        self.session_records.update(|sessions| {
            sessions.retain(|session| session.project_id.as_str() != project_id)
        });
        self.sessions.update(|sessions| {
            sessions.retain(|session| session.project_id != project_id);
        });
        self.workspace_records
            .update(|spaces| spaces.retain(|space| space.project.id.as_str() != project_id));
        self.sidebar_view.update(|view| {
            view.organization
                .placements
                .retain(|placement| placement.item.id() != project_id);
        });
        if self.active.get_untracked().is_some_and(|active| {
            !self
                .sessions
                .with(|sessions| sessions.iter().any(|session| session.id == active))
        }) {
            self.clear_active_session();
        }
    }

    fn enqueue(
        &self,
        session: String,
        text: String,
        attachments: Vec<AttachmentItem>,
        mentions: Vec<VibexUseMention>,
    ) {
        let (raw_draft, raw_attachments) = self.clear_composer_for_send();
        let service = self.clone();
        let web = self.web.clone();
        let expected_text = text.clone();
        let baseline_sequence = self
            .model
            .borrow()
            .items
            .iter()
            .filter(|item| item.session_id.as_str() == session)
            .map(|item| item.sequence)
            .max();
        // Clearing the draft while a turn is running flips the composer's
        // `dynamic` button back from Send to Stop, disposing the Send button's
        // owner immediately after this handler returns. Detach the RPC so it
        // outlives that transient button branch.
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let mutation = RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                session_id: session.clone(),
                text,
                attachments: attachments
                    .iter()
                    .map(|attachment| MessageAttachment {
                        label: attachment.label.clone(),
                        mime_type: Some(attachment.mime_type.clone()),
                        uri: Some(attachment.uri.clone()),
                        inline_text_offset: None,
                    })
                    .collect(),
                mentions,
                desired_runtime: None,
            };
            if let Err(error) = service.submit_sidebar(mutation, None).await {
                if !service.alive.get() {
                    return;
                }
                if is_unknown_mutation_error(&error) {
                    service.queue_unknown_sidebar_send(PendingUnknownSidebarSend {
                        session_id: session,
                        text: expected_text,
                        raw_draft,
                        raw_attachments,
                        baseline_sequence,
                        kind: PendingSidebarSendKind::Queued,
                    });
                } else {
                    service.restore_composer_after_failed_send(
                        &session,
                        raw_draft,
                        raw_attachments,
                    );
                    service.fail(&error);
                }
            }
        });
    }

    fn sync_queue(&self) {
        let Some(active) = self.active.get_untracked() else {
            self.queued.set(Vec::new());
            self.queue_paused.set(false);
            self.queue_manual.set(false);
            self.scheduled.set(false);
            *self.scheduled_message_id.borrow_mut() = None;
            return;
        };
        let snapshot = self.sidebar_snapshot.borrow();
        self.queued.set(queued_views(&snapshot, &active));
        self.queue_paused
            .set(snapshot.paused_queue_session_ids.contains(&active));
        self.queue_manual
            .set(snapshot.manual_queue_session_ids.contains(&active));
        let schedule = snapshot
            .scheduled_sends
            .iter()
            .find(|send| send.session_id == active);
        self.scheduled.set(schedule.is_some());
        *self.scheduled_message_id.borrow_mut() = schedule.map(|send| send.message_id);
    }

    fn send_queued(&self, id: u64) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SendQueuedSendNow {
            session_id: active,
            message_id: id,
        });
    }

    fn move_queued(&self, id: u64, delta: isize) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let queued = self.queued.get_untracked();
        let Some(index) = queued.iter().position(|message| message.id == id) else {
            return;
        };
        let target = index as isize + delta;
        if target < 0 || target >= queued.len() as isize {
            return;
        }
        let before = queued.get(target as usize).map(|message| message.id);
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::MoveQueuedSend {
            session_id: active,
            message_id: id,
            before_message_id: before,
        });
    }

    fn remove_queued(&self, id: u64) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::RemoveQueuedSend {
            session_id: active,
            message_id: id,
        });
    }

    fn edit_queued(&self, id: u64, text: String) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let existing = self
            .sidebar_snapshot
            .borrow()
            .queued_sends
            .iter()
            .find(|message| message.session_id == active && message.message_id == id)
            .cloned();
        let (attachments, mentions) = existing
            .map(|message| (message.attachments, message.mentions))
            .unwrap_or_default();
        let trimmed = text.trim().to_owned();
        if trimmed.is_empty() && attachments.is_empty() {
            return;
        }
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetQueuedSend {
            session_id: active,
            message_id: id,
            text: trimmed,
            attachments,
            mentions,
        });
    }

    fn schedule_queued(&self, id: u64, delay_seconds: Option<u64>) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        match delay_seconds {
            Some(seconds) => self.reschedule_scheduled_send(&active, id, seconds),
            None => self.cancel_scheduled_send(&active, id),
        }
    }

    fn clear_queue(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        for message in self.queued.get_untracked() {
            self.sidebar_mutation(RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                session_id: active.clone(),
                message_id: message.id,
            });
        }
    }

    fn toggle_queue_manual(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let manual = !self.queue_manual.get_untracked();
        self.queue_manual.set(manual);
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetQueueManual {
            session_id: active,
            manual,
        });
    }

    fn toggle_queue_paused(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let paused = !self.queue_paused.get_untracked();
        self.queue_paused.set(paused);
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetQueuePaused {
            session_id: active,
            paused,
        });
    }

    fn flush_queue(&self) {}

    fn deliver(
        &self,
        text: String,
        attachments: Vec<AttachmentItem>,
        mentions: Vec<VibexUseMention>,
        from_composer: bool,
    ) {
        self.deliver_with_selection(text, attachments, mentions, from_composer, None);
    }

    fn deliver_with_selection(
        &self,
        text: String,
        attachments: Vec<AttachmentItem>,
        mentions: Vec<VibexUseMention>,
        from_composer: bool,
        selection_override: Option<SessionRuntimeSelection>,
    ) {
        self.deliver_with_selection_and_fallback(
            text,
            attachments,
            mentions,
            from_composer,
            selection_override,
            None,
        );
    }

    fn deliver_with_selection_and_fallback(
        &self,
        text: String,
        attachments: Vec<AttachmentItem>,
        mentions: Vec<VibexUseMention>,
        from_composer: bool,
        selection_override: Option<SessionRuntimeSelection>,
        fallback_restore: Option<(String, Vec<AttachmentItem>)>,
    ) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        self.clear_paused_turn_auto_continue(session_id.as_str());
        let composer_snapshot = if from_composer {
            Some(self.clear_composer_for_send())
        } else {
            self.armed_command.borrow_mut().take();
            self.armed_mentions.borrow_mut().clear();
            fallback_restore
        };
        self.sending.set(true);
        self.error.set(None);
        let (pending_token, baseline_sequence) = if from_composer {
            self.begin_existing_pending_turn(&session_id, &text, &attachments)
        } else {
            self.existing_or_new_pending_turn(&session_id, &text, &attachments)
        };
        let cached_selection = selection_override.or_else(|| {
            self.runtime_state
                .borrow()
                .as_ref()
                .map(|state| state.desired.clone())
        });
        let after_sequence = {
            let model = self.model.borrow();
            if model.session_id.as_ref() == Some(&session_id)
                && !model.items.is_empty()
                && !self.active_has_live_gap.get()
            {
                model
                    .authoritative_end_sequence
                    .or_else(|| model.items.last().map(|item| item.sequence))
            } else {
                None
            }
        };
        let service = self.clone();
        let web = self.web.clone();
        let backend = self.backend.clone();
        let active_bot_id = self.bots.bot_for_session(session_id.as_str());
        let bot_backend = self.bots.bot_backend();
        // A prompt is sent from the composer, and from the new-session sheet
        // that closes the moment it hands its draft over: the message must
        // outlive both.
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let sends = attachments
                .iter()
                .map(|item| MessageAttachment {
                    label: item.label.clone(),
                    mime_type: Some(item.mime_type.clone()),
                    uri: Some(item.uri.clone()),
                    inline_text_offset: None,
                })
                .collect::<Vec<_>>();
            let is_bot_session = active_bot_id.is_some();
            let result = if let Some(bot_id) = active_bot_id {
                let request = SendBotMessageRequest {
                    bot_id,
                    session_id: Some(session_id.clone()),
                    text,
                    attachments: sends,
                    desired_runtime: cached_selection,
                    sender_label: Some("Owner (Mobile)".to_owned()),
                };
                crate::runtime::handle()
                    .spawn(send_bot_and_refetch(
                        bot_backend,
                        backend,
                        session_id.clone(),
                        request,
                        after_sequence,
                    ))
                    .await
            } else {
                crate::runtime::handle()
                    .spawn(send_and_refetch(
                        backend,
                        session_id.clone(),
                        text,
                        sends,
                        mentions,
                        cached_selection,
                        after_sequence,
                    ))
                    .await
            };
            if !service.alive.get() {
                return;
            }
            if service.active.get_untracked().as_deref() == Some(session_id.as_str()) {
                service.sending.set(false);
            }
            match result {
                Ok(SendAndRefetchOutcome::Sent { timeline }) => {
                    // The authority already accepted the message — never restore
                    // `composer_snapshot`, even if the trailing timeline refetch
                    // failed because the app backgrounded right after send.
                    match timeline {
                        Ok(outcome) => {
                            // Apply the authoritative timeline BEFORE settling `pending_turn`
                            // so `publish()` adopts the optimistic rows' render keys and keeps
                            // the live working header steady until `SessionUpdated(Running)`
                            // or an authoritative response arrives.
                            service.apply_timeline_outcome(&session_id, outcome);
                            if !service.has_authoritative_turn_after(
                                session_id.as_str(),
                                baseline_sequence,
                            ) {
                                service.finish_pending_turn(pending_token);
                                service.publish();
                            }
                        }
                        Err(error) => {
                            log::warn!(
                                "post-send timeline refetch failed after confirmed send: {} ({})",
                                error.code,
                                error.message
                            );
                            if error.kind != BackendErrorKind::Offline {
                                service.reload(&session_id);
                            }
                        }
                    }
                    if is_bot_session {
                        service
                            .bots
                            .refresh_overview(Some(session_id.as_str().to_owned()));
                    }
                    crate::settings::haptic(nsh_core::Haptic::Notification(
                        nsh_core::HapticNotification::Success,
                    ));
                }
                Ok(SendAndRefetchOutcome::SendFailed {
                    error,
                    unknown_reconcile,
                }) => {
                    if let Some(reconcile_mode) = unknown_reconcile
                        && !service
                            .has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        // The send may already have reached the desktop before
                        // the link dropped. Keep the draft out of the composer
                        // until reconnect reconciles the authoritative status.
                        service.queue_unknown_send(PendingUnknownSend {
                            reconcile_mode,
                            session_id: session_id.as_str().to_owned(),
                            composer_snapshot,
                            baseline_sequence,
                            pending_token,
                        });
                        return;
                    }
                    service.finish_pending_turn(pending_token);
                    if let Some((raw_draft, raw_attachments)) = composer_snapshot
                        && !service
                            .has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&error);
                }
                Err(error) => {
                    service.finish_pending_turn(pending_token);
                    if let Some((raw_draft, raw_attachments)) = composer_snapshot
                        && !service
                            .has_authoritative_turn_after(session_id.as_str(), baseline_sequence)
                    {
                        service.restore_composer_after_failed_send(
                            session_id.as_str(),
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    service.publish();
                    service.fail(&BackendError::failed(
                        "session_task_failed",
                        format!("sending the message did not finish: {error}"),
                    ));
                }
            }
        });
    }

    /// Applies either a full page or an incremental tail delta for `session_id`,
    /// preserving concurrent live events and already-loaded older history when
    /// an incremental reload fell back to a newest-window page.
    fn apply_timeline_outcome(&self, session_id: &VibexSessionId, outcome: TimelineFetchOutcome) {
        self.apply_timeline_outcome_with_mode(session_id, outcome, TimelineReloadMode::Incremental);
    }

    /// Applies either a full page or an incremental tail delta for `session_id`
    /// under `mode`. Explicit `Full` reloads (such as edit/fork/rollback)
    /// replace the window verbatim; `Incremental` fallbacks preserve concurrent
    /// live items strictly newer than the fetched page and contiguous older
    /// history already loaded above it.
    fn apply_timeline_outcome_with_mode(
        &self,
        session_id: &VibexSessionId,
        outcome: TimelineFetchOutcome,
        mode: TimelineReloadMode,
    ) {
        match outcome {
            TimelineFetchOutcome::Full(page) => self.apply_page_with_mode(session_id, page, mode),
            TimelineFetchOutcome::Delta {
                after_sequence,
                items,
            } => self.apply_delta(session_id, after_sequence, items),
        }
    }

    /// Projects a fetched page into the shell's rows, replacing any existing
    /// items for `session_id`.
    #[cfg(test)]
    fn apply_page(&self, session_id: &VibexSessionId, page: TimelinePage) {
        self.apply_page_with_mode(session_id, page, TimelineReloadMode::Full);
    }

    /// Projects a fetched page into the shell's rows under `mode`.
    fn apply_page_with_mode(
        &self,
        session_id: &VibexSessionId,
        page: TimelinePage,
        mode: TimelineReloadMode,
    ) {
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        self.conversation.set(ConversationState::Ready);
        let cacheable = page.omitted.is_none();
        let preserve_concurrent = mode == TimelineReloadMode::Incremental;
        let mut effective_has_older = page.has_older;
        let mut live_tail_has_gap = false;
        let buffered_live = std::mem::take(&mut *self.pending_live_events.borrow_mut());
        {
            let mut model = self.model.borrow_mut();
            let same_session = model.session_id.as_ref() == Some(session_id);
            let mut effective_leading_turn_start = page.leading_turn_start;
            let mut next_items = page.items;
            let page_start = next_items
                .iter()
                .filter(|item| item.session_id == *session_id && item.sequence >= 0)
                .map(|item| item.sequence)
                .min();
            let page_end = next_items
                .iter()
                .filter(|item| item.session_id == *session_id && item.sequence >= 0)
                .map(|item| item.sequence)
                .max();

            if preserve_concurrent && same_session && !model.items.is_empty() {
                if next_items.is_empty() {
                    // An incremental fallback that returned an empty page while
                    // live items are already held must not wipe out an active
                    // running turn.
                    next_items = model.items.clone();
                    effective_has_older = self.has_older.get_untracked();
                    effective_leading_turn_start = model.leading_turn_start;
                    live_tail_has_gap =
                        model.needs_authoritative_refetch || self.active_has_live_gap.get();
                } else {
                    // Preserve already-loaded older history when the held window
                    // connects to or overlaps the fresh page without leaving a
                    // hole in the middle.
                    let mut older_prefix = Vec::new();
                    if let Some(ps) = page_start
                        && model.items.first().is_some_and(|first| first.sequence < ps)
                        && model.items.iter().any(|item| {
                            item.session_id == *session_id && item.sequence >= ps.saturating_sub(1)
                        })
                    {
                        older_prefix.extend(
                            model
                                .items
                                .iter()
                                .filter(|item| item.session_id == *session_id && item.sequence < ps)
                                .cloned(),
                        );
                        if !older_prefix.is_empty() {
                            effective_has_older = self.has_older.get_untracked();
                            effective_leading_turn_start = model.leading_turn_start;
                        }
                    }
                    // Preserve live items strictly above `page_end` so a running
                    // turn streaming over WebSocket while `fetch_page` was in
                    // flight never disappears.
                    let mut live_tail = Vec::new();
                    if let Some(pe) = page_end {
                        live_tail.extend(
                            model
                                .items
                                .iter()
                                .filter(|item| item.session_id == *session_id && item.sequence > pe)
                                .cloned(),
                        );
                        if live_tail
                            .first()
                            .is_some_and(|first| first.sequence > pe.saturating_add(1))
                        {
                            live_tail_has_gap = true;
                        }
                    }
                    if !older_prefix.is_empty() || !live_tail.is_empty() {
                        let mut merged = Vec::with_capacity(
                            older_prefix.len() + next_items.len() + live_tail.len(),
                        );
                        merged.extend(older_prefix);
                        merged.extend(next_items);
                        merged.extend(live_tail);
                        next_items = merged;
                    }
                }
            }

            model.replace_authoritative_with_leading_turn_start(
                session_id.clone(),
                next_items,
                effective_leading_turn_start,
            );
            if live_tail_has_gap {
                model.mark_lagged();
            }
            if preserve_concurrent && !buffered_live.is_empty() {
                let newer_live: Vec<_> = buffered_live
                    .into_iter()
                    .filter(|event| {
                        event.session_id == *session_id
                            && page_end.is_none_or(|pe| event.sequence > pe)
                    })
                    .collect();
                if !newer_live.is_empty() {
                    let was_flagged = model.needs_authoritative_refetch;
                    let _ = model.apply_live_batch(newer_live);
                    if !was_flagged && model.needs_authoritative_refetch {
                        live_tail_has_gap = true;
                    }
                }
            }
        }
        self.active_has_live_gap.set(live_tail_has_gap);
        self.has_older.set(effective_has_older);
        self.publish();
        if cacheable && !live_tail_has_gap {
            self.save_cached_timeline(session_id, effective_has_older);
        }
        self.refresh_token_usage(session_id);
    }

    /// Applies an incremental forward delta above `after_sequence` without
    /// discarding already-loaded history or triggering redundant redraws.
    fn apply_delta(
        &self,
        session_id: &VibexSessionId,
        after_sequence: i64,
        items: Vec<vibex_core::TimelineItem>,
    ) {
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        let applied =
            self.model
                .borrow_mut()
                .apply_authoritative_tail(session_id, after_sequence, items);
        match applied {
            Ok(changed) => {
                self.conversation.set(ConversationState::Ready);
                self.active_has_live_gap.set(false);
                if changed {
                    self.publish();
                    self.save_cached_timeline(session_id, self.has_older.get_untracked());
                    self.refresh_token_usage(session_id);
                } else if self.token_usage.get_untracked().is_none() {
                    self.refresh_token_usage(session_id);
                }
            }
            Err(()) => {
                self.reload_full(session_id);
            }
        }
    }

    fn cache_key(&self, session_id: &VibexSessionId) -> String {
        format!("{}:{}", self.host_id(), session_id.as_str())
    }

    fn session_updated_at_ms(&self, session_id: &str) -> Option<i64> {
        self.session_records.with_untracked(|sessions| {
            sessions
                .iter()
                .find(|session| session.id.as_str() == session_id)
                .map(|session| session.updated_at_ms)
        })
    }

    fn session_workspace_id(&self, session_id: &str) -> Option<WorkspaceId> {
        self.session_records
            .with_untracked(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.id.as_str() == session_id)
                    .map(|session| session.workspace_id.clone())
            })
            .or_else(|| {
                self.sessions.with_untracked(|sessions| {
                    sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .and_then(|session| WorkspaceId::parse(session.workspace_id.as_str()).ok())
                })
            })
    }

    fn current_workspace_id(&self) -> Option<WorkspaceId> {
        self.files_workspace.borrow().clone().or_else(|| {
            let active = self.active.get_untracked()?;
            self.session_workspace_id(&active)
        })
    }

    /// Saves the active session's live transcript, expanded details, runtime
    /// selection, and token usage into the bounded in-memory LRU cache (and
    /// persists its transcript window to disk).
    fn stash_active_session(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active.as_str()) else {
            return;
        };
        let (items, leading_turn_start, needs_refetch) = {
            let model = self.model.borrow();
            if model.session_id.as_ref() != Some(&session_id) {
                return;
            }
            (
                model.items.clone(),
                model.leading_turn_start,
                model.needs_authoritative_refetch,
            )
        };
        let has_older = self.has_older.get_untracked();
        if !items.is_empty() {
            self.save_cached_timeline(&session_id, has_older);
        }
        let entry = CachedSessionState {
            touched_at_ms: unix_timestamp_ms(),
            has_older,
            leading_turn_start,
            items,
            needs_authoritative_refetch: needs_refetch,
            has_live_gap: self.active_has_live_gap.get(),
            synced_updated_at_ms: self.session_updated_at_ms(session_id.as_str()),
            row_details: self.row_details.borrow().clone(),
            expanded_rows: self.expanded_rows.borrow().clone(),
            turn_disclosures: self.turn_disclosures.borrow().clone(),
            runtime_state: self.runtime_state.borrow().clone(),
            runtime_stale: false,
            token_usage: self.token_usage.get_untracked(),
        };
        let mut cache = self.session_cache.borrow_mut();
        cache.insert(active, entry);
        evict_oldest_entries(&mut cache, SESSION_MEMORY_CACHE_LIMIT, |e| e.touched_at_ms);
    }

    /// Restores `session_id` from the in-memory LRU cache (preferred) or disk
    /// cache. Returns `true` when restored from the in-memory session cache.
    fn restore_cached_session(&self, session_id: &VibexSessionId) -> bool {
        let cached = self
            .session_cache
            .borrow_mut()
            .get_mut(session_id.as_str())
            .map(|entry| {
                entry.touched_at_ms = unix_timestamp_ms();
                entry.clone()
            });
        if let Some(cached) = cached {
            self.has_older.set(cached.has_older);
            self.active_has_live_gap.set(cached.has_live_gap);
            {
                let mut model = self.model.borrow_mut();
                model.replace_authoritative_with_leading_turn_start(
                    session_id.clone(),
                    cached.items,
                    cached.leading_turn_start,
                );
                if cached.needs_authoritative_refetch {
                    model.mark_lagged();
                }
            }
            *self.row_details.borrow_mut() = cached.row_details;
            *self.expanded_rows.borrow_mut() = cached.expanded_rows;
            *self.turn_disclosures.borrow_mut() = cached.turn_disclosures;
            self.token_usage.set(cached.token_usage);
            let session_agent_id = self.session_records.with_untracked(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.id == *session_id)
                    .map(|session| session.agent_id.clone())
            });
            if let Some(runtime_state) = cached.runtime_state
                && !cached.runtime_stale
                && session_agent_id
                    .as_ref()
                    .is_none_or(|agent| *agent == runtime_state.desired.agent_id)
            {
                self.runtime_state.replace(Some(runtime_state.clone()));
                if let Some(catalog) = self.runtime_catalog.get_untracked() {
                    self.rebuild_runtime_views(&runtime_state.desired, &catalog);
                } else {
                    self.rebuild_runtime_summary(&runtime_state.desired, &[]);
                }
            }
            self.publish();
            return true;
        }
        self.load_cached_timeline(session_id);
        false
    }

    fn apply_live_to_cached_session(&self, live: vibex_core::TimelineLiveEvent) {
        let mut cache = self.session_cache.borrow_mut();
        let Some(entry) = cache.get_mut(live.session_id.as_str()) else {
            return;
        };
        if live.sequence != live.item.sequence || live.item.session_id != live.session_id {
            return;
        }
        entry.touched_at_ms = unix_timestamp_ms();
        if entry
            .items
            .last()
            .is_some_and(|last| live.sequence > last.sequence.saturating_add(1))
        {
            entry.needs_authoritative_refetch = true;
            entry.has_live_gap = true;
        }
        if entry
            .items
            .last()
            .is_none_or(|last| live.sequence > last.sequence)
        {
            entry.items.push(live.item);
            return;
        }
        match entry
            .items
            .binary_search_by_key(&live.sequence, |item| item.sequence)
        {
            Ok(index) => entry.items[index] = live.item,
            Err(index) => entry.items.insert(index, live.item),
        }
    }

    fn note_background_session_updated(&self, session: &AgentSession) {
        let mut cache = self.session_cache.borrow_mut();
        let Some(entry) = cache.get_mut(session.id.as_str()) else {
            return;
        };
        let is_live = matches!(
            session.state,
            AgentSessionState::Running | AgentSessionState::Initializing
        );
        if is_live
            || entry
                .synced_updated_at_ms
                .is_some_and(|ts| ts != session.updated_at_ms)
        {
            entry.needs_authoritative_refetch = true;
        }
        if entry
            .runtime_state
            .as_ref()
            .is_some_and(|state| state.desired.agent_id != session.agent_id)
        {
            entry.runtime_stale = true;
        }
    }

    fn update_cached_runtime_selection(
        &self,
        session_id: &VibexSessionId,
        state: AgentSessionRuntimeSelectionState,
    ) {
        if let Some(entry) = self.session_cache.borrow_mut().get_mut(session_id.as_str()) {
            entry.runtime_state = Some(state);
            entry.runtime_stale = false;
        }
    }

    fn reconcile_cached_sessions_from_listing(&self, sessions: &[AgentSession]) {
        let mut cache = self.session_cache.borrow_mut();
        let live_ids = sessions
            .iter()
            .map(|session| session.id.as_str())
            .collect::<BTreeSet<_>>();
        cache.retain(|id, _| live_ids.contains(id.as_str()));
        for session in sessions {
            if let Some(entry) = cache.get_mut(session.id.as_str()) {
                let is_live = matches!(
                    session.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
                if is_live
                    || entry
                        .synced_updated_at_ms
                        .is_some_and(|ts| ts != session.updated_at_ms)
                {
                    entry.needs_authoritative_refetch = true;
                }
                if entry
                    .runtime_state
                    .as_ref()
                    .is_some_and(|state| state.desired.agent_id != session.agent_id)
                {
                    entry.runtime_stale = true;
                }
            }
        }
    }

    fn mark_caches_stale_after_reconnect(&self) {
        self.runtime_catalog_stale.set(true);
        self.workspaces_stale.set(true);
        self.invalidate_file_caches(None);
        self.invalidate_git_caches(None);
        for entry in self.session_cache.borrow_mut().values_mut() {
            entry.runtime_stale = true;
        }
    }

    fn mark_caches_stale_after_lag(&self) {
        self.mark_caches_stale_after_reconnect();
        self.model.borrow_mut().mark_lagged();
        for entry in self.session_cache.borrow_mut().values_mut() {
            entry.needs_authoritative_refetch = true;
        }
    }

    fn stash_active_workspace(&self) {
        let Some(workspace) = self.files_workspace.borrow().clone() else {
            return;
        };
        let file_tree = self.file_tree.borrow().clone();
        let git_model = self.git_model.borrow().clone();
        let git_branches = self.git_branches.get_untracked();
        let git_history = self.git_history.get_untracked();
        let has_data = file_tree.workspace_id().is_some()
            || git_model.status.is_some()
            || !git_branches.is_empty()
            || !git_history.is_empty();
        if !has_data {
            return;
        }
        let mut cache = self.workspace_cache.borrow_mut();
        cache.insert(
            workspace.as_str().to_owned(),
            CachedWorkspaceState {
                touched_at_ms: unix_timestamp_ms(),
                file_tree,
                files_tree_stale: self.files_tree_stale.get(),
                git_model,
                git_branch: self.git_branch.get_untracked(),
                git_totals: self.git_totals.get_untracked(),
                git_branches,
                git_history,
                git_history_more: self.git_history_more.get_untracked(),
                git_status_stale: self.git_status_stale.get(),
                git_branches_stale: self.git_branches_stale.get(),
                git_history_stale: self.git_history_stale.get(),
            },
        );
        evict_oldest_entries(&mut cache, WORKSPACE_MEMORY_CACHE_LIMIT, |e| {
            e.touched_at_ms
        });
    }

    fn restore_cached_workspace(&self, workspace: &WorkspaceId) -> bool {
        let cached = self
            .workspace_cache
            .borrow_mut()
            .get_mut(workspace.as_str())
            .map(|entry| {
                entry.touched_at_ms = unix_timestamp_ms();
                entry.clone()
            });
        let Some(cached) = cached else {
            return false;
        };
        self.file_tree.replace(cached.file_tree);
        self.publish_file_tree();
        self.files_tree_stale.set(cached.files_tree_stale);
        self.git_model.replace(cached.git_model);
        self.git_branch.set(cached.git_branch);
        self.git_totals.set(cached.git_totals);
        self.git_branches.set(cached.git_branches);
        self.git_history.set(cached.git_history);
        self.git_history_more.set(cached.git_history_more);
        self.git_status_stale.set(cached.git_status_stale);
        self.git_branches_stale.set(cached.git_branches_stale);
        self.git_history_stale.set(cached.git_history_stale);
        self.publish_git_changes();
        true
    }

    fn invalidate_file_caches(&self, workspace: Option<&WorkspaceId>) {
        match workspace {
            Some(workspace) => {
                if self.files_workspace.borrow().as_ref() == Some(workspace) {
                    self.files_tree_stale.set(true);
                }
                if let Some(entry) = self
                    .workspace_cache
                    .borrow_mut()
                    .get_mut(workspace.as_str())
                {
                    entry.files_tree_stale = true;
                }
                self.file_preview_cache
                    .borrow_mut()
                    .retain(|(ws, _), _| ws != workspace.as_str());
            }
            None => {
                self.files_tree_stale.set(true);
                for entry in self.workspace_cache.borrow_mut().values_mut() {
                    entry.files_tree_stale = true;
                }
                self.file_preview_cache.borrow_mut().clear();
            }
        }
    }

    fn invalidate_git_caches(&self, workspace: Option<&WorkspaceId>) {
        match workspace {
            Some(workspace) => {
                if self.files_workspace.borrow().as_ref() == Some(workspace) {
                    self.git_status_stale.set(true);
                    self.git_branches_stale.set(true);
                    self.git_history_stale.set(true);
                }
                if let Some(entry) = self
                    .workspace_cache
                    .borrow_mut()
                    .get_mut(workspace.as_str())
                {
                    entry.git_status_stale = true;
                    entry.git_branches_stale = true;
                    entry.git_history_stale = true;
                }
            }
            None => {
                self.git_status_stale.set(true);
                self.git_branches_stale.set(true);
                self.git_history_stale.set(true);
                for entry in self.workspace_cache.borrow_mut().values_mut() {
                    entry.git_status_stale = true;
                    entry.git_branches_stale = true;
                    entry.git_history_stale = true;
                }
            }
        }
    }

    fn load_cached_timeline(&self, session_id: &VibexSessionId) {
        let Some(cached) = load_timeline_cache().remove(&self.cache_key(session_id)) else {
            return;
        };
        if let Some(last_seq) = cached.items.last().map(|item| item.sequence) {
            self.disk_timeline_fingerprints.borrow_mut().insert(
                self.cache_key(session_id),
                (last_seq, cached.items.len(), cached.has_older),
            );
        }
        self.has_older.set(cached.has_older);
        self.model
            .borrow_mut()
            .replace_authoritative_with_leading_turn_start(
                session_id.clone(),
                cached.items,
                cached.leading_turn_start,
            );
        self.publish();
    }

    fn save_cached_timeline(&self, session_id: &VibexSessionId, has_older: bool) {
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        let (items, leading_turn_start) = {
            let model = self.model.borrow();
            (model.items.clone(), model.leading_turn_start)
        };
        let Some(last_seq) = items.last().map(|item| item.sequence) else {
            return;
        };
        let key = self.cache_key(session_id);
        let fingerprint = (last_seq, items.len(), has_older);
        if self.disk_timeline_fingerprints.borrow().get(&key).copied() == Some(fingerprint) {
            return;
        }
        let mut cache = load_timeline_cache();
        cache.insert(
            key.clone(),
            CachedTimeline {
                saved_at_ms: unix_timestamp_ms(),
                has_older,
                leading_turn_start,
                items,
            },
        );
        let keys = cache
            .iter()
            .map(|(key, entry)| (key.clone(), entry.saved_at_ms))
            .collect::<Vec<_>>();
        let mut sorted = keys;
        sorted.sort_by_key(|(_, saved_at)| *saved_at);
        while cache.len() > TIMELINE_CACHE_SESSIONS {
            if let Some((oldest, _)) = sorted.first()
                && let Some(removed) = cache.remove(oldest)
            {
                let _ = removed;
                self.disk_timeline_fingerprints.borrow_mut().remove(oldest);
                sorted.remove(0);
            } else {
                break;
            }
        }
        if let Ok(text) = serde_json::to_string(&cache)
            && Storage::set_item(TIMELINE_CACHE_KEY, text).is_ok()
        {
            self.disk_timeline_fingerprints
                .borrow_mut()
                .insert(key, fingerprint);
        }
    }

    /// Reads the session's live token counters when the display toggle is on.
    fn refresh_token_usage(&self, session_id: &VibexSessionId) {
        if !self.show_token_usage.get_untracked() {
            return;
        }
        let session_id = session_id.clone();
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let requested = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move { backend.session_token_usage(requested).await })
                .await;
            if !service.alive.get() {
                return;
            }
            if let Ok(Ok(usage)) = result {
                let view = usage.map(token_usage_view);
                if let Some(entry) = service
                    .session_cache
                    .borrow_mut()
                    .get_mut(session_id.as_str())
                {
                    entry.token_usage = view.clone();
                }
                if service.active.get_untracked().as_deref() == Some(session_id.as_str()) {
                    service.token_usage.set(view);
                }
            }
        });
    }

    /// Reads the page above the transcript and splices it in.
    fn load_older(&self) {
        if self.loading_older.get_untracked() || !self.has_older.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let Some(before) = self.model.borrow().items.first().map(|item| item.sequence) else {
            self.has_older.set(false);
            return;
        };
        let generation = self.timeline_generation.get();
        self.loading_older.set(true);
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let fetch_id = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    tokio::time::timeout(OPEN_TIMEOUT, fetch_older(backend, fetch_id, before)).await
                })
                .await;
            if !service.alive.get()
                || service.timeline_generation.get() != generation
                || service.active.get_untracked().as_deref() != Some(session_id.as_str())
            {
                return;
            }
            service.loading_older.set(false);
            match result {
                Ok(Ok(Ok(page))) => {
                    service.apply_older_page(&session_id, before, page);
                }
                Ok(Ok(Err(error))) => service.fail(&error),
                Ok(Err(_elapsed)) => service.fail_text(copy::text(
                    "Older messages did not arrive in time.",
                    "更早的消息加载超时。",
                    "更早的訊息載入逾時。",
                )),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("reading older history did not finish: {error}"),
                )),
            }
        });
    }

    /// Splices an older page in front of the active timeline, falling back to a
    /// full normalized merge if a concurrent reload overlapped the cursor.
    fn apply_older_page(
        &self,
        session_id: &VibexSessionId,
        requested_before: i64,
        page: TimelinePage,
    ) {
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        let cacheable = page.omitted.is_none();
        let added = {
            let mut model = self.model.borrow_mut();
            if model.session_id.as_ref() != Some(session_id) || model.items.is_empty() {
                return;
            }
            let current_oldest = model.items.first().map(|item| item.sequence);
            let strictly_below_held = current_oldest.is_none_or(|oldest| {
                page.items
                    .iter()
                    .all(|item| item.session_id != *session_id || item.sequence < oldest)
            });
            if strictly_below_held
                && model.prepend_authoritative_page(
                    session_id,
                    &page.items,
                    page.leading_turn_start,
                )
            {
                true
            } else {
                let cutoff = current_oldest.unwrap_or(requested_before);
                let has_strictly_older = page.items.iter().any(|item| {
                    item.session_id == *session_id && item.sequence >= 0 && item.sequence < cutoff
                });
                if has_strictly_older {
                    let had_refetch = model.needs_authoritative_refetch;
                    let mut merged = page.items;
                    merged.extend(model.items.iter().cloned());
                    model.replace_authoritative_with_leading_turn_start(
                        session_id.clone(),
                        merged,
                        page.leading_turn_start,
                    );
                    if had_refetch {
                        model.mark_lagged();
                    }
                    true
                } else {
                    false
                }
            }
        };
        let has_older = page.has_older && added;
        self.has_older.set(has_older);
        if added {
            self.publish();
            if cacheable && !self.active_has_live_gap.get() {
                self.save_cached_timeline(session_id, has_older);
            }
        }
    }

    /// Re-projects the kept model into the shell's rows.
    fn publish(&self) {
        let active = self.active.get_untracked();
        let state = active
            .as_ref()
            .and_then(|active| self.session_states.borrow().get(active).copied());
        let pending_for_active = self
            .pending_turn
            .get_untracked()
            .filter(|pending| active.as_deref() == Some(pending.session_id.as_str()));
        let model = self.model.borrow();
        let pending_has_authoritative = pending_for_active.as_ref().is_some_and(|pending| {
            model.items.iter().any(|item| {
                is_authoritative_turn_item(item)
                    && item.session_id.as_str() == pending.session_id
                    && pending
                        .baseline_sequence
                        .is_none_or(|baseline| item.sequence > baseline)
            })
        });
        let pending_has_response = pending_for_active.as_ref().is_some_and(|pending| {
            model.items.iter().any(|item| {
                item.session_id.as_str() == pending.session_id
                    && pending
                        .baseline_sequence
                        .is_none_or(|baseline| item.sequence > baseline)
                    && matches!(
                        item.payload,
                        TimelinePayload::AgentMessage(_) | TimelinePayload::Error(_)
                    )
            })
        });
        let live_state = matches!(
            state,
            Some(AgentSessionState::Running | AgentSessionState::Initializing)
        );
        // While a freshly sent turn is waiting for the runtime's `SessionUpdated(Running)`
        // event (or for its first timeline item), treat the session as running so the
        // authoritative `UserMessage` does not briefly render as a finished idle turn.
        let effective_state = if pending_for_active.is_some()
            && !live_state
            && (!pending_has_authoritative || !pending_has_response)
        {
            Some(AgentSessionState::Running)
        } else {
            state
        };
        // While `pending_for_active` has not yet produced an authoritative row
        // in `model.items`, mobile appends its own optimistic placeholder rows
        // below. Avoid asking `conversation_turns_with_reasoning_mode` to
        // synthesize a second placeholder turn above the optimistic user bubble
        // (which would otherwise jump out of the transcript on handoff), and
        // ignore `SystemNotice` rows such as `SESSION_INITIALIZING_NOTICE` so
        // desktop runtime startup never flashes an empty transcript.
        let show_optimistic_placeholder =
            pending_for_active.is_some() && !pending_has_authoritative;
        let has_visible_items = model.items.iter().any(is_authoritative_turn_item);
        let turns_state = if show_optimistic_placeholder {
            if has_visible_items {
                state.filter(|state| {
                    !matches!(
                        state,
                        AgentSessionState::Running | AgentSessionState::Initializing
                    )
                })
            } else {
                None
            }
        } else {
            effective_state
        };
        let turns_pending_active = !show_optimistic_placeholder
            && matches!(
                effective_state,
                Some(AgentSessionState::Running | AgentSessionState::Initializing)
            );
        let turns = model.conversation_turns_with_reasoning_mode(
            turns_state,
            turns_pending_active,
            ReasoningDisplayMode::LatestAtBottom,
        );
        let mut entries = Vec::new();
        let show_reasoning = self.show_reasoning.get_untracked();
        let locale = copy::language().locale();
        // The Agent the open session runs on, for the working header's mark.
        // Read from the session records, which are the runtime's own answer:
        // the summary rows are built for the drawer and may not be there yet
        // when the transcript is first projected, and an empty name draws the
        // default glyph instead of the Agent's logo.
        let turn_agent = active
            .as_deref()
            .map(|active| self.session_agent_id(active))
            .unwrap_or_default();
        if let Some(pending) = pending_for_active.as_ref()
            && pending_has_authoritative
        {
            let matched_turn = turns
                .iter()
                .find(|turn| {
                    turn.user_row.as_ref().is_some_and(|row| {
                        pending
                            .baseline_sequence
                            .is_none_or(|baseline| row.last_sequence > baseline)
                    })
                })
                .or_else(|| turns.last());
            if let Some(turn) = matched_turn {
                self.adopted_turn_keys
                    .borrow_mut()
                    .entry(turn.id.clone())
                    .or_insert_with(|| AdoptedTurnKeys {
                        user_key: format!("pending-turn:{}:{}", pending.session_id, pending.token),
                        header_key: format!(
                            "pending-header:{}:{}",
                            pending.session_id, pending.token
                        ),
                        live_key: format!("pending-live:{}:{}", pending.session_id, pending.token),
                        started_at_ms: pending.started_at_ms,
                    });
            }
        }
        let adopted_keys = self.adopted_turn_keys.borrow();
        let disclosures = self.turn_disclosures.borrow();
        for turn in &turns {
            let adopted = adopted_keys.get(&turn.id);
            let finished = activity::turn_finished(turn);
            let answered = turn
                .conclusion_row
                .as_ref()
                .is_some_and(|row| !row.body.trim().is_empty());
            if let Some(row) = turn.user_row.as_ref() {
                let mut user = self.entry_from_row(row, turn, &model.items);
                if let Some(adopted) = adopted {
                    user.render_key = Some(adopted.user_key.clone());
                }
                entries.push(user);
            }
            let mut parent = None;
            let has_visible_process_rows = turn.process_rows.iter().any(|row| {
                row.kind != TimelineRowKind::UiSurface
                    && row.kind != TimelineRowKind::UiSurfaceAction
                    && (show_reasoning || row.kind != TimelineRowKind::Reasoning)
            });
            let has_ui_surface_rows = turn
                .process_rows
                .iter()
                .any(|row| row.kind == TimelineRowKind::UiSurface);
            if has_visible_process_rows
                || has_ui_surface_rows
                || (!finished && !answered && !turn.pending_permission)
            {
                let header_agent = if !turn_agent.is_empty() {
                    turn_agent.as_str()
                } else {
                    pending_for_active
                        .as_ref()
                        .map_or("", |pending| pending.agent_id.as_str())
                };
                let mut header = process_header(turn, header_agent);
                if let Some(adopted) = adopted {
                    header.render_key = Some(adopted.header_key.clone());
                    if !finished {
                        header.started_at_ms = adopted.started_at_ms;
                    }
                }
                // A finished turn's work folds, whether or not it ended on a
                // written conclusion: the desktop's rule is the same one, and
                // its header carries the chevron for a turn that simply
                // stopped with rows to show. Keying on a conclusion alone left
                // those turns with no way to collapse their rows.
                header.expandable =
                    has_visible_process_rows && !turn.pending_permission && (finished || answered);
                header.expanded =
                    !header.expandable || disclosures.get(&header.id).copied().unwrap_or(!finished);
                parent = Some(header.id.clone());
                entries.push(header);
            }
            let conclusion_insert_before_sequence = turn
                .conclusion_row
                .as_ref()
                .filter(|conclusion| {
                    turn.process_rows.iter().any(|row| {
                        row.kind == TimelineRowKind::UiSurface
                            && row.first_sequence > conclusion.last_sequence
                    })
                })
                .map(|conclusion| conclusion.last_sequence);
            let mut conclusion_emitted = false;
            let mut groups = turn
                .process_activity_groups_with_commands_and_file_operations
                .iter()
                .peekable();
            let mut group_parent = None::<(&str, usize)>;
            let mut files = Vec::new();
            for (index, row) in turn.process_rows.iter().enumerate() {
                if !conclusion_emitted
                    && let Some(conclusion_seq) = conclusion_insert_before_sequence
                    && row.first_sequence > conclusion_seq
                    && let Some(conclusion_row) = turn.conclusion_row.as_ref()
                {
                    let mut entry = self.entry_from_row(conclusion_row, turn, &model.items);
                    entry.conclusion = true;
                    entries.push(entry);
                    conclusion_emitted = true;
                }
                if group_parent.is_some_and(|(_, end)| index >= end) {
                    group_parent = None;
                }
                if let Some(group) = groups.next_if(|group| group.start_row == index) {
                    let rows = &turn.process_rows[group.start_row..group.end_row];
                    let mut summary = ActivitySummary::default();
                    for row in rows {
                        summary.record(
                            &Activity::project(row, row_payload(row, &model.items), locale),
                            &row.id,
                        );
                    }
                    let approval = rows.iter().any(|row| row.pending_permission);
                    entries.push(TimelineEntry {
                        id: group.id.clone(),
                        kind: EntryKind::ActivityGroup,
                        title: summary.label(locale),
                        turn_id: turn.id.clone(),
                        parent_id: parent.clone(),
                        expandable: !approval,
                        expanded: approval
                            || activity::group_open(
                                turn,
                                group,
                                disclosures.get(&group.id).copied(),
                                false,
                            ),
                        streaming: rows.iter().any(|row| activity::is_running(row, !finished)),
                        ..TimelineEntry::default()
                    });
                    group_parent = Some((&group.id, group.end_row));
                }
                if row.kind == TimelineRowKind::Reasoning && !show_reasoning {
                    continue;
                }
                if row.kind == TimelineRowKind::UiSurfaceAction {
                    continue;
                }
                let mut entry = self.entry_from_row(row, turn, &model.items);
                entry.parent_id = if row.kind == TimelineRowKind::UiSurface {
                    None
                } else {
                    group_parent
                        .map(|(id, _)| id.to_owned())
                        .or_else(|| parent.clone())
                };
                if finished
                    && let Some(change) = turn_file_change(row, row_payload(row, &model.items))
                {
                    files.push(change);
                }
                entries.push(entry);
            }
            if !conclusion_emitted && let Some(row) = turn.conclusion_row.as_ref() {
                let mut entry = self.entry_from_row(row, turn, &model.items);
                entry.conclusion = true;
                entries.push(entry);
            } else if turn.conclusion_row.is_none() && !finished && !turn.pending_permission {
                if let Some(thought) = turn
                    .live_status
                    .as_deref()
                    .filter(|thought| !thought.trim().is_empty())
                    && show_reasoning
                {
                    let id = format!("reasoning-live:{}", turn.id);
                    entries.push(TimelineEntry {
                        expanded: self.expanded_rows.borrow().contains(&id),
                        id,
                        kind: EntryKind::Reasoning,
                        body: activity::reasoning_window_tail(thought).to_owned(),
                        streaming: true,
                        expandable: true,
                        turn_id: turn.id.clone(),
                        ..TimelineEntry::default()
                    });
                } else if self.show_generation_status.get_untracked() {
                    let mut live = live_turn_entry(turn);
                    if let Some(adopted) = adopted {
                        live.render_key = Some(adopted.live_key.clone());
                    }
                    entries.push(live);
                }
            }
            if !files.is_empty() {
                let mut seen = std::collections::BTreeSet::new();
                files.reverse();
                files.retain(|change| seen.insert(change.path.clone()));
                files.reverse();
                entries.push(changes_entry(turn, files));
            }
        }
        drop(disclosures);
        drop(adopted_keys);
        // The reader's own turn while the runtime has not yet emitted its
        // authoritative rows (for both a newly created session and a follow-up
        // message in an existing one): render their bubble, the working header,
        // and the generating row immediately so sending never feels frozen.
        if let Some(pending) = pending_for_active.as_ref()
            && !pending_has_authoritative
        {
            let turn_id = format!("pending-turn:{}:{}", pending.session_id, pending.token);
            let header_agent = if !turn_agent.is_empty() {
                turn_agent.clone()
            } else {
                pending.agent_id.clone()
            };
            entries.push(TimelineEntry {
                id: turn_id.clone(),
                kind: EntryKind::User,
                body: pending.text.clone(),
                attachments: pending.attachments.clone(),
                turn_id: turn_id.clone(),
                started_at_ms: pending.started_at_ms,
                ..TimelineEntry::default()
            });
            entries.push(TimelineEntry {
                id: format!("pending-header:{}:{}", pending.session_id, pending.token),
                kind: EntryKind::ProcessHeader,
                streaming: true,
                turn_id: turn_id.clone(),
                started_at_ms: pending.started_at_ms,
                complete: false,
                expandable: false,
                expanded: true,
                agent: header_agent,
                ..TimelineEntry::default()
            });
            if self.show_generation_status.get_untracked() {
                entries.push(TimelineEntry {
                    id: format!("pending-live:{}:{}", pending.session_id, pending.token),
                    kind: EntryKind::Generating,
                    title: copy::text("Agent", "Agent", "Agent").to_owned(),
                    body: format!("{}…", copy::text("Preparing", "准备中", "準備中")),
                    streaming: true,
                    turn_id,
                    started_at_ms: pending.started_at_ms,
                    ..TimelineEntry::default()
                });
            }
        }
        let latest_ended_normally = vibex_core::latest_timeline_turn_ended_normally(&model.items);
        let needs_continue = if self.conversation.get_untracked() == ConversationState::Loading
            && model.items.is_empty()
        {
            false
        } else {
            effective_state.is_some_and(|state| {
                vibex_core::agent_session_turn_requires_continuation(state, latest_ended_normally)
            })
        };
        let plan = plan_view(&model.items);
        let goal = goal_view(&model.items);
        let predicted_input = vibex_desktop_model::predicted_session_input_from_items(&model.items)
            .map(|prediction| PredictedInputView {
                item_id: SharedString::from(prediction.item_id),
                text: SharedString::from(prediction.text),
            });
        let editable = turns
            .iter()
            .rev()
            .find_map(|turn| {
                (turn.complete && !turn.pending_permission)
                    .then(|| turn.user_row.as_ref().map(|row| row.last_sequence))
                    .flatten()
            })
            .unwrap_or(0);
        drop(model);
        let inline_html_to_prefetch: Vec<(String, u32)> = entries
            .iter()
            .filter_map(|entry| entry.smart_card.as_ref())
            .filter(|card| card.is_rich_surface() && card.inline_html.is_none())
            .map(|card| (card.surface_id.clone(), card.revision))
            .collect();
        if self.timeline.with_untracked(|current| *current != entries) {
            self.timeline.set(entries);
        }
        if let Some(session_id) = active.as_deref() {
            for (surface_id, revision) in inline_html_to_prefetch {
                self.prefetch_inline_ui_surface_html(session_id, surface_id, revision);
            }
        }
        // The runtime's rows have arrived, so the placeholder turn steps aside.
        // It is dropped after the real ones are in place, never before: the
        // page must not be empty in between.
        self.settle_pending_turn();
        self.plan.set(plan);
        self.goal.set(goal);
        if self
            .predicted_input
            .with_untracked(|current| *current != predicted_input)
        {
            self.predicted_input.set(predicted_input);
        }
        self.needs_continue.set(needs_continue);
        let blocked = active
            .as_deref()
            .is_some_and(|id| self.auto_continue_blocked_for_session(id));
        if !needs_continue || blocked {
            self.auto_continue_armed.set(false);
        } else if let Some(armed_session) = active.clone()
            && self.auto_continue.get_untracked()
            && !self.auto_continue_armed.get()
        {
            self.auto_continue_armed.set(true);
            let service = self.clone();
            spawn(async move {
                timer(Duration::from_secs(2)).await;
                if service.active.get_untracked().as_deref() == Some(armed_session.as_str())
                    && service.needs_continue.get_untracked()
                    && service.auto_continue.get_untracked()
                    && !service.auto_continue_blocked_for_session(&armed_session)
                {
                    service.continue_turn();
                }
            });
        }
        self.editable_sequence.set(editable);
        self.refresh_pending();
    }

    fn entry_from_row(
        &self,
        row: &TimelineRow,
        turn: &TimelineConversationTurn,
        items: &[vibex_core::TimelineItem],
    ) -> TimelineEntry {
        let expanded = self.expanded_rows.borrow().contains(&row.id);
        let kind = entry_kind(row.kind);
        let item = row_item(row, items);
        let payload = item.map(|item| &item.payload);
        let shared = (kind == EntryKind::Tool)
            .then(|| Activity::project(row, payload, copy::language().locale()));
        let finished = activity::turn_finished(turn);
        let detail_cached = self.row_details.borrow();
        let details = detail_cached
            .get(&row.id)
            .filter(|(sequence, _)| *sequence == row.last_sequence);
        let details_pending = details.is_none()
            && item.is_some_and(|item| {
                item.payload_depth == vibex_core::TimelinePayloadDepth::Summary
            });
        TimelineEntry {
            id: row.id.clone(),
            render_key: None,
            kind,
            title: shared.as_ref().map_or_else(
                || row.title.clone(),
                |activity| activity.action().to_owned(),
            ),
            body: row.body.clone(),
            meta: row_meta(payload),
            streaming: if shared.is_some() {
                activity::is_running(row, !finished)
            } else {
                row.streaming && !finished
            },
            turn_id: turn.id.clone(),
            expanded,
            expandable: shared.is_some() || kind == EntryKind::Reasoning,
            attachments: row_attachments(row, payload),
            last_sequence: row.last_sequence,
            started_at_ms: turn.started_at_ms,
            ended_at_ms: turn.ended_at_ms.unwrap_or(0),
            complete: finished,
            parent_id: None,
            changed_files: Vec::new(),
            agent: String::new(),
            conclusion: false,
            reaction: (kind == EntryKind::User)
                .then(|| user_message_reaction(&row.item_ids, items))
                .flatten(),
            delivery: delivery_of(payload),
            smart_card: (kind == EntryKind::UiSurface)
                .then(|| {
                    let mut card = smart_card_from_row(row, items)?;
                    if card.is_rich_surface() {
                        let key = format!("{}:{}", card.surface_id, card.revision);
                        card.inline_html = self.ui_surface_html_cache.borrow().get(&key).cloned();
                    }
                    Some(card)
                })
                .flatten(),
            activity: shared.map(|shared| ActivityView {
                glyph: activity_glyph(shared.icon()),
                target: shared.target().to_owned(),
                path: shared.path().map(str::to_owned),
                failed: shared.is_failed(),
                error: shared.error_line().map(str::to_owned),
                duration: activity::row_duration_ms(row, &shared, items)
                    .map(activity::format_duration),
                // An edit's patch is what says how much it touched: the row
                // counts its own `+`/`-` lines from it, as the desktop's does.
                added_lines: patch_line_counts(payload).map(|(added, _)| added),
                removed_lines: patch_line_counts(payload).map(|(_, removed)| removed),
                details_pending,
                details_loading: self
                    .loading_row_details
                    .borrow()
                    .contains(&(row.id.clone(), row.last_sequence)),
                details: details
                    .map(|(_, details)| details.clone())
                    .unwrap_or_else(|| {
                        if expanded {
                            activity_details(row, payload)
                        } else {
                            Vec::new()
                        }
                    }),
            }),
        }
    }

    fn toggle_turn(&self, row_id: &str) {
        let Some(expanded) = self.timeline.with(|entries| {
            entries
                .iter()
                .find(|entry| {
                    entry.id == row_id
                        && entry.expandable
                        && matches!(
                            entry.kind,
                            EntryKind::ProcessHeader | EntryKind::ActivityGroup
                        )
                })
                .map(|entry| entry.expanded)
        }) else {
            return;
        };
        self.turn_disclosures
            .borrow_mut()
            .insert(row_id.to_owned(), !expanded);
        self.publish();
    }

    fn reveal_row(&self, row_id: &str, detail: bool) {
        let Some((parents, open_detail)) = self.timeline.with_untracked(|entries| {
            let entry = entries.iter().find(|entry| entry.id == row_id)?;
            let open_detail =
                (detail && entry.expandable && !entry.expanded).then_some(entry.last_sequence);
            let mut id = entry.parent_id.as_deref();
            let mut parents = Vec::new();
            while let Some(parent) = id.and_then(|id| entries.iter().find(|entry| entry.id == id)) {
                if !parent.expanded {
                    parents.push(parent.id.clone());
                }
                id = parent.parent_id.as_deref();
            }
            Some((parents, open_detail))
        }) else {
            return;
        };
        let open_parents = !parents.is_empty();
        if open_parents {
            self.turn_disclosures
                .borrow_mut()
                .extend(parents.into_iter().map(|id| (id, true)));
        }
        if let Some(sequence) = open_detail {
            self.toggle_row_detail(row_id, sequence);
        } else if open_parents {
            self.publish();
        }
    }

    /// Opens or closes one row's full detail, reading it on first open.
    fn toggle_row_detail(&self, row_id: &str, sequence: i64) {
        let mut expanded = self.expanded_rows.borrow_mut();
        if expanded.remove(row_id) {
            drop(expanded);
            self.publish();
            return;
        }
        expanded.insert(row_id.to_owned());
        drop(expanded);
        let needs_read = self.timeline.with_untracked(|entries| {
            entries.iter().any(|entry| {
                entry.id == row_id
                    && entry
                        .activity
                        .as_ref()
                        .is_some_and(|activity| activity.details_pending)
            })
        });
        if !needs_read || sequence <= 0 {
            self.publish();
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let service = self.clone();
        let backend = self.backend.clone();
        let row_id = row_id.to_owned();
        let generation = self.row_detail_generation.get();
        let request_key = (row_id.clone(), sequence);
        let started = self
            .loading_row_details
            .borrow_mut()
            .insert(request_key.clone());
        self.publish();
        if !started {
            return;
        }
        spawn(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .fetch_timeline_item(FetchTimelineItemRequest {
                            session_id,
                            sequence,
                        })
                        .await
                })
                .await;
            if !service.alive.get() || service.row_detail_generation.get() != generation {
                return;
            }
            service
                .loading_row_details
                .borrow_mut()
                .remove(&request_key);
            if !service.timeline.with_untracked(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.id == row_id && entry.last_sequence == sequence)
            }) {
                return;
            }
            match result {
                Ok(Ok(item)) => {
                    let details = vibex_desktop_model::timeline_rows(std::slice::from_ref(&item))
                        .into_iter()
                        .next()
                        .map(|row| activity_details(&row, Some(&item.payload)))
                        .unwrap_or_default();
                    service
                        .row_details
                        .borrow_mut()
                        .insert(row_id, (sequence, details));
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("reading the activity did not finish: {error}"),
                )),
            }
            service.publish();
        });
    }

    /// Forks the conversation through `through_sequence`, then opens the new
    /// session.
    fn fork_at(&self, through_sequence: i64) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(source_session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let expected = self.model.borrow().authoritative_end_sequence;
        let through_sequence = if through_sequence <= 0 {
            ForkAgentSessionRequest::AT_TIP
        } else {
            through_sequence
        };
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .fork_session(MutationRequest::new(ForkAgentSessionRequest {
                            source_session_id,
                            through_sequence,
                            expected_source_end_sequence: expected,
                        }))
                        .await
                })
                .await;
            match result {
                Ok(Ok(session)) => {
                    service.refresh();
                    service.open(session.id.as_str());
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_fork_task_failed",
                    format!("forking the session did not finish: {error}"),
                )),
            }
        });
    }

    /// Re-reads the pending permission from the projection.
    ///
    /// The newest pending request wins: a runtime blocks on one at a time per
    /// session, and an older one still marked pending cannot be answered.
    ///
    /// The search is scoped to the live turn, exactly as the desktop
    /// projection scopes it. A request an earlier turn left behind is not news
    /// once a later prompt has claimed the session: an interrupt, a failed
    /// turn or a reader who simply typed past the card cancels the native
    /// callback without rewriting the request's own row, so the item stays
    /// `Pending` in the transcript forever. Counting it from the whole
    /// timeline is what made a phone opening a finished conversation draw a
    /// form nothing could answer — and every press toasted
    /// `acp_elicitation_process_missing`.
    fn refresh_pending(&self) {
        let Some(active) = self.active.get_untracked() else {
            self.pending.set(None);
            self.question.set(None);
            self.ui_surface.set(None);
            *self.question_request.borrow_mut() = None;
            return;
        };
        let mut pending = None;
        let mut question = None;
        let mut question_request = None;
        let ui_surface;
        {
            let model = self.model.borrow();
            // A resolution is its own row: answering a request appends one
            // rather than rewriting the request's row, so a card whose answer
            // was sent from another device stays `pending` in the transcript
            // it was projected from. Read the resolutions first, or this phone
            // keeps drawing a form the runtime has already taken.
            let answered = answered_requests(&model.items);
            // The requests the live turn is still waiting on, from the shared
            // projection. Anything older belongs to a turn the session has
            // already moved past.
            let live = vibex_desktop_model::live_turn_pending_permission_ids(&model.items);
            for item in model.items.iter().rev() {
                match &item.payload {
                    TimelinePayload::PermissionRequest(request)
                        if pending.is_none()
                            && request.status == PermissionRequestStatus::Pending
                            && request.session_id.as_str() == active
                            && live.contains(request.id.as_str())
                            && !answered.contains(request.id.as_str()) =>
                    {
                        pending = Some(permission_pending(request));
                    }
                    TimelinePayload::ElicitationRequest(request)
                        if question.is_none()
                            && request.status == ElicitationRequestStatus::Pending
                            && request.session_id.as_str() == active
                            && live.contains(request.id.as_str())
                            && !answered.contains(request.id.as_str()) =>
                    {
                        question = Some(pending_question(request));
                        question_request = Some(request.clone());
                    }
                    _ => {}
                }
                if pending.is_some() && question.is_some() {
                    break;
                }
            }
            ui_surface = if model
                .session_id
                .as_ref()
                .is_some_and(|id| id.as_str() == active)
            {
                vibex_ui::waiting_ui_surfaces(&model.items)
                    .into_iter()
                    .next()
                    .map(|surface| smart_card_from_resolved(&surface))
            } else {
                None
            };
        }
        self.pending.set(pending);
        self.question.set(question);
        self.ui_surface.set(ui_surface);
        *self.question_request.borrow_mut() = question_request;
    }

    /// Prefetches sandboxed HTML for an inline timeline card and republishes once ready.
    fn prefetch_inline_ui_surface_html(&self, session_id: &str, surface_id: String, revision: u32) {
        let cache_key = format!("{surface_id}:{revision}");
        if self.ui_surface_html_cache.borrow().contains_key(&cache_key)
            || !self
                .ui_surface_html_loading
                .borrow_mut()
                .insert(cache_key.clone())
        {
            return;
        }
        let Ok(parsed_session) = VibexSessionId::parse(session_id.to_owned()) else {
            self.ui_surface_html_loading.borrow_mut().remove(&cache_key);
            return;
        };
        let Ok(parsed_surface) = vibex_core::UiSurfaceId::parse(surface_id) else {
            self.ui_surface_html_loading.borrow_mut().remove(&cache_key);
            return;
        };
        let session_id = session_id.to_owned();
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let outcome = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .read_ui_surface_html(vibex_core::ReadUiSurfaceHtmlRequest {
                            session_id: parsed_session,
                            surface_id: parsed_surface,
                            revision: Some(revision),
                            dark_mode: None,
                        })
                        .await
                })
                .await;
            service
                .ui_surface_html_loading
                .borrow_mut()
                .remove(&cache_key);
            if let Ok(Ok(response)) = outcome {
                service
                    .ui_surface_html_cache
                    .borrow_mut()
                    .insert(cache_key, response.html);
                if service.active.get_untracked().as_deref() == Some(session_id.as_str()) {
                    service.publish();
                }
            }
        });
    }

    /// Submits, dismisses, pins, quotes, or opens a UI surface and refreshes the transcript.
    fn handle_ui_surface_action(
        &self,
        event: vibex_mobile_ui::ui::smart_card::SmartCardActionEvent,
    ) {
        if let vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::HtmlBridgeMessage {
            surface_id,
            revision,
            payload,
        } = event
        {
            self.handle_html_sheet_mcp_request(crate::host::HtmlSheetAction {
                surface_id,
                revision,
                action_id: crate::host::HTML_SHEET_MCP_REQUEST_ACTION.to_owned(),
                values_json: payload,
            });
            return;
        }
        if let vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::Quote {
            surface_id,
            revision,
            title,
            origin_label,
            summary,
            selected_values,
        } = event
        {
            if let Ok(parsed_id) = vibex_core::UiSurfaceId::parse(surface_id.clone()) {
                let reference = vibex_core::UiSurfaceQuoteReference {
                    surface_id: parsed_id,
                    revision,
                    title,
                    origin_label,
                    selected_summary: summary,
                    selected_values,
                };
                let attachment = vibex_core::format_ui_surface_quote_attachment(&reference);
                let item = AttachmentItem {
                    id: format!("ui-surface-quote:{surface_id}:{revision}"),
                    label: attachment.label,
                    mime_type: attachment
                        .mime_type
                        .unwrap_or_else(|| vibex_core::UI_SURFACE_QUOTE_MIME_TYPE.to_owned()),
                    uri: attachment.uri.unwrap_or_default(),
                };
                self.attachments.update(|items| {
                    items.retain(|existing| existing.id != item.id);
                    items.push(item);
                });
                self.stash_draft();
                self.persist_drafts();
                crate::settings::haptic(nsh_core::Haptic::Selection);
            }
            return;
        }
        if self.resolving.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let is_open_html = matches!(
            event,
            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::OpenHtml { .. }
        );
        self.resolving.set(true);
        self.error.set(None);
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let request_session = session_id.clone();
            let result: Result<Result<(), vibex_backend::BackendError>, tokio::task::JoinError> =
                crate::runtime::handle()
                    .spawn(async move {
                        match event {
                            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::Submit {
                                surface_id,
                                revision,
                                action_id,
                                label,
                                values,
                            } => {
                                let surface_id = vibex_core::UiSurfaceId::parse(surface_id)
                                    .map_err(|err| {
                                        BackendError::failed("invalid_surface_id", err.to_string())
                                    })?;
                                backend
                                    .submit_ui_surface(MutationRequest::new(
                                        vibex_core::SubmitUiSurfaceRequest {
                                            session_id: request_session,
                                            surface_id,
                                            revision,
                                            action_id,
                                            label,
                                            values,
                                            actor_device_id: None,
                                        },
                                    ))
                                    .await
                                    .map(|_| ())
                            }
                            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::Dismiss {
                                surface_id,
                                revision,
                            } => {
                                let surface_id = vibex_core::UiSurfaceId::parse(surface_id)
                                    .map_err(|err| {
                                        BackendError::failed("invalid_surface_id", err.to_string())
                                    })?;
                                backend
                                    .dismiss_ui_surface(MutationRequest::new(
                                        vibex_core::DismissUiSurfaceRequest {
                                            session_id: request_session,
                                            surface_id,
                                            revision,
                                            reason: Some("dismissed from mobile".to_string()),
                                            actor_device_id: None,
                                        },
                                    ))
                                    .await
                                    .map(|_| ())
                            }
                            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::OpenHtml {
                                surface_id,
                                revision,
                                title,
                                origin_label,
                            } => {
                                let parsed_id = vibex_core::UiSurfaceId::parse(surface_id.clone())
                                    .map_err(|err| {
                                        BackendError::failed("invalid_surface_id", err.to_string())
                                    })?;
                                let response = backend
                                    .read_ui_surface_html(vibex_core::ReadUiSurfaceHtmlRequest {
                                        session_id: request_session,
                                        surface_id: parsed_id,
                                        revision: Some(revision),
                                        dark_mode: None,
                                    })
                                    .await?;
                                crate::host::request_html_sheet(crate::host::HtmlSheetRequest {
                                    surface_id,
                                    revision: response.revision,
                                    title: if response.title.is_empty() {
                                        title
                                    } else {
                                        response.title
                                    },
                                    origin_label,
                                    html: response.html,
                                });
                                Ok(())
                            }
                            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::TogglePin {
                                surface_id,
                                pinned,
                            } => {
                                let surface_id = vibex_core::UiSurfaceId::parse(surface_id)
                                    .map_err(|err| {
                                        BackendError::failed("invalid_surface_id", err.to_string())
                                    })?;
                                backend
                                    .set_ui_surface_pinned(MutationRequest::new(
                                        vibex_core::SetUiSurfacePinnedRequest {
                                            session_id: request_session,
                                            surface_id,
                                            pinned,
                                            actor_device_id: None,
                                        },
                                    ))
                                    .await
                                    .map(|_| ())
                            }
                            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::Quote {
                                ..
                            }
                            | vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::HtmlBridgeMessage {
                                ..
                            } => Ok(()),
                        }
                    })
                    .await;
            let is_active = service.active.get_untracked().as_deref() == Some(session_id.as_str());
            if is_active {
                service.resolving.set(false);
            }
            match result {
                Ok(Ok(())) => {
                    if !is_open_html {
                        if is_active {
                            service.ui_surface.set(None);
                        }
                        service.reload(&session_id);
                    }
                    crate::settings::haptic(nsh_core::Haptic::Selection);
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("resolving the UI surface did not finish: {error}"),
                )),
            }
        });
    }

    /// Forwards an interactive `window.vibex.sendAction` or `window.vibex.mcp.request` payload from the native HTML sheet.
    pub fn handle_html_sheet_action(&self, action: crate::host::HtmlSheetAction) {
        if action.action_id == crate::host::HTML_SHEET_MCP_REQUEST_ACTION {
            self.handle_html_sheet_mcp_request(action);
            return;
        }
        let values = serde_json::from_str::<std::collections::BTreeMap<String, serde_json::Value>>(
            &action.values_json,
        )
        .unwrap_or_default();
        self.handle_ui_surface_action(
            vibex_mobile_ui::ui::smart_card::SmartCardActionEvent::Submit {
                surface_id: action.surface_id,
                revision: action.revision,
                action_id: (!action.action_id.trim().is_empty()).then_some(action.action_id),
                label: None,
                values,
            },
        );
    }

    fn handle_html_sheet_mcp_request(&self, action: crate::host::HtmlSheetAction) {
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(&action.values_json) else {
            return;
        };
        let request_id = payload
            .get("requestId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if request_id.is_empty() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let Ok(surface_id) = vibex_core::UiSurfaceId::parse(action.surface_id.clone()) else {
            return;
        };
        let method_str = payload
            .get("method")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = payload
            .get("params")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let user_gesture = payload
            .get("userGesture")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let Some(method) = vibex_core::McpAppBridgeMethod::parse(&method_str) else {
            let response = vibex_core::McpAppBridgeResponse::err(
                "mcp_app_unsupported_method",
                format!("unsupported MCP App bridge method `{method_str}`"),
                false,
                None,
            );
            crate::host::push_html_sheet_bridge_reply(crate::host::HtmlSheetBridgeReply {
                surface_id: action.surface_id,
                request_id,
                response_json: serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_owned()),
                open_url: None,
            });
            return;
        };
        let backend = self.backend.clone();
        let surface_id_str = action.surface_id;
        let revision = action.revision;
        crate::runtime::handle().spawn(async move {
            let response = match backend
                .proxy_mcp_app_bridge(vibex_core::McpAppBridgeRequest {
                    session_id,
                    surface_id,
                    revision,
                    method,
                    params,
                    user_gesture,
                    actor_device_id: None,
                })
                .await
            {
                Ok(resp) => resp,
                Err(err) => {
                    vibex_core::McpAppBridgeResponse::err(err.code, err.message, false, None)
                }
            };
            let open_url = if method == vibex_core::McpAppBridgeMethod::UiOpenLink && response.ok {
                response
                    .result
                    .as_ref()
                    .and_then(|res| res.get("url"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            };
            crate::host::push_html_sheet_bridge_reply(crate::host::HtmlSheetBridgeReply {
                surface_id: surface_id_str,
                request_id,
                response_json: serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_owned()),
                open_url,
            });
        });
    }

    /// Answers a permission card and re-reads the transcript.
    fn resolve_permission(&self, request_id: &str, choice: PermissionChoice) {
        if self.resolving.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let Ok(request_id) = RequestId::parse(request_id) else {
            return;
        };
        let response = match choice {
            PermissionChoice::Allow => PermissionResponseKind::Approve,
            PermissionChoice::AlwaysAllow => PermissionResponseKind::AlwaysAllowForSession,
            PermissionChoice::Deny => PermissionResponseKind::Deny,
        };
        self.resolving.set(true);
        self.error.set(None);
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let request_session = session_id.clone();
            let request_request = request_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .resolve_permission(MutationRequest::new(ResolvePermissionRequest {
                            session_id: request_session.clone(),
                            request_id: request_request.clone(),
                            resolution: PermissionResolution {
                                request_id: request_request,
                                session_id: request_session,
                                response,
                                responder_device_id: None,
                                provider_resolution_id: None,
                                note: None,
                                resolved_at_ms: unix_timestamp_ms(),
                                responder: Some(ApprovalResponder::Human),
                            },
                        }))
                        .await
                })
                .await;
            let is_active = service.active.get_untracked().as_deref() == Some(session_id.as_str());
            if is_active {
                service.resolving.set(false);
            }
            match result {
                Ok(Ok(_)) => {
                    if is_active {
                        service.pending.set(None);
                    }
                    service.reload(&session_id);
                    crate::settings::haptic(nsh_core::Haptic::Selection);
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("resolving the permission did not finish: {error}"),
                )),
            }
        });
    }

    /// Answers a question card and re-reads the transcript.
    fn resolve_question(&self, request_id: &str, response: QuestionResponse) {
        if self.resolving.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        let Ok(request_id) = RequestId::parse(request_id) else {
            return;
        };
        let Some(request) = self.question_request.borrow().clone() else {
            return;
        };
        let (action, answers) = match response {
            QuestionResponse::Decline => (ElicitationResolutionAction::Decline, BTreeMap::new()),
            QuestionResponse::Submit(answers) => match answers_for(&request, &answers) {
                Ok(answers) => (ElicitationResolutionAction::Accept, answers),
                Err(message) => {
                    self.fail_text(&message);
                    return;
                }
            },
        };
        self.resolving.set(true);
        self.error.set(None);
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            let request_session = session_id.clone();
            let request_request = request_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .resolve_elicitation(MutationRequest::new(ResolveElicitationRequest {
                            session_id: request_session.clone(),
                            request_id: request_request.clone(),
                            resolution: ElicitationResolution {
                                request_id: request_request,
                                session_id: request_session,
                                action,
                                answers,
                                responder_device_id: None,
                                resolved_at_ms: unix_timestamp_ms(),
                            },
                        }))
                        .await
                })
                .await;
            let is_active = service.active.get_untracked().as_deref() == Some(session_id.as_str());
            if is_active {
                service.resolving.set(false);
            }
            match result {
                Ok(Ok(_)) => {
                    if is_active {
                        service.question.set(None);
                        *service.question_request.borrow_mut() = None;
                    }
                    service.reload(&session_id);
                    crate::settings::haptic(nsh_core::Haptic::Selection);
                }
                Ok(Err(error)) => {
                    // A card the runtime no longer holds can never be
                    // answered: the request was settled elsewhere (another
                    // device, an interrupt, the expiry sweep) or its provider
                    // process is gone. Retrying it just repeats the same
                    // failure under the reader's finger, so the card is
                    // retired here and the transcript is re-read for the
                    // authoritative state.
                    if card_is_gone(&error) {
                        if is_active {
                            service.question.set(None);
                            *service.question_request.borrow_mut() = None;
                        }
                        service.error.set(None);
                        service.reload(&session_id);
                    } else {
                        service.fail(&error);
                    }
                }
                Err(error) => service.fail(&BackendError::failed(
                    "session_task_failed",
                    format!("resolving the question did not finish: {error}"),
                )),
            }
        });
    }

    /// Keeps the raw entries behind the palettes so a picked row can arm its
    /// command or reference.
    fn remember_entries(&self, discovery: &vibex_core::AgentCommandDiscovery) {
        let mut catalog = self.entry_catalog.borrow_mut();
        for entry in discovery
            .response
            .entries
            .iter()
            .chain(discovery.quick_phrases.iter())
            .chain(discovery.delegation_entries.iter())
            .chain(discovery.session_entries.iter())
        {
            catalog.insert(entry.id.clone(), entry.clone());
        }
    }

    fn clear_visible_palettes(&self) {
        self.commands.set(Vec::new());
        self.commands_status.set(PaletteStatus::Idle);
        *self.commands_in_flight.borrow_mut() = None;
        self.commands_generation
            .set(self.commands_generation.get().wrapping_add(1));
        self.mentions.set(Vec::new());
        self.mentions_status.set(PaletteStatus::Idle);
        *self.mentions_in_flight.borrow_mut() = None;
        self.mentions_generation
            .set(self.mentions_generation.get().wrapping_add(1));
        self.skills.set(Vec::new());
        self.skills_status.set(PaletteStatus::Idle);
        *self.skills_in_flight.borrow_mut() = None;
        self.skills_generation
            .set(self.skills_generation.get().wrapping_add(1));
    }

    fn reset_palettes(&self) {
        self.clear_visible_palettes();
        *self.commands_scope.borrow_mut() = None;
        self.commands_catalog.borrow_mut().clear();
        *self.mentions_scope.borrow_mut() = None;
        self.mentions_catalog.borrow_mut().clear();
        *self.skills_scope.borrow_mut() = None;
        self.skills_catalog.borrow_mut().clear();
    }

    fn active_palette_text(&self) -> String {
        if self.new_session_open.get_untracked() {
            self.new_prompt.get_untracked()
        } else {
            self.draft.get_untracked()
        }
    }

    fn palette_scope_pending(&self) -> bool {
        if self.new_session_open.get_untracked() {
            self.new_choices_busy.get()
        } else {
            self.active.get_untracked().is_none()
                && self.conversation.get_untracked() == ConversationState::Loading
        }
    }

    fn active_palette_scope(&self, trigger: AgentCommandTrigger) -> Option<PaletteScope> {
        if self.new_session_open.get_untracked() {
            let selection = self.new_runtime_selection.borrow().clone();
            let agent_id = selection
                .as_ref()
                .map(|selection| selection.agent_id.clone());
            let provider_profile_id = selection
                .as_ref()
                .and_then(|selection| selection.provider_profile_id().cloned());
            let workspace_id = self
                .new_workspace
                .get_untracked()
                .and_then(|id| WorkspaceId::parse(id).ok());
            // While initial new-session workspaces and runtime options are
            // still loading, wait for them to arrive (showing a loading state
            // in the palette) rather than firing a half-scoped discovery.
            if self.new_choices_busy.get()
                && (workspace_id.is_none()
                    || (trigger != AgentCommandTrigger::Mention && agent_id.is_none()))
            {
                return None;
            }
            if trigger == AgentCommandTrigger::Mention {
                // `@` discovery resolves workspace files and collaborator/session
                // references without requiring an Agent selection first.
                if workspace_id.is_none() && agent_id.is_none() {
                    return None;
                }
            } else {
                // Without an open session, the authority requires an Agent id to
                // route command and skill discovery.
                agent_id.as_ref()?;
            }
            return Some(PaletteScope {
                new_session: true,
                session_id: None,
                workspace_id,
                agent_id,
                provider_profile_id,
            });
        }
        let active = self.active.get_untracked()?;
        let session_id = VibexSessionId::parse(active.as_str()).ok()?;
        let (workspace_id, session_agent_id) = self.session_records.with(|sessions| {
            sessions
                .iter()
                .find(|session| session.id.as_str() == active)
                .map(|session| {
                    (
                        Some(session.workspace_id.clone()),
                        Some(session.agent_id.clone()),
                    )
                })
                .unwrap_or((None, None))
        });
        let (runtime_agent_id, provider_profile_id) = self
            .runtime_state
            .borrow()
            .as_ref()
            .map(|state| {
                (
                    Some(state.desired.agent_id.clone()),
                    state.desired.provider_profile_id().cloned(),
                )
            })
            .unwrap_or((None, None));
        Some(PaletteScope {
            new_session: false,
            session_id: Some(session_id),
            workspace_id,
            agent_id: runtime_agent_id.or(session_agent_id),
            provider_profile_id,
        })
    }

    /// Re-runs palette discovery for any active `/`, `@`, or `$` trigger in the
    /// currently visible composer after workspace, session, or runtime scope
    /// finishes loading or changes.
    fn refresh_active_palettes(&self) {
        let text = self.active_palette_text();
        if let Some(query) = slash_query(&text) {
            self.query_commands(query);
        }
        if let Some(query) = mention_query(&text) {
            self.query_mentions(&query);
        }
        if let Some(query) = skill_query(&text) {
            self.query_skills(&query);
        }
    }

    fn arm_entry(&self, id: &str) {
        let Some(entry) = self.entry_catalog.borrow().get(id).cloned() else {
            return;
        };
        let for_new_session = self.new_session_open.get_untracked();
        match entry.trigger {
            AgentCommandTrigger::Slash
                if matches!(
                    entry.source_kind,
                    AgentCommandSourceKind::Provider | AgentCommandSourceKind::Prompt
                ) && entry.execution_behavior != AgentCommandExecutionBehavior::None =>
            {
                if for_new_session {
                    *self.new_armed_command.borrow_mut() = Some(entry);
                } else {
                    *self.armed_command.borrow_mut() = Some(entry);
                }
            }
            AgentCommandTrigger::Mention => {
                let Some(mention) = mention_for_entry(&entry) else {
                    return;
                };
                let target = if for_new_session {
                    &self.new_armed_mentions
                } else {
                    &self.armed_mentions
                };
                let mut mentions = target.borrow_mut();
                mentions.retain(|(_, existing)| {
                    existing.reference != mention.reference
                        || existing.kind != mention.kind
                        || existing.agent_id != mention.agent_id
                });
                mentions.push((entry.insertion_text.clone(), mention));
            }
            _ => {}
        }
    }

    /// Loads the `/` commands offered for the active session or new-session draft.
    ///
    /// One read per `(session, workspace, agent, profile)` scope: the palette
    /// filters locally as the reader keeps typing, and re-fetches automatically
    /// if the workspace or runtime changes.
    fn query_commands(&self, _query: &str) {
        let Some(scope) = self.active_palette_scope(AgentCommandTrigger::Slash) else {
            self.commands.set(Vec::new());
            self.commands_status.set(if self.palette_scope_pending() {
                PaletteStatus::Loading
            } else {
                PaletteStatus::Idle
            });
            return;
        };
        if self.commands_scope.borrow().as_ref() == Some(&scope) {
            let catalog = self.commands_catalog.borrow();
            let current_status = self.commands_status.get_untracked();
            // Trust a cached empty catalog only while the reader is continuing
            // the same active query; a fresh `/` from Idle re-checks so a
            // transient empty response never permanently hides commands.
            if !catalog.is_empty() || current_status == PaletteStatus::Ready {
                let refill = refill_palette(&catalog, &self.commands.get_untracked());
                drop(catalog);
                if let Some(entries) = refill {
                    self.commands.set(entries);
                }
                self.commands_status.set(PaletteStatus::Ready);
                return;
            }
        } else {
            self.commands.set(Vec::new());
        }
        if self.commands_in_flight.borrow().as_ref() == Some(&scope) {
            self.commands_status.set(PaletteStatus::Loading);
            return;
        }
        *self.commands_in_flight.borrow_mut() = Some(scope.clone());
        let generation = self.commands_generation.get().wrapping_add(1);
        self.commands_generation.set(generation);
        self.commands_status.set(PaletteStatus::Loading);
        let request = scope.discover_request(AgentCommandTrigger::Slash, None, 50);
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.discover_agent_commands(request).await })
                .await;
            if !service.alive.get() {
                return;
            }
            if service.commands_generation.get() == generation {
                *service.commands_in_flight.borrow_mut() = None;
            } else {
                return;
            }
            if service.new_session_open.get_untracked() != scope.new_session {
                return;
            }
            let still_active = slash_query(&service.active_palette_text()).is_some();
            match result {
                Ok(Ok(discovery)) => {
                    service.remember_entries(&discovery);
                    let entries = command_entries(discovery);
                    *service.commands_scope.borrow_mut() = Some(scope);
                    *service.commands_catalog.borrow_mut() = entries.clone();
                    if still_active {
                        service.commands.set(entries);
                        service.commands_status.set(PaletteStatus::Ready);
                    } else {
                        service.commands.set(Vec::new());
                        service.commands_status.set(PaletteStatus::Idle);
                    }
                }
                Ok(Err(error)) => {
                    *service.commands_scope.borrow_mut() = None;
                    if still_active {
                        service
                            .commands_status
                            .set(PaletteStatus::Error(error_text(&error)));
                    } else {
                        service.commands_status.set(PaletteStatus::Idle);
                    }
                }
                Err(error) => {
                    *service.commands_scope.borrow_mut() = None;
                    if still_active {
                        service
                            .commands_status
                            .set(PaletteStatus::Error(format!("{error}").into()));
                    } else {
                        service.commands_status.set(PaletteStatus::Idle);
                    }
                }
            }
        });
    }

    /// Picks photos and keeps them as attachments for the next message.
    fn attach_camera(&self) {
        self.error.set(None);
        if !crate::host::request_camera() {
            self.fail_text(copy::text(
                "The camera is unavailable on this host.",
                "当前宿主无法使用相机。",
                "目前宿主無法使用相機。",
            ));
        }
    }

    /// Says why the host could not take a photo.
    ///
    /// The camera opens in another app, so a refusal there has no other way
    /// back: without this the button looked broken rather than declined.
    pub fn camera_failed(&self, reason: String) {
        self.fail_text(&format!(
            "{}: {reason}",
            copy::text("taking a photo failed", "拍照失败", "拍照失敗")
        ));
    }

    /// Reads the photo the host wrote and turns it into an attachment.
    pub fn attach_camera_photo(&self, path: String) {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.fail_text(&format!(
                    "{}: {error}",
                    copy::text("reading the photo failed", "读取照片失败", "讀取照片失敗")
                ));
                return;
            }
        };
        let seq = self.attachment_seq.get().wrapping_add(1);
        self.attachment_seq.set(seq);
        let label = path.rsplit('/').next().unwrap_or("photo.jpg").to_owned();
        let mime_type = "image/jpeg".to_owned();
        let uri = format!(
            "data:{mime_type};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        self.attachments.update(|items| {
            items.push(AttachmentItem {
                id: format!("attachment-{seq}"),
                label,
                mime_type,
                uri,
            });
        });
    }

    fn attach_images(&self) {
        self.error.set(None);
        let active = self.active.get_untracked();
        let service = self.clone();
        spawn(async move {
            let mut request = PickRequest::new(true, 4);
            request.max_dimension = Some(nsh_core::geometry::DevicePixels(1600));
            let files = pick_images(request).await;
            if service.alive.get() && service.active.get_untracked() == active {
                service.accept_attachments(files);
            }
        });
    }

    fn attach_new_images(&self) {
        self.new_error.set(None);
        let service = self.clone();
        spawn(async move {
            let mut request = PickRequest::new(true, 4);
            request.max_dimension = Some(nsh_core::geometry::DevicePixels(1600));
            let files = pick_images(request).await;
            service.accept_new_attachments(files);
        });
    }

    fn attach_new_files(&self) {
        self.new_error.set(None);
        let service = self.clone();
        spawn(async move {
            let mut request = FilePickRequest::new(true, 4);
            request.max_size = Some(8 * 1024 * 1024);
            let files = pick_files(request).await;
            service.accept_new_attachments(files);
        });
    }

    fn accept_new_attachments(&self, files: Vec<nsh_core::picker::PickedFile>) {
        let mut too_large = None;
        for file in files {
            if file.status == PickedStatus::TooLarge {
                too_large = Some(file.name);
                continue;
            }
            let seq = self.attachment_seq.get().wrapping_add(1);
            self.attachment_seq.set(seq);
            let mime_type = file.mime.clone();
            let uri = format!(
                "data:{};base64,{}",
                mime_type,
                base64::engine::general_purpose::STANDARD.encode(file.data.bytes())
            );
            self.new_attachments.update(|items| {
                items.push(AttachmentItem {
                    id: format!("new-attachment-{seq}"),
                    label: file.name,
                    mime_type,
                    uri,
                });
            });
        }
        if let Some(name) = too_large {
            self.new_error.set(Some(
                format!(
                    "{name}: {}",
                    copy::text(
                        "too large to attach",
                        "文件太大，无法附加",
                        "檔案太大，無法附加",
                    )
                )
                .into(),
            ));
        }
    }

    /// Picks documents and keeps them as attachments for the next message.
    fn attach_files(&self) {
        self.error.set(None);
        let active = self.active.get_untracked();
        let service = self.clone();
        spawn(async move {
            let mut request = FilePickRequest::new(true, 4);
            request.max_size = Some(8 * 1024 * 1024);
            let files = pick_files(request).await;
            if service.alive.get() && service.active.get_untracked() == active {
                service.accept_attachments(files);
            }
        });
    }

    /// Encodes what the picker returned as the `data:` URLs the runtime
    /// materializes.
    fn accept_attachments(&self, files: Vec<nsh_core::picker::PickedFile>) {
        let mut too_large = None;
        for file in files {
            if file.status == PickedStatus::TooLarge {
                too_large = Some(file.name);
                continue;
            }
            let seq = self.attachment_seq.get().wrapping_add(1);
            self.attachment_seq.set(seq);
            let mime_type = file.mime.clone();
            let uri = format!(
                "data:{};base64,{}",
                mime_type,
                base64::engine::general_purpose::STANDARD.encode(file.data.bytes())
            );
            self.attachments.update(|items| {
                items.push(AttachmentItem {
                    id: format!("attachment-{seq}"),
                    label: file.name,
                    mime_type,
                    uri,
                });
            });
        }
        if let Some(name) = too_large {
            self.error.set(Some(
                format!(
                    "{name}: {}",
                    copy::text(
                        "too large to attach",
                        "文件太大，无法附加",
                        "檔案太大，無法附加",
                    )
                )
                .into(),
            ));
        }
    }

    /// Loads the `@` file, Agent, and session references for the active
    /// composer, forwarding the workspace and typed fragment so the authority
    /// searches the workspace tree and descends into subdirectories.
    fn query_mentions(&self, query: &str) {
        let Some(scope) = self.active_palette_scope(AgentCommandTrigger::Mention) else {
            self.mentions.set(Vec::new());
            self.mentions_status.set(if self.palette_scope_pending() {
                PaletteStatus::Loading
            } else {
                PaletteStatus::Idle
            });
            return;
        };
        let trimmed = query.trim().to_owned();
        let key = (scope.clone(), trimmed.clone());
        let same_scope = self
            .mentions_scope
            .borrow()
            .as_ref()
            .is_some_and(|(cached_scope, _)| cached_scope == &scope);
        if same_scope {
            let catalog = self.mentions_catalog.borrow();
            let current_status = self.mentions_status.get_untracked();
            let refill = refill_palette(&catalog, &self.mentions.get_untracked());
            let exact_match = self.mentions_scope.borrow().as_ref() == Some(&key);
            let can_reuse =
                exact_match && (!catalog.is_empty() || current_status == PaletteStatus::Ready);
            drop(catalog);
            if let Some(entries) = refill {
                self.mentions.set(entries);
            }
            if can_reuse {
                self.mentions_status.set(PaletteStatus::Ready);
                return;
            }
        } else {
            self.mentions.set(Vec::new());
        }
        if self.mentions_in_flight.borrow().as_ref() == Some(&key) {
            self.mentions_status.set(PaletteStatus::Loading);
            return;
        }
        *self.mentions_in_flight.borrow_mut() = Some(key);
        let generation = self.mentions_generation.get().wrapping_add(1);
        self.mentions_generation.set(generation);
        self.mentions_status.set(PaletteStatus::Loading);
        let limit = if trimmed.is_empty() { 30 } else { 50 };
        let request = scope.discover_request(
            AgentCommandTrigger::Mention,
            (!trimmed.is_empty()).then_some(trimmed.clone()),
            limit,
        );
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.discover_agent_commands(request).await })
                .await;
            if !service.alive.get() {
                return;
            }
            if service.mentions_generation.get() == generation {
                *service.mentions_in_flight.borrow_mut() = None;
            } else {
                return;
            }
            if service.new_session_open.get_untracked() != scope.new_session {
                return;
            }
            let still_active = mention_query(&service.active_palette_text()).is_some();
            match result {
                Ok(Ok(discovery)) => {
                    service.remember_entries(&discovery);
                    let entries = command_entries(discovery);
                    *service.mentions_scope.borrow_mut() = Some((scope, trimmed));
                    *service.mentions_catalog.borrow_mut() = entries.clone();
                    if still_active {
                        service.mentions.set(entries);
                        service.mentions_status.set(PaletteStatus::Ready);
                    } else {
                        service.mentions.set(Vec::new());
                        service.mentions_status.set(PaletteStatus::Idle);
                    }
                }
                Ok(Err(error)) => {
                    *service.mentions_scope.borrow_mut() = None;
                    if still_active {
                        service
                            .mentions_status
                            .set(PaletteStatus::Error(error_text(&error)));
                    } else {
                        service.mentions_status.set(PaletteStatus::Idle);
                    }
                }
                Err(error) => {
                    *service.mentions_scope.borrow_mut() = None;
                    if still_active {
                        service
                            .mentions_status
                            .set(PaletteStatus::Error(format!("{error}").into()));
                    } else {
                        service.mentions_status.set(PaletteStatus::Idle);
                    }
                }
            }
        });
    }

    /// Loads the `$` skills offered for the active session or new-session draft.
    fn query_skills(&self, _query: &str) {
        let Some(scope) = self.active_palette_scope(AgentCommandTrigger::Dollar) else {
            self.skills.set(Vec::new());
            self.skills_status.set(if self.palette_scope_pending() {
                PaletteStatus::Loading
            } else {
                PaletteStatus::Idle
            });
            return;
        };
        if self.skills_scope.borrow().as_ref() == Some(&scope) {
            let catalog = self.skills_catalog.borrow();
            let current_status = self.skills_status.get_untracked();
            if !catalog.is_empty() || current_status == PaletteStatus::Ready {
                let refill = refill_palette(&catalog, &self.skills.get_untracked());
                drop(catalog);
                if let Some(entries) = refill {
                    self.skills.set(entries);
                }
                self.skills_status.set(PaletteStatus::Ready);
                return;
            }
        } else {
            self.skills.set(Vec::new());
        }
        if self.skills_in_flight.borrow().as_ref() == Some(&scope) {
            self.skills_status.set(PaletteStatus::Loading);
            return;
        }
        *self.skills_in_flight.borrow_mut() = Some(scope.clone());
        let generation = self.skills_generation.get().wrapping_add(1);
        self.skills_generation.set(generation);
        self.skills_status.set(PaletteStatus::Loading);
        let request = scope.discover_request(AgentCommandTrigger::Dollar, None, 50);
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.discover_agent_commands(request).await })
                .await;
            if !service.alive.get() {
                return;
            }
            if service.skills_generation.get() == generation {
                *service.skills_in_flight.borrow_mut() = None;
            } else {
                return;
            }
            if service.new_session_open.get_untracked() != scope.new_session {
                return;
            }
            let still_active = skill_query(&service.active_palette_text()).is_some();
            match result {
                Ok(Ok(discovery)) => {
                    service.remember_entries(&discovery);
                    let entries = command_entries(discovery);
                    *service.skills_scope.borrow_mut() = Some(scope);
                    *service.skills_catalog.borrow_mut() = entries.clone();
                    if still_active {
                        service.skills.set(entries);
                        service.skills_status.set(PaletteStatus::Ready);
                    } else {
                        service.skills.set(Vec::new());
                        service.skills_status.set(PaletteStatus::Idle);
                    }
                }
                Ok(Err(error)) => {
                    *service.skills_scope.borrow_mut() = None;
                    if still_active {
                        service
                            .skills_status
                            .set(PaletteStatus::Error(error_text(&error)));
                    } else {
                        service.skills_status.set(PaletteStatus::Idle);
                    }
                }
                Err(error) => {
                    *service.skills_scope.borrow_mut() = None;
                    if still_active {
                        service
                            .skills_status
                            .set(PaletteStatus::Error(format!("{error}").into()));
                    } else {
                        service.skills_status.set(PaletteStatus::Idle);
                    }
                }
            }
        });
    }

    /// Stops the active session's turn.
    fn interrupt_active(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active) else {
            return;
        };
        // Match desktop's Stop semantics: hold back auto-continue for the turn
        // the user explicitly stopped without disabling the setting itself.
        self.pause_next_auto_continue(session_id.as_str());
        let service = self.clone();
        let backend = self.backend.clone();
        // Detach from the Stop button's `dynamic` branch owner so typing a
        // draft or receiving a state flip while the stop RPC is in flight
        // cannot cancel it.
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .interrupt(MutationRequest::new(session_id.clone()))
                        .await
                })
                .await;
            match result {
                Ok(Ok(true)) => {
                    crate::settings::haptic(nsh_core::Haptic::Selection);
                    service.refresh();
                }
                Ok(Ok(false)) => {}
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_interrupt_task_failed",
                    format!("stopping the turn did not finish: {error}"),
                )),
            }
        });
    }

    /// Creates a worktree from the chosen workspace and opens a session in it.
    fn create_worktree_session(&self) {
        if self.new_creating.get() {
            return;
        }
        let Some(workspace_id) = self.new_workspace.get_untracked() else {
            return;
        };
        let branch = self.new_worktree_branch.get_untracked().trim().to_owned();
        if branch.is_empty() {
            self.new_error.set(Some(
                copy::text(
                    "Type a branch name for the new worktree.",
                    "请为新 Worktree 输入分支名。",
                    "請為新 Worktree 輸入分支名稱。",
                )
                .into(),
            ));
            return;
        }
        let Some(base) = self.workspace_records.with(|workspaces| {
            workspaces
                .iter()
                .find(|space| space.workspace.id.as_str() == workspace_id)
                .map(|space| space.workspace.id.clone())
        }) else {
            return;
        };
        let Some(selection) = self.new_runtime_selection.borrow().clone() else {
            return;
        };
        let options = self.new_runtime_options.borrow().clone();
        self.remember_runtime_selection(&selection, &options);
        let draft = self.new_session_draft();
        let raw_new_prompt = self.new_prompt.get_untracked();
        let raw_new_attachments = self.new_attachments.get_untracked();
        let base_ref = self.new_base_ref.get_untracked().trim().to_owned();
        self.new_creating.set(true);
        self.refresh_new_busy();
        self.new_error.set(None);
        let service = self.clone();
        let web = self.web.clone();
        let git = self.git_backend.clone();
        let backend = self.backend.clone();
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let created = crate::runtime::handle()
                .spawn(async move {
                    git.git_worktree_create(MutationRequest::new(GitWorktreeCreateRequest {
                        workspace_id: base,
                        branch_name: branch,
                        base_ref: (!base_ref.is_empty()).then_some(base_ref),
                        name: None,
                        worktree_path: None,
                        target_workspace_id: None,
                        target_branch: None,
                    }))
                    .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            let worktree = match created {
                Ok(Ok(created)) => created,
                Ok(Err(error)) => {
                    service.new_creating.set(false);
                    service.refresh_new_busy();
                    service.new_error.set(Some(error_text(&error)));
                    return;
                }
                Err(error) => {
                    service.new_creating.set(false);
                    service.refresh_new_busy();
                    service.new_error.set(Some(
                        format!("creating the worktree did not finish: {error}").into(),
                    ));
                    return;
                }
            };
            let session_id = VibexSessionId::new();
            let idempotency_key = vibex_core::RequestId::new().into_string();
            let request = CreateAgentSessionRequest {
                runtime: selection.clone(),
                workspace_root: worktree.workspace.root_path,
                workspace_mode: worktree.workspace.mode,
                title: draft.title.clone(),
                safety: None,
                session_id: Some(session_id.clone()),
                defer_runtime_materialization: draft.command.is_none(),
                tools: Default::default(),
            };
            let request_for_rpc = request.clone();
            let key_for_rpc = idempotency_key.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .create_session(
                            MutationRequest::new(request_for_rpc).with_idempotency_key(key_for_rpc),
                        )
                        .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            service.new_creating.set(false);
            service.refresh_new_busy();
            match result {
                Ok(Ok(session)) => {
                    service.finish_new_session(session, draft, Some(selection));
                }
                Ok(Err(error)) if is_unknown_mutation_error(&error) => {
                    service.queue_unknown_session_create(PendingUnknownSessionCreate {
                        session_id,
                        request,
                        idempotency_key,
                        draft,
                        selection,
                        raw_new_prompt,
                        raw_new_attachments,
                        pending_token: None,
                    });
                }
                Ok(Err(error)) => service.new_error.set(Some(error_text(&error))),
                Err(error) => service.new_error.set(Some(
                    format!("creating the session did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Renames the session the actions sheet is open on.
    fn rename_open_session(&self) {
        if self.session_busy.get_untracked() {
            return;
        }
        let Some(id) = self.session_actions.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(id.as_str()) else {
            return;
        };
        let title = self.session_rename.get_untracked().trim().to_owned();
        if title.is_empty() {
            return;
        }
        self.session_busy.set(true);
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .rename_session(MutationRequest::new(RenameAgentSessionRequest {
                            session_id,
                            title,
                        }))
                        .await
                })
                .await;
            service.session_busy.set(false);
            match result {
                Ok(Ok(session)) => {
                    service.record_sidebar_session(&session);
                    let row = service
                        .workspace_records
                        .with(|workspaces| summary(&session, workspaces));
                    service.sessions.update(|sessions| {
                        if let Some(existing) = sessions.iter_mut().find(|s| s.id == row.id) {
                            *existing = row;
                        }
                    });
                    service.session_actions.set(None);
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_rename_task_failed",
                    format!("renaming the session did not finish: {error}"),
                )),
            }
        });
    }

    fn archive_sessions(&self, ids: &[String]) {
        let ids = ids.to_vec();
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            for id in ids {
                let Ok(session_id) = VibexSessionId::parse(id.as_str()) else {
                    continue;
                };
                let call = backend.clone();
                let result = crate::runtime::handle()
                    .spawn(
                        async move { call.archive_session(MutationRequest::new(session_id)).await },
                    )
                    .await;
                match result {
                    Ok(Ok(())) => service.drop_session(&id),
                    Ok(Err(error)) => service.fail(&error),
                    Err(error) => service.fail(&BackendError::failed(
                        "session_archive_task_failed",
                        format!("archiving the session did not finish: {error}"),
                    )),
                }
            }
        });
    }

    fn fork_sessions(&self, ids: &[String]) {
        let ids = ids
            .iter()
            .filter_map(|id| VibexSessionId::parse(id.as_str()).ok())
            .collect::<Vec<_>>();
        let service = self.clone();
        let backend = self.backend.clone();
        spawn(async move {
            for source_session_id in ids {
                let backend = backend.clone();
                match crate::runtime::handle()
                    .spawn(async move {
                        backend
                            .fork_session(MutationRequest::new(ForkAgentSessionRequest {
                                source_session_id,
                                through_sequence: ForkAgentSessionRequest::AT_TIP,
                                expected_source_end_sequence: None,
                            }))
                            .await
                    })
                    .await
                {
                    Ok(Ok(session)) => service.record_sidebar_session(&session),
                    Ok(Err(error)) => service.fail(&error),
                    Err(error) => service.fail(&BackendError::failed(
                        "session_fork_task_failed",
                        error.to_string(),
                    )),
                }
            }
            service.refresh();
        });
    }

    fn delete_sessions(&self, ids: &[String]) {
        let ids = ids.to_vec();
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            for id in ids {
                let Ok(session_id) = VibexSessionId::parse(id.as_str()) else {
                    continue;
                };
                let call = backend.clone();
                let result = crate::runtime::handle()
                    .spawn(
                        async move { call.delete_session(MutationRequest::new(session_id)).await },
                    )
                    .await;
                match result {
                    Ok(Ok(())) => service.drop_session(&id),
                    Ok(Err(error)) => service.fail(&error),
                    Err(error) => service.fail(&BackendError::failed(
                        "session_delete_task_failed",
                        format!("deleting the session did not finish: {error}"),
                    )),
                }
            }
        });
    }

    fn set_session_auto_continue(&self, id: &str, enabled: bool) {
        if enabled {
            self.clear_paused_turn_auto_continue(id);
            self.auto_continue_disabled_sessions.borrow_mut().remove(id);
        } else {
            self.auto_continue_disabled_sessions
                .borrow_mut()
                .insert(id.to_owned());
            if self.active.get_untracked().as_deref() == Some(id) {
                self.auto_continue_armed.set(false);
            }
        }
        self.auto_continue_sessions.update(|sessions| {
            if enabled {
                if !sessions.iter().any(|candidate| candidate == id) {
                    sessions.push(id.to_owned());
                }
            } else {
                sessions.retain(|candidate| candidate != id);
            }
        });
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetSessionAutoContinue {
            session_id: id.to_owned(),
            enabled,
        });
    }

    fn mark_read(&self, id: &str) {
        if !self
            .unread
            .get_untracked()
            .iter()
            .any(|candidate| candidate == id)
        {
            return;
        }
        self.unread
            .update(|unread| unread.retain(|candidate| candidate != id));
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetSessionsUnread {
            session_ids: vec![id.to_owned()],
            unread: false,
        });
    }

    pub fn toggle_pin(&self, id: &str) {
        let pinned = !self
            .pinned
            .get_untracked()
            .iter()
            .any(|candidate| candidate == id);
        self.pinned.update(|pinned| {
            if pinned.iter().any(|candidate| candidate == id) {
                pinned.retain(|candidate| candidate != id);
            } else {
                pinned.push(id.to_owned());
            }
        });
        self.persist_pins();
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetSessionPinned {
            session_id: id.to_owned(),
            pinned,
        });
    }

    fn create_folder(&self) {
        let name = self.folder_name.get_untracked().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let parent = self.folder_parent.get_untracked();
        let (project_id, workspace_id) = self.folder_scope.get_untracked();
        let service = self.clone();
        self.sidebar_mutation_attempt(
            RemoteSidebarOrganizationMutation::CreateFolder {
                name,
                project_id,
                workspace_id,
                parent_folder_id: parent,
            },
            1,
            Some(Rc::new(move || {
                service.folder_name.set(String::new());
                service.folder_open.set(false);
            })),
        );
    }

    fn open_sidebar_folder(
        &self,
        project_id: Option<String>,
        workspace_id: Option<String>,
        parent: Option<String>,
    ) {
        self.folder_scope.set((project_id, workspace_id));
        self.folder_parent.set(parent);
        self.folder_name.set(String::new());
        self.folder_open.set(true);
    }

    async fn reload_sidebar(&self) -> Result<(), BackendError> {
        let _sync = self.sidebar_sync.lock().await;
        let backend = self.sidebar_backend.clone();
        let snapshot = crate::runtime::handle()
            .spawn(async move { backend.sidebar_organization().await })
            .await
            .map_err(|error| {
                BackendError::failed("session_sidebar_read_failed", error.to_string())
            })??;
        self.apply_sidebar(snapshot);
        Ok(())
    }

    async fn submit_sidebar(
        &self,
        mutation: RemoteSidebarOrganizationMutation,
        revision: Option<u64>,
    ) -> Result<(), BackendError> {
        let _sync = self.sidebar_sync.lock().await;
        let backend = self.sidebar_backend.clone();
        let snapshot = crate::runtime::handle()
            .spawn(async move {
                backend
                    .mutate_sidebar_organization(mutation, revision)
                    .await
            })
            .await
            .map_err(|error| {
                BackendError::failed("session_sidebar_task_failed", error.to_string())
            })??;
        self.apply_sidebar(snapshot);
        Ok(())
    }

    fn apply_sidebar(&self, snapshot: RemoteSidebarOrganizationSnapshot) {
        if !self.alive.get() {
            return;
        }
        let mut view = SidebarOrganizationView::from_remote(&snapshot);
        self.sidebar_collapsed.borrow().apply_to_view(&mut view);
        let detailed = self
            .sidebar_mode_pending
            .get()
            .unwrap_or(view.hierarchy_mode == SidebarHierarchyMode::Detailed);
        view.hierarchy_mode = if detailed {
            SidebarHierarchyMode::Detailed
        } else {
            SidebarHierarchyMode::Compact
        };
        self.sidebar_detailed.set(detailed);
        self.auto_continue_paused
            .set(snapshot.auto_continue_paused_session_ids.clone());
        self.scheduled_sends.set(
            snapshot
                .scheduled_sends
                .iter()
                .map(|send| ScheduledSendView {
                    session_id: send.session_id.clone(),
                    message_id: send.message_id,
                    scheduled_at_ms: send.scheduled_at_ms,
                })
                .collect(),
        );
        let group_auto_continue = snapshot
            .groups
            .iter()
            .map(|group| {
                (
                    group.id.clone(),
                    view.auto_continue_group_enabled(group.auto_continue, &group.project_id),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let filing_choices = filing_choices_from_organization(&view.organization);
        self.sidebar_view.set(view);
        self.new_filing_choices.set(filing_choices);
        self.pinned.set(snapshot.pinned_session_ids.clone());
        self.unread.set(snapshot.unread_session_ids.clone());
        let mut auto = snapshot
            .auto_continue_session_ids
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let mut disabled = std::collections::BTreeSet::new();
        for (id, enabled) in &snapshot.auto_continue_session_overrides {
            if *enabled {
                auto.insert(id.clone());
            } else {
                auto.remove(id);
                disabled.insert(id.clone());
            }
        }
        *self.auto_continue_disabled_sessions.borrow_mut() = disabled;
        if let Some(active) = self.active.get_untracked()
            && self.auto_continue_blocked_for_session(&active)
        {
            self.auto_continue_armed.set(false);
        }
        self.auto_continue_sessions.set(auto.into_iter().collect());
        let mut sections = Vec::new();
        let mut folder_parents: BTreeMap<String, String> = BTreeMap::new();
        for placement in &snapshot.placements {
            if placement.item.kind == RemoteSidebarItemKind::Folder
                && let Some(parent) = placement.parent_folder_id.as_ref()
            {
                folder_parents.insert(placement.item.id.clone(), parent.clone());
            }
        }
        let folder_depth = |id: &str| {
            let mut depth = 0;
            let mut current = id;
            while let Some(parent) = folder_parents.get(current) {
                depth += 1;
                current = parent;
                if depth > 8 {
                    break;
                }
            }
            depth
        };
        let mut folder_members: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for placement in &snapshot.placements {
            if placement.item.kind == RemoteSidebarItemKind::Session
                && let Some(folder) = placement.parent_folder_id.as_ref()
            {
                folder_members
                    .entry(folder.clone())
                    .or_default()
                    .push(placement.item.id.clone());
            }
        }
        let local_collapsed = self.sidebar_collapsed.borrow();
        for folder in &snapshot.folders {
            sections.push(SidebarSectionView {
                kind: SidebarSectionKind::Folder,
                pinned: false,
                id: folder.id.clone(),
                project_id: folder.project_id.clone(),
                workspace_id: folder.workspace_id.clone(),
                parent_id: folder_parents.get(&folder.id).cloned(),
                depth: folder_depth(&folder.id),
                collapsed: local_collapsed.folders.contains(&folder.id),
                name: folder.name.clone(),
                session_ids: folder_members.remove(&folder.id).unwrap_or_default(),
                auto_archive_after_days: folder.auto_archive_after_days,
                auto_continue: false,
            });
        }
        for group in &snapshot.groups {
            sections.push(SidebarSectionView {
                kind: SidebarSectionKind::Group,
                pinned: group.pinned,
                id: group.id.clone(),
                project_id: Some(group.project_id.clone()),
                workspace_id: Some(group.workspace_id.clone()),
                parent_id: folder_parents.get(&group.id).cloned(),
                depth: 0,
                collapsed: local_collapsed.groups.contains(&group.id),
                name: group.name.clone(),
                session_ids: group.member_session_ids.clone(),
                auto_archive_after_days: None,
                auto_continue: group_auto_continue.get(&group.id).copied().unwrap_or(false),
            });
        }
        drop(local_collapsed);
        self.sidebar_sections.set(sections);
        *self.sidebar_snapshot.borrow_mut() = snapshot;
        self.sync_queue();
        self.persist_pins();
    }

    /// Gives a session being made its row in the drawer, before it exists.
    ///
    /// The drawer is built from the runtime's own list, which has nothing to
    /// say about a session whose request is still in flight. Without a row the
    /// reader who just created one would be looking at a drawer that does not
    /// contain it.
    fn record_pending_session(
        &self,
        session_id: &VibexSessionId,
        workspace: &WorkspaceSummary,
        title: &str,
        agent_id: &str,
        running: bool,
    ) {
        let id = session_id.as_str().to_owned();
        let row = SessionSummary {
            id: id.clone(),
            title: title.to_owned(),
            agent: agent_id.to_owned(),
            meta: age(unix_timestamp_ms()),
            state: if running {
                SessionState::Running
            } else {
                SessionState::Idle
            },
            terminal: false,
            project_id: workspace.project.id.as_str().to_owned(),
            project_name: workspace.project.name.clone(),
            workspace_id: workspace.workspace.id.as_str().to_owned(),
            workspace_label: workspace
                .git_branch
                .clone()
                .filter(|branch| !branch.trim().is_empty())
                .unwrap_or_default(),
        };
        *self.pending_created_session.borrow_mut() = Some(row.clone());
        self.sessions.update(|sessions| {
            if let Some(existing) = sessions.iter_mut().find(|existing| existing.id == id) {
                *existing = row;
            } else {
                sessions.insert(0, row);
            }
        });
    }

    fn clear_pending_created_session(&self, session_id: &str) {
        let mut pending = self.pending_created_session.borrow_mut();
        if pending
            .as_ref()
            .is_some_and(|created| created.id == session_id)
        {
            pending.take();
        }
        drop(pending);
        self.sessions
            .update(|sessions| sessions.retain(|row| row.id != session_id));
        if self.active.get_untracked().as_deref() == Some(session_id) {
            let fallback = self
                .session_records
                .with_untracked(|records| records.first().map(|s| s.id.as_str().to_owned()));
            if let Some(fallback) = fallback {
                self.open(&fallback);
            } else {
                self.clear_active_session();
            }
        }
    }

    fn record_sidebar_session(&self, session: &AgentSession) {
        self.session_records.update(|sessions| {
            if let Some(existing) = sessions
                .iter_mut()
                .find(|existing| existing.id == session.id)
            {
                *existing = session.clone();
            } else {
                sessions.push(session.clone());
            }
        });
    }

    fn sidebar_host(&self) -> SidebarTree {
        SidebarTree {
            rows: {
                let service = self.clone();
                Rc::new(move |query| service.sidebar_rows(query))
            },
            detailed: self.sidebar_detailed,
            session_filters: self.sidebar_session_filters,
            session_sort: self.sidebar_session_sort,
            on_toggle_filter: {
                let service = self.clone();
                Rc::new(move |filter| service.toggle_sidebar_session_filter(filter))
            },
            on_clear_filters: {
                let service = self.clone();
                Rc::new(move || service.clear_sidebar_session_filters())
            },
            on_set_sort: {
                let service = self.clone();
                Rc::new(move |sort| service.set_sidebar_session_sort(sort))
            },
            on_toggle_hierarchy: {
                let service = self.clone();
                Rc::new(move || service.toggle_sidebar_hierarchy())
            },
            on_toggle_row: {
                let service = self.clone();
                Rc::new(move |row| {
                    service.set_sidebar_row_collapsed(row.kind, &row.id, !row.collapsed);
                })
            },
            on_reveal_active: {
                let service = self.clone();
                Rc::new(move || service.reveal_sidebar_session())
            },
            on_collapse_all: {
                let service = self.clone();
                Rc::new(move || service.collapse_sidebar_projects())
            },
            on_move_row: {
                let service = self.clone();
                Rc::new(move |row, delta| service.move_sidebar_row(row, delta))
            },
            on_move_row_step: {
                let service = self.clone();
                Rc::new(move |row, upwards| service.move_sidebar_row_step(row, upwards))
            },
            row_move_targets: {
                let service = self.clone();
                Rc::new(move |row| service.sidebar_move_targets(row))
            },
            on_new_session: {
                let service = self.clone();
                Rc::new(move |row| {
                    let filing = match row.kind {
                        SidebarRowKind::Folder => {
                            Some(NewSessionFilingTarget::Folder(row.id.clone()))
                        }
                        SidebarRowKind::Group => {
                            Some(NewSessionFilingTarget::Group(row.id.clone()))
                        }
                        _ => None,
                    };
                    service.open_new_session_in(
                        row.workspace_id.clone(),
                        row.project_id.clone(),
                        filing,
                    )
                })
            },
            on_new_folder: {
                let service = self.clone();
                Rc::new(move |row| {
                    service.open_sidebar_folder(
                        row.project_id.clone(),
                        row.workspace_id.clone(),
                        None,
                    )
                })
            },
            batch_scope: {
                let service = self.clone();
                Rc::new(move |row| {
                    let filters = service.sidebar_session_filters.get_untracked();
                    service.sidebar_view.with(|view| {
                        service.session_records.with(|sessions| {
                            let mut ids = match row.kind {
                                SidebarRowKind::Project => sessions
                                    .iter()
                                    .filter(|session| {
                                        session.deleted_at_ms.is_none()
                                            && session.project_id.as_str() == row.id
                                    })
                                    .map(|session| session.id.as_str().to_owned())
                                    .collect(),
                                SidebarRowKind::Folder => {
                                    sidebar::folder_batch_ids(&view.organization, sessions, &row.id)
                                }
                                _ => Vec::new(),
                            };
                            if filters.narrowed() {
                                ids.retain(|id| {
                                    sessions
                                        .iter()
                                        .find(|session| session.id.as_str() == id)
                                        .is_some_and(|session| {
                                            sidebar::session_matches_filters(session, view, filters)
                                        })
                                });
                            }
                            ids
                        })
                    })
                })
            },
        }
    }

    fn toggle_sidebar_session_filter(&self, filter: SidebarSessionFilter) {
        self.sidebar_session_filters.update(|filters| {
            filters.flip(filter);
        });
    }

    fn clear_sidebar_session_filters(&self) {
        if self.sidebar_session_filters.get_untracked().narrowed() {
            self.sidebar_session_filters
                .set(SidebarSessionFilters::default());
        }
    }

    fn set_sidebar_session_sort(&self, sort: SidebarSessionSortMode) {
        if self.sidebar_session_sort.get_untracked() == sort {
            return;
        }
        self.sidebar_session_sort.set(sort);
        sidebar::save_sidebar_session_sort_for_host(&self.bundle_host_id, sort);
    }

    fn projected_sidebar(
        &self,
        view: &SidebarOrganizationView,
        query: &str,
    ) -> Vec<sidebar::SidebarRow> {
        let active = self
            .active
            .get()
            .and_then(|id| VibexSessionId::parse(id).ok());
        let filters = self.sidebar_session_filters.get();
        let sort = sidebar::to_desktop_session_sort(self.sidebar_session_sort.get());
        self.workspace_records.with(|workspaces| {
            self.session_records.with(|sessions| {
                sidebar::project_rows(
                    view,
                    workspaces,
                    sessions,
                    active.as_ref(),
                    query,
                    filters,
                    sort,
                )
            })
        })
    }

    fn toggle_sidebar_hierarchy(&self) {
        let detailed = !self.sidebar_detailed.get_untracked();
        self.sidebar_mode_pending.set(Some(detailed));
        self.display_sidebar_hierarchy(detailed);
        let request = self.sidebar_mode_request.get().wrapping_add(1);
        self.sidebar_mode_request.set(request);
        let service = self.clone();
        spawn(async move {
            let mode = if detailed {
                RemoteSidebarHierarchyMode::Detailed
            } else {
                RemoteSidebarHierarchyMode::Compact
            };
            let result = service
                .submit_sidebar(
                    RemoteSidebarOrganizationMutation::SetHierarchyMode { mode },
                    None,
                )
                .await;
            if !service.alive.get() || service.sidebar_mode_request.get() != request {
                return;
            }
            service.sidebar_mode_pending.set(None);
            let mode = service.sidebar_snapshot.borrow().hierarchy_mode;
            service.display_sidebar_hierarchy(mode == RemoteSidebarHierarchyMode::Detailed);
            if let Err(error) = result {
                service.fail(&error);
            }
        });
    }

    fn display_sidebar_hierarchy(&self, detailed: bool) {
        self.sidebar_detailed.set(detailed);
        self.sidebar_view.update(|view| {
            view.hierarchy_mode = if detailed {
                SidebarHierarchyMode::Detailed
            } else {
                SidebarHierarchyMode::Compact
            };
        });
    }

    fn sidebar_rows(&self, query: &str) -> Vec<SidebarRowView> {
        self.sidebar_view.with(|view| {
            let rows = self.projected_sidebar(view, query);
            let cards = sidebar::workspace_cards(&rows);
            let pinned = self.pinned.get();
            let project_appearances = self.workspace_records.with(|workspaces| {
                workspaces
                    .iter()
                    .map(|space| {
                        (
                            space.project.id.as_str().to_owned(),
                            view.project_appearances
                                .get(space.project.id.as_str())
                                .cloned()
                                .unwrap_or_else(|| {
                                    SidebarProjectAppearance::default_for(&space.project)
                                }),
                        )
                    })
                    .collect::<BTreeMap<_, _>>()
            });
            self.session_records.with(|sessions| {
                let by_id = sessions
                    .iter()
                    .map(|session| (session.id.as_str(), session))
                    .collect::<BTreeMap<_, _>>();
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| {
                        let id = row.id();
                        let kind = sidebar_kind(row.kind);
                        let session = (kind == SidebarRowKind::Session)
                            .then(|| by_id.get(id))
                            .flatten();
                        SidebarRowView {
                            id: id.to_owned(),
                            kind,
                            project_id: if kind == SidebarRowKind::Project {
                                Some(id.to_owned())
                            } else {
                                row.project_id.clone()
                            },
                            workspace_id: row.workspace_id.clone(),
                            title: if kind == SidebarRowKind::EmptyWorkspace {
                                copy::text("No sessions", "没有会话", "沒有工作階段").to_owned()
                            } else if kind == SidebarRowKind::Session && row.label.trim().is_empty()
                            {
                                copy::text("New session", "新会话", "新工作階段").to_owned()
                            } else {
                                row.label.clone()
                            },
                            detail: session
                                .map(|session| session.agent_id.as_str().to_owned())
                                .or_else(|| row.detail.clone())
                                .unwrap_or_default(),
                            metadata: session
                                .map(|session| {
                                    age(session.last_message_at_ms.max(session.updated_at_ms))
                                })
                                .unwrap_or_default(),
                            indent: row.indent,
                            card: cards[index].as_ref().map(|card| {
                                vibex_mobile_ui::screens::session::SidebarCardSlice {
                                    indent: card.indent,
                                    top: card.edge == sidebar::SidebarCardEdge::Top,
                                    bottom: card.edge == sidebar::SidebarCardEdge::Bottom,
                                }
                            }),
                            count: row.child_count,
                            project_mark: (kind == SidebarRowKind::Project).then(|| {
                                project_mark(
                                    project_appearances
                                        .get(id)
                                        .or_else(|| view.project_appearances.get(id)),
                                )
                            }),
                            collapsed: row.collapsed,
                            active: row.selected,
                            pinned: row.pinned
                                || kind == SidebarRowKind::Session
                                    && pinned.iter().any(|pinned| pinned == id),
                            unread: row.unread
                                && !(kind == SidebarRowKind::Session && row.selected),
                            auto_continue: row.auto_continue,
                            auto_continue_paused: row.auto_continue_paused,
                            scheduled: view
                                .scheduled_sends
                                .iter()
                                .any(|send| send.session_id == id),
                            state: row.state.map(display_state),
                            project_starts_in_worktree: kind == SidebarRowKind::Project
                                && view.project_location_preferences.get(id).is_some_and(
                                    |location| *location == NewSessionLocation::NewWorktree,
                                ),
                        }
                    })
                    .collect()
            })
        })
    }

    fn sync_local_sidebar_collapse(&self) {
        let local = self.sidebar_collapsed.borrow();
        self.sidebar_view.update(|view| local.apply_to_view(view));
        self.sidebar_sections.update(|sections| {
            for section in sections.iter_mut() {
                section.collapsed = match section.kind {
                    SidebarSectionKind::Folder => local.folders.contains(&section.id),
                    SidebarSectionKind::Group => local.groups.contains(&section.id),
                };
            }
        });
    }

    fn set_sidebar_row_collapsed(&self, kind: SidebarRowKind, id: &str, collapsed: bool) {
        let Some(local_kind) = local_sidebar_kind(kind) else {
            return;
        };
        let changed = self
            .sidebar_collapsed
            .borrow_mut()
            .set_collapsed(local_kind, id, collapsed);
        if changed {
            self.sidebar_collapsed
                .borrow()
                .save_for_host(&self.bundle_host_id);
            self.sync_local_sidebar_collapse();
        }
    }

    fn collapse_sidebar_projects(&self) {
        let project_ids = self.workspace_records.with(|workspaces| {
            self.session_records.with(|sessions| {
                sidebar::projects(workspaces, sessions)
                    .into_iter()
                    .map(|project| project.id)
                    .collect::<Vec<_>>()
            })
        });
        let changed = self
            .sidebar_collapsed
            .borrow_mut()
            .toggle_all_projects(&project_ids);
        if changed {
            self.sidebar_collapsed
                .borrow()
                .save_for_host(&self.bundle_host_id);
            self.sync_local_sidebar_collapse();
        }
    }

    fn reveal_sidebar_session(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let view = self.sidebar_view.get_untracked();
        let filters = self.sidebar_session_filters.get_untracked();
        if filters.narrowed() {
            let active_visible = self.session_records.with_untracked(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.id.as_str() == active)
                    .is_some_and(|session| {
                        sidebar::session_matches_filters(session, &view, filters)
                    })
            });
            if !active_visible {
                self.sidebar_session_filters
                    .set(SidebarSessionFilters::default());
            }
        }
        let mut expanded = view.clone();
        expanded.collapsed_project_ids.clear();
        expanded.collapsed_workspace_ids.clear();
        expanded.organization.collapsed_folder_ids.clear();
        expanded.organization.collapsed_group_ids.clear();
        let rows = untracked(|| self.projected_sidebar(&expanded, ""));
        let Some(index) = rows
            .iter()
            .position(|row| row.kind == sidebar::SidebarRowKind::Session && row.id() == active)
        else {
            return;
        };
        let mut depth = rows[index].depth;
        let mut ancestors = Vec::new();
        for row in rows[..index].iter().rev() {
            if row.depth >= depth {
                continue;
            }
            depth = row.depth;
            ancestors.push((row.kind, row.id().to_owned()));
        }
        let changed = self
            .sidebar_collapsed
            .borrow_mut()
            .expand_ancestors(&ancestors);
        if changed {
            self.sidebar_collapsed
                .borrow()
                .save_for_host(&self.bundle_host_id);
            self.sync_local_sidebar_collapse();
        }
    }

    fn move_sidebar_row(&self, moved: &SidebarRowView, delta: f32) {
        let rows = untracked(|| {
            self.sidebar_view
                .with(|view| self.projected_sidebar(view, ""))
        });
        let Some(index) = rows
            .iter()
            .position(|row| sidebar_kind(row.kind) == moved.kind && row.id() == moved.id)
        else {
            return;
        };
        let position = sidebar::row_at_position(
            delta,
            0.0,
            0.0,
            vibex_mobile_ui::theme::sidebar_row_height(),
        ) + index as f32
            + 0.5;
        if let Some(operation) = sidebar::move_operation(&rows, index, position) {
            if moved.kind == SidebarRowKind::Session {
                self.set_sidebar_session_sort(SidebarSessionSortMode::Manual);
            }
            self.sidebar_mutation(operation);
        }
    }

    /// Whether one row has a sibling above and below it in its own scope.
    fn sidebar_move_targets(&self, row: &SidebarRowView) -> (bool, bool) {
        let rows = untracked(|| {
            self.sidebar_view
                .with(|view| self.projected_sidebar(view, ""))
        });
        let same_scope = |candidate: &&sidebar::SidebarRow| {
            if row.kind == SidebarRowKind::Workspace {
                candidate.kind == sidebar::SidebarRowKind::Workspace
                    && candidate.project_id == row.project_id
            } else {
                matches!(
                    candidate.kind,
                    sidebar::SidebarRowKind::Session
                        | sidebar::SidebarRowKind::Folder
                        | sidebar::SidebarRowKind::Group
                ) && candidate.project_id == row.project_id
                    && candidate.workspace_id == row.workspace_id
                    && (candidate.indent - row.indent).abs() < f32::EPSILON
            }
        };
        let siblings = rows.iter().filter(same_scope).collect::<Vec<_>>();
        let Some(index) = siblings.iter().position(|candidate| {
            sidebar_kind(candidate.kind) == row.kind && candidate.id() == row.id
        }) else {
            return (false, false);
        };
        (index > 0, index + 1 < siblings.len())
    }

    /// Moves one row one step against the sibling beside it. A phone cannot
    /// drop a row it picked up on every platform, so the sheet carries the
    /// same move the drag performs.
    fn move_sidebar_row_step(&self, row: &SidebarRowView, upwards: bool) {
        let rows = untracked(|| {
            self.sidebar_view
                .with(|view| self.projected_sidebar(view, ""))
        });
        let same_scope = |candidate: &&sidebar::SidebarRow| {
            if row.kind == SidebarRowKind::Workspace {
                candidate.kind == sidebar::SidebarRowKind::Workspace
                    && candidate.project_id == row.project_id
            } else {
                matches!(
                    candidate.kind,
                    sidebar::SidebarRowKind::Session
                        | sidebar::SidebarRowKind::Folder
                        | sidebar::SidebarRowKind::Group
                ) && candidate.project_id == row.project_id
                    && candidate.workspace_id == row.workspace_id
                    && (candidate.indent - row.indent).abs() < f32::EPSILON
            }
        };
        let siblings = rows.iter().filter(same_scope).collect::<Vec<_>>();
        let Some(index) = siblings.iter().position(|candidate| {
            sidebar_kind(candidate.kind) == row.kind && candidate.id() == row.id
        }) else {
            return;
        };
        let target = if upwards {
            index.checked_sub(1)
        } else {
            (index + 1 < siblings.len()).then_some(index + 1)
        };
        let Some(anchor) = target.and_then(|target| siblings.get(target)) else {
            return;
        };
        let position = if upwards {
            vibex_core::RemoteSidebarDropPosition::Before
        } else {
            vibex_core::RemoteSidebarDropPosition::After
        };
        if row.kind == SidebarRowKind::Workspace {
            self.sidebar_mutation(RemoteSidebarOrganizationMutation::MoveWorkspaces {
                project_id: row.project_id.clone().unwrap_or_default(),
                workspace_ids: vec![row.workspace_id.clone().unwrap_or_default()],
                anchor_workspace_id: Some(anchor.id().to_owned()),
                position,
            });
            return;
        }
        let item_ref = |candidate: &sidebar::SidebarRow| {
            let kind = match candidate.kind {
                sidebar::SidebarRowKind::Folder => RemoteSidebarItemKind::Folder,
                sidebar::SidebarRowKind::Group => RemoteSidebarItemKind::Group,
                sidebar::SidebarRowKind::Project => RemoteSidebarItemKind::Project,
                _ => RemoteSidebarItemKind::Session,
            };
            vibex_core::RemoteSidebarItemRef {
                kind,
                id: candidate.id().to_owned(),
            }
        };
        let moved_kind = match row.kind {
            SidebarRowKind::Folder => RemoteSidebarItemKind::Folder,
            SidebarRowKind::Group => RemoteSidebarItemKind::Group,
            _ => RemoteSidebarItemKind::Session,
        };
        if row.kind == SidebarRowKind::Session {
            self.set_sidebar_session_sort(SidebarSessionSortMode::Manual);
        }
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::MoveItems {
            items: vec![vibex_core::RemoteSidebarItemRef {
                kind: moved_kind,
                id: row.id.clone(),
            }],
            anchor: Some(item_ref(anchor)),
            position,
            project_id: row.project_id.clone(),
        });
    }

    fn persist_pins(&self) {
        if let Ok(text) = serde_json::to_string(&self.pinned.get_untracked()) {
            let _ = Storage::set_item(PINS_KEY, text);
        }
    }

    fn rename_folder(&self, id: &str, name: &str) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::RenameFolder {
            folder_id: id.to_owned(),
            name,
        });
    }

    fn delete_folder(&self, id: &str) {
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::DeleteFolder {
            folder_id: id.to_owned(),
        });
    }

    fn move_session_to_folder(&self, id: &str, folder: Option<&str>) {
        let mutation = RemoteSidebarOrganizationMutation::MoveItems {
            items: vec![vibex_core::RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Session,
                id: id.to_owned(),
            }],
            anchor: folder.map(|folder| vibex_core::RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Folder,
                id: folder.to_owned(),
            }),
            position: if folder.is_some() {
                vibex_core::RemoteSidebarDropPosition::Into
            } else {
                vibex_core::RemoteSidebarDropPosition::After
            },
            project_id: None,
        };
        self.move_open.set(None);
        self.sidebar_mutation(mutation);
    }

    fn rename_group(&self, id: &str, name: &str) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::RenameGroup {
            group_id: id.to_owned(),
            name,
        });
    }

    fn set_group_pinned(&self, id: &str, pinned: bool) {
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetGroupPinned {
            group_id: id.to_owned(),
            pinned,
        });
    }

    fn set_group_auto_continue(&self, id: &str, enabled: bool) {
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetGroupAutoContinue {
            group_id: id.to_owned(),
            enabled,
        });
    }

    fn set_group_members(&self, id: &str, members: &[String]) {
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::SetGroupMembers {
            group_id: id.to_owned(),
            session_ids: members.to_vec(),
        });
    }

    fn delete_group(&self, id: &str) {
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::DeleteGroup {
            group_id: id.to_owned(),
        });
    }

    fn create_group(&self, name: &str, members: &[String]) {
        let name = name.trim().to_owned();
        if name.is_empty() || members.is_empty() {
            return;
        }
        let first = self.sessions.with(|sessions| {
            members.iter().find_map(|id| {
                sessions
                    .iter()
                    .find(|session| &session.id == id)
                    .map(|session| (session.project_id.clone(), session.workspace_id.clone()))
            })
        });
        let Some((project_id, workspace_id)) = first else {
            return;
        };
        self.sidebar_mutation(RemoteSidebarOrganizationMutation::CreateGroup {
            name,
            project_id,
            workspace_id,
            member_session_ids: members.to_vec(),
            parent_folder_id: None,
        });
    }

    fn sidebar_mutation(&self, mutation: RemoteSidebarOrganizationMutation) {
        self.sidebar_mutation_attempt(mutation, 1, None);
    }

    fn sidebar_mutation_attempt(
        &self,
        mutation: RemoteSidebarOrganizationMutation,
        retries: u8,
        done: Option<Rc<dyn Fn()>>,
    ) {
        let revision = matches!(
            mutation,
            RemoteSidebarOrganizationMutation::MoveItems { .. }
        )
        .then(|| self.sidebar_snapshot.borrow().revision);
        let service = self.clone();
        // Under an owner of its own: the call comes from a row of a list that
        // may be rebuilt at any moment, and a task spawned under that row's
        // owner is cancelled with it before its first poll.
        Owner::detached().run(move || {
            spawn(async move {
                match service.submit_sidebar(mutation.clone(), revision).await {
                    Ok(()) => {
                        if let Some(done) = done.as_ref() {
                            done();
                        }
                    }
                    Err(error)
                        if retries > 0
                            && (error.kind == BackendErrorKind::Conflict
                                || error.code.contains("stale_revision")) =>
                    {
                        if service.reload_sidebar().await.is_ok() {
                            service.sidebar_mutation_attempt(mutation, retries - 1, done);
                        } else {
                            service.fail(&error);
                        }
                    }
                    Err(error) => service.fail(&error),
                }
            });
        });
    }

    /// Archives the session the actions sheet is open on.
    fn archive_open_session(&self) {
        let Some(id) = self.session_actions.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(id.as_str()) else {
            return;
        };
        self.session_busy.set(true);
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .archive_session(MutationRequest::new(session_id))
                        .await
                })
                .await;
            service.session_busy.set(false);
            match result {
                Ok(Ok(())) => {
                    service.drop_session(&id);
                    service.session_actions.set(None);
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_archive_task_failed",
                    format!("archiving the session did not finish: {error}"),
                )),
            }
        });
    }

    /// Deletes the session the actions menu targeted, after the caller confirmed it.
    fn delete_open_session(&self) {
        let Some(id) = self.session_actions.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(id.as_str()) else {
            return;
        };
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            service.session_busy.set(true);
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .delete_session(MutationRequest::new(session_id))
                        .await
                })
                .await;
            service.session_busy.set(false);
            match result {
                Ok(Ok(())) => {
                    service.drop_session(&id);
                    service.session_actions.set(None);
                }
                Ok(Err(error)) => service.fail(&error),
                Err(error) => service.fail(&BackendError::failed(
                    "session_delete_task_failed",
                    format!("deleting the session did not finish: {error}"),
                )),
            }
        });
    }

    /// Removes a session row and opens the next one when it was the active.
    fn drop_session(&self, id: &str) {
        self.sessions
            .update(|sessions| sessions.retain(|s| s.id != id));
        self.session_records
            .update(|sessions| sessions.retain(|session| session.id.as_str() != id));
        self.drafts.borrow_mut().remove(id);
        self.attachment_drafts.borrow_mut().remove(id);
        self.persist_drafts();
        self.pinned
            .update(|pinned| pinned.retain(|candidate| candidate != id));
        if let Ok(text) = serde_json::to_string(&self.pinned.get_untracked()) {
            let _ = Storage::set_item(PINS_KEY, text);
        }
        if self.active.get_untracked().as_deref() != Some(id) {
            return;
        }
        match self.sessions.get_untracked().first().map(|s| s.id.clone()) {
            Some(next) => {
                // The removed session is not the one whose draft the next
                // open should save; clear the pointer first.
                self.active.set(None);
                self.open(&next);
            }
            None => {
                self.clear_active_session();
            }
        }
    }

    /// The page is working while either half of it is: a create, or the read
    /// of the choices it needs.
    fn refresh_new_busy(&self) {
        self.new_busy
            .set(self.new_creating.get() || self.new_choices_busy.get());
    }

    /// Starts writing a new session, with the runtime's choices.
    pub fn open_new_session(&self) {
        let workspace = self.session_records.with(|sessions| {
            let active = self.active.get_untracked()?;
            sessions
                .iter()
                .find(|session| session.id.as_str() == active)
                .map(|session| session.workspace_id.as_str().to_owned())
        });
        self.open_new_session_in(workspace, None, None);
    }

    fn open_new_session_in(
        &self,
        workspace: Option<String>,
        project: Option<String>,
        filing: Option<NewSessionFilingTarget>,
    ) {
        // The page always opens. It used to be refused while the choices it
        // needs were still being read, so closing the page during that read
        // and asking again did nothing at all: the tap was swallowed and the
        // page never came back.
        //
        // A read already on its way belongs to the page as it was; this one
        // takes over, and the older read writes nothing when it lands.
        let generation = self.new_choices_gen.get().wrapping_add(1);
        self.new_choices_gen.set(generation);
        // A session already being written keeps what was written: asking
        // again only points it at the place that was asked for.
        let writing = self.new_session_open.get_untracked();
        self.new_session_open.set(true);
        self.new_session_filing.set(filing);
        self.new_error.set(None);
        self.clear_visible_palettes();
        if !writing {
            self.new_title.set(String::new());
            self.new_prompt.set(String::new());
            self.new_attachments.set(Vec::new());
            self.new_worktree_branch.set(String::new());
            self.new_base_ref.set(String::new());
            self.new_armed_command.borrow_mut().take();
            self.new_armed_mentions.borrow_mut().clear();
        }
        self.new_workspaces.set(Vec::new());
        self.new_workspace.set(None);
        self.new_runtime_open.set(false);
        if !writing {
            if let Some(catalog) = self.runtime_catalog.get_untracked() {
                let options = catalog.options;
                let preferred = self.resolve_new_runtime_selection(&options, None);
                *self.new_runtime_options.borrow_mut() = options;
                *self.new_runtime_selection.borrow_mut() = preferred;
                self.rebuild_new_runtime_views();
            } else {
                self.new_runtime_options.borrow_mut().clear();
                *self.new_runtime_selection.borrow_mut() = None;
                self.new_runtime_summary.set(None);
                self.new_runtime_option_views.set(Vec::new());
                self.new_runtime_reasoning.set(Vec::new());
                self.new_runtime_modes.set(Vec::new());
                self.new_runtime_features.set(Vec::new());
            }
        }
        let edit_gen = self.new_runtime_edit_gen.get();
        let cached_spaces = {
            let spaces = self.workspace_records.get_untracked();
            (!self.workspaces_stale.get() && !spaces.is_empty()).then_some(spaces)
        };
        let cached_catalog = (!self.runtime_catalog_stale.get())
            .then(|| self.runtime_catalog.get_untracked())
            .flatten();
        if let (Some(spaces), Some(catalog)) = (cached_spaces.clone(), cached_catalog.clone()) {
            // This ask needs no read, so any read an earlier ask left behind
            // is now stale and must not keep the page's controls disabled: it
            // returns without clearing the flag, because its generation is
            // gone.
            self.new_choices_busy.set(false);
            self.refresh_new_busy();
            self.apply_new_session_choices(spaces, catalog, workspace, project, writing, edit_gen);
            return;
        }
        self.new_choices_busy.set(true);
        self.refresh_new_busy();
        let service = self.clone();
        let workspaces = self.workspace_backend.clone();
        let catalog_backend = self.backend.clone();
        // New session can be opened from a drawer or menu whose owner tears
        // down immediately; detaching prevents the workspace/catalogue fetch
        // from being cancelled.
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    let spaces_fut = async {
                        if let Some(spaces) = cached_spaces {
                            Ok(spaces)
                        } else {
                            workspaces.list_workspaces().await
                        }
                    };
                    let catalog_fut = async {
                        if let Some(catalog) = cached_catalog {
                            Ok(catalog)
                        } else {
                            catalog_backend.list_runtime_options().await
                        }
                    };
                    let (spaces, catalog) = tokio::join!(spaces_fut, catalog_fut);
                    Ok::<_, BackendError>((spaces?, catalog?))
                })
                .await;
            if !service.alive.get() {
                return;
            }
            // A later ask owns the page now: this read's answer is stale, and
            // it must not clear the busy state that ask set.
            if service.new_choices_gen.get() != generation {
                return;
            }
            service.new_choices_busy.set(false);
            service.refresh_new_busy();
            match result {
                Ok(Ok((spaces, catalog))) => {
                    service.workspaces_stale.set(false);
                    service.runtime_catalog_stale.set(false);
                    service.runtime_catalog.set(Some(catalog.clone()));
                    service.workspace_records.set(spaces.clone());
                    service.apply_new_session_choices(
                        spaces, catalog, workspace, project, writing, edit_gen,
                    );
                }
                Ok(Err(error)) => {
                    service.new_error.set(Some(error_text(&error)));
                    service.refresh_active_palettes();
                }
                Err(error) => {
                    service.new_error.set(Some(
                        format!("loading the new-session choices did not finish: {error}").into(),
                    ));
                    service.refresh_active_palettes();
                }
            }
        });
    }

    fn apply_new_session_choices(
        &self,
        spaces: Vec<WorkspaceSummary>,
        catalog: SessionRuntimeOptionCatalog,
        workspace: Option<String>,
        project: Option<String>,
        writing: bool,
        edit_gen: u64,
    ) {
        if !self.new_session_open.get_untracked() {
            return;
        }
        let workspace_choices = spaces
            .iter()
            .map(|space| WorkspaceChoice {
                id: space.workspace.id.as_str().to_owned(),
                project_id: space.project.id.as_str().to_owned(),
                name: space.project.name.clone(),
                detail: space.workspace.root_path.clone(),
            })
            .collect::<Vec<_>>();
        let options = catalog.options;
        let has_available = options
            .iter()
            .any(|option| option.availability == RuntimeOptionAvailability::Available);
        if !has_available {
            self.new_error.set(Some(
                copy::text(
                    "No ready Agent is available on this runtime.",
                    "该运行时没有就绪的 Agent。",
                    "該執行環境沒有就緒的 Agent。",
                )
                .into(),
            ));
        }
        let project_workspace = project.as_deref().and_then(|project| {
            spaces
                .iter()
                .filter(|space| space.project.id.as_str() == project)
                .min_by_key(|space| {
                    space.workspace.mode != vibex_core::WorkspaceMode::CurrentCheckout
                })
                .map(|space| space.workspace.id.as_str().to_owned())
        });
        self.new_workspace.set(
            workspace
                .or(project_workspace)
                .filter(|id| workspace_choices.iter().any(|choice| &choice.id == id))
                .or_else(|| workspace_choices.first().map(|choice| choice.id.clone())),
        );
        let existing = self.new_runtime_selection.borrow().clone();
        let preserve_existing = writing || self.new_runtime_edit_gen.get() != edit_gen;
        let preferred = if preserve_existing {
            existing
                .as_ref()
                .and_then(|selection| RuntimePreferences::revalidate_selection(&options, selection))
                .or_else(|| self.resolve_new_runtime_selection(&options, None))
        } else {
            self.resolve_new_runtime_selection(&options, None)
        };
        self.new_workspaces.set(workspace_choices);
        *self.new_runtime_options.borrow_mut() = options;
        *self.new_runtime_selection.borrow_mut() = preferred;
        self.rebuild_new_runtime_views();
        self.refresh_active_palettes();
    }

    /// Creates the session the sheet describes.
    fn create_new_session(&self) {
        if self.new_creating.get() {
            return;
        }
        let Some(workspace_id) = self.new_workspace.get_untracked() else {
            return;
        };
        let workspace = self.workspace_records.with(|workspaces| {
            workspaces
                .iter()
                .find(|space| space.workspace.id.as_str() == workspace_id)
                .cloned()
        });
        let selection = self.new_runtime_selection.borrow().clone();
        let (Some(workspace), Some(selection)) = (workspace, selection) else {
            return;
        };
        let options = self.new_runtime_options.borrow().clone();
        self.remember_runtime_selection(&selection, &options);
        self.new_creating.set(true);
        self.refresh_new_busy();
        self.new_error.set(None);
        let draft = self.new_session_draft();
        // The id is made here rather than left to the runtime, because the page
        // opens on it before the request goes out: the runtime takes the id it
        // is given, so the page the reader is looking at is the session being
        // made.
        let raw_new_prompt = self.new_prompt.get_untracked();
        let raw_new_attachments = self.new_attachments.get_untracked();
        let session_id = VibexSessionId::new();
        let idempotency_key = vibex_core::RequestId::new().into_string();
        let pending_token = self.begin_pending_turn(&session_id, &workspace, &draft, &selection);
        let service = self.clone();
        let web = self.web.clone();
        let backend = self.backend.clone();
        let request_id = session_id.clone();
        // The sheet closes as soon as the session exists, so this task must
        // not be owned by it: it would be cancelled before it ever ran, and
        // the session would never be made at all.
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let request = CreateAgentSessionRequest {
                runtime: selection.clone(),
                workspace_root: workspace.workspace.root_path.clone(),
                workspace_mode: workspace.workspace.mode,
                title: draft.title.clone(),
                safety: None,
                session_id: Some(request_id),
                defer_runtime_materialization: draft.command.is_none(),
                tools: Default::default(),
            };
            let request_for_rpc = request.clone();
            let key_for_rpc = idempotency_key.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .create_session(
                            MutationRequest::new(request_for_rpc).with_idempotency_key(key_for_rpc),
                        )
                        .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            service.new_creating.set(false);
            service.refresh_new_busy();
            match result {
                Ok(Ok(session)) => {
                    service.finish_new_session(session, draft, Some(selection));
                }
                Ok(Err(error)) if is_unknown_mutation_error(&error) => {
                    // The create RPC may have reached the desktop before the
                    // mobile socket suspended. Keep the optimistic session and
                    // reconcile on reconnect instead of tearing down the turn.
                    service.queue_unknown_session_create(PendingUnknownSessionCreate {
                        session_id,
                        request,
                        idempotency_key,
                        draft,
                        selection,
                        raw_new_prompt,
                        raw_new_attachments,
                        pending_token,
                    });
                }
                Ok(Err(error)) => {
                    service.rollback_failed_new_session(
                        session_id.as_str(),
                        pending_token,
                        raw_new_prompt,
                        raw_new_attachments,
                        error_text(&error),
                    );
                }
                Err(error) => {
                    service.rollback_failed_new_session(
                        session_id.as_str(),
                        pending_token,
                        raw_new_prompt,
                        raw_new_attachments,
                        format!("creating the session did not finish: {error}").into(),
                    );
                }
            }
        });
    }

    fn next_pending_turn_token(&self) -> u64 {
        let next = self.pending_turn_seq.get().wrapping_add(1).max(1);
        self.pending_turn_seq.set(next);
        next
    }

    fn has_authoritative_turn_after(
        &self,
        session_id: &str,
        baseline_sequence: Option<i64>,
    ) -> bool {
        self.model.borrow().items.iter().any(|item| {
            is_authoritative_turn_item(item)
                && item.session_id.as_str() == session_id
                && baseline_sequence.is_none_or(|baseline| item.sequence > baseline)
        })
    }

    fn has_response_after(&self, session_id: &str, baseline_sequence: Option<i64>) -> bool {
        self.model.borrow().items.iter().any(|item| {
            item.session_id.as_str() == session_id
                && baseline_sequence.is_none_or(|baseline| item.sequence > baseline)
                && matches!(
                    item.payload,
                    TimelinePayload::AgentMessage(_) | TimelinePayload::Error(_)
                )
        })
    }

    fn session_agent_id(&self, session_id: &str) -> String {
        self.session_records
            .with_untracked(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.id.as_str() == session_id)
                    .map(|session| session.agent_id.as_str().to_owned())
            })
            .or_else(|| {
                (self.active.get_untracked().as_deref() == Some(session_id))
                    .then(|| {
                        self.runtime_state
                            .borrow()
                            .as_ref()
                            .map(|state| state.desired.agent_id.as_str().to_owned())
                    })
                    .flatten()
            })
            .unwrap_or_default()
    }

    /// Clears the open composer immediately on send, returning the prior draft
    /// and attachments so a failed request can put them back if nothing new was
    /// typed in the meantime.
    fn clear_composer_for_send(&self) -> (String, Vec<AttachmentItem>) {
        let raw_draft = self.draft.get_untracked();
        let raw_attachments = self.attachments.get_untracked();
        self.draft.set(String::new());
        self.attachments.set(Vec::new());
        self.reset_palettes();
        self.armed_command.borrow_mut().take();
        self.armed_mentions.borrow_mut().clear();
        self.stash_draft();
        self.persist_drafts();
        (raw_draft, raw_attachments)
    }

    fn restore_composer_after_failed_send(
        &self,
        session_id: &str,
        raw_draft: String,
        raw_attachments: Vec<AttachmentItem>,
    ) {
        if self.active.get_untracked().as_deref() == Some(session_id) {
            if self.draft.get_untracked().trim().is_empty() && !raw_draft.trim().is_empty() {
                self.draft.set(raw_draft);
            }
            if self.attachments.get_untracked().is_empty() && !raw_attachments.is_empty() {
                self.attachments.set(raw_attachments);
            }
            self.stash_draft();
            self.persist_drafts();
        } else {
            let mut drafts = self.drafts.borrow_mut();
            if drafts.get(session_id).is_none_or(|d| d.trim().is_empty())
                && !raw_draft.trim().is_empty()
            {
                drafts.insert(session_id.to_owned(), raw_draft);
            }
            drop(drafts);
            let mut att_drafts = self.attachment_drafts.borrow_mut();
            if att_drafts.get(session_id).is_none_or(Vec::is_empty) && !raw_attachments.is_empty() {
                att_drafts.insert(session_id.to_owned(), raw_attachments);
            }
            drop(att_drafts);
            self.persist_drafts();
        }
    }

    fn rollback_failed_new_session(
        &self,
        session_id: &str,
        pending_token: Option<u64>,
        raw_new_prompt: String,
        raw_new_attachments: Vec<AttachmentItem>,
        message: SharedString,
    ) {
        // Nothing was made, so nothing may keep showing a turn the runtime will
        // never answer for.
        if let Some(token) = pending_token {
            self.finish_pending_turn(token);
        }
        self.clear_pending_created_session(session_id);
        if self.new_prompt.get_untracked().trim().is_empty() && !raw_new_prompt.trim().is_empty() {
            self.new_prompt.set(raw_new_prompt);
        }
        if self.new_attachments.get_untracked().is_empty() && !raw_new_attachments.is_empty() {
            self.new_attachments.set(raw_new_attachments);
        }
        self.publish();
        self.new_error.set(Some(message));
    }

    fn has_pending_unknown_session_create(&self, session_id: &str) -> bool {
        self.pending_unknown_session_creates
            .borrow()
            .iter()
            .any(|entry| entry.session_id.as_str() == session_id)
    }

    fn has_matching_user_message_after(
        &self,
        session_id: &str,
        baseline_sequence: Option<i64>,
        expected_text: &str,
    ) -> bool {
        self.model.borrow().items.iter().any(|item| {
            item.session_id.as_str() == session_id
                && baseline_sequence.is_none_or(|baseline| item.sequence > baseline)
                && matches!(
                    &item.payload,
                    TimelinePayload::UserMessage(message) if message.text == expected_text
                )
        })
    }

    fn queue_unknown_send(&self, entry: PendingUnknownSend) {
        self.pending_unknown_sends.borrow_mut().push(entry);
        if self.connection.get_untracked() == ConnectionState::Online {
            self.reconcile_unknown_mutations();
        }
    }

    fn queue_unknown_sidebar_send(&self, entry: PendingUnknownSidebarSend) {
        self.pending_unknown_sidebar_sends.borrow_mut().push(entry);
        if self.connection.get_untracked() == ConnectionState::Online {
            self.reconcile_unknown_mutations();
        }
    }

    fn queue_unknown_session_create(&self, entry: PendingUnknownSessionCreate) {
        self.pending_unknown_session_creates
            .borrow_mut()
            .push(entry);
        if self.connection.get_untracked() == ConnectionState::Online {
            self.reconcile_unknown_mutations();
        }
    }

    fn has_pending_unknown_mutations(&self) -> bool {
        !self.pending_unknown_session_creates.borrow().is_empty()
            || !self.pending_unknown_sends.borrow().is_empty()
            || !self.pending_unknown_sidebar_sends.borrow().is_empty()
    }

    fn schedule_unknown_reconcile_retry(&self) {
        if !self.alive.get() || self.reconcile_unknown_retry_scheduled.replace(true) {
            return;
        }
        let service = self.clone();
        detach(async move {
            struct ClearRetry(Rc<Cell<bool>>);
            impl Drop for ClearRetry {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _guard = ClearRetry(service.reconcile_unknown_retry_scheduled.clone());
            timer(REFRESH_TRANSIENT_RETRY_DELAY).await;
            if service.alive.get()
                && service.connection.get_untracked() == ConnectionState::Online
                && service.has_pending_unknown_mutations()
            {
                service.reconcile_unknown_mutations();
            }
        });
    }

    fn reconcile_unknown_mutations(&self) {
        if self.reconciling_unknown.get() {
            // A pass is already in flight (and may have `take`n the queues);
            // remember that a fresh trigger/reconnect arrived so the loop runs
            // another pass before exiting even if the current pass hit a
            // stale-socket error.
            self.reconcile_unknown_dirty.set(true);
            return;
        }
        if !self.has_pending_unknown_mutations() {
            return;
        }
        self.reconcile_unknown_dirty.set(false);
        self.reconciling_unknown.set(true);
        let service = self.clone();
        detach(async move {
            struct ClearReconciling(Rc<Cell<bool>>);
            impl Drop for ClearReconciling {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _guard = ClearReconciling(service.reconciling_unknown.clone());
            loop {
                service.reconcile_unknown_dirty.set(false);
                let hit_offline = service.run_unknown_mutation_reconciliation().await;
                if !service.alive.get()
                    || !service.has_pending_unknown_mutations()
                    || service.connection.get_untracked() != ConnectionState::Online
                {
                    break;
                }
                if service.reconcile_unknown_dirty.replace(false) {
                    continue;
                }
                if hit_offline {
                    // Still marked Online after a retryable error (e.g.
                    // `remote_rpc_timeout` or concurrency limit that keeps the
                    // socket open): retry after backoff so queued items do not
                    // sit stranded without a reconnect.
                    service.schedule_unknown_reconcile_retry();
                    break;
                }
            }
        });
    }

    /// Reconciles one pass of queued unknown-outcome mutations against the
    /// desktop authority. Returns `true` if any query hit an offline/unknown
    /// transport error and remaining items should wait for the next reconnect
    /// or transient retry.
    async fn run_unknown_mutation_reconciliation(&self) -> bool {
        let mut hit_offline = false;

        // 1. Reconcile unknown new-session creations first so any follow-up
        //    initial prompt gets handed off cleanly.
        let creates = std::mem::take(&mut *self.pending_unknown_session_creates.borrow_mut());
        let mut deferred_creates = Vec::new();
        for entry in creates {
            if !self.alive.get() {
                deferred_creates.push(entry);
                hit_offline = true;
                continue;
            }
            if hit_offline {
                deferred_creates.push(entry);
                continue;
            }
            let existing = self.session_records.with_untracked(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.id == entry.session_id)
                    .cloned()
            });
            if let Some(session) = existing {
                self.finish_new_session(session, entry.draft, Some(entry.selection));
                continue;
            }
            let backend = self.backend.clone();
            let lookup_id = entry.session_id.clone();
            let opened = crate::runtime::handle()
                .spawn(async move { backend.open_session(lookup_id).await })
                .await;
            if !self.alive.get() {
                deferred_creates.push(entry);
                hit_offline = true;
                continue;
            }
            match opened {
                Ok(Ok(session)) => {
                    self.finish_new_session(session, entry.draft, Some(entry.selection));
                    continue;
                }
                Ok(Err(error)) if is_retryable_reconcile_error(&error) => {
                    deferred_creates.push(entry);
                    hit_offline = true;
                    continue;
                }
                _ => {}
            }
            // The session does not exist on the desktop yet: retry create once
            // with the same idempotency key so switching away right after
            // tapping Create still completes cleanly.
            let backend = self.backend.clone();
            let web = self.web.clone();
            let request = entry.request.clone();
            let key = entry.idempotency_key.clone();
            let retried = crate::runtime::handle()
                .spawn(async move {
                    let _disconnect_guard = web.acquire_disconnect_guard();
                    backend
                        .create_session(MutationRequest::new(request).with_idempotency_key(key))
                        .await
                })
                .await;
            if !self.alive.get() {
                deferred_creates.push(entry);
                hit_offline = true;
                continue;
            }
            match retried {
                Ok(Ok(session)) => {
                    self.finish_new_session(session, entry.draft, Some(entry.selection));
                }
                Ok(Err(error)) if is_retryable_reconcile_error(&error) => {
                    deferred_creates.push(entry);
                    hit_offline = true;
                }
                Ok(Err(error)) => {
                    self.rollback_failed_new_session(
                        entry.session_id.as_str(),
                        entry.pending_token,
                        entry.raw_new_prompt,
                        entry.raw_new_attachments,
                        error_text(&error),
                    );
                }
                Err(error) => {
                    self.rollback_failed_new_session(
                        entry.session_id.as_str(),
                        entry.pending_token,
                        entry.raw_new_prompt,
                        entry.raw_new_attachments,
                        format!("creating the session did not finish: {error}").into(),
                    );
                }
            }
        }
        if !deferred_creates.is_empty() {
            let mut queue = self.pending_unknown_session_creates.borrow_mut();
            deferred_creates.append(&mut *queue);
            *queue = deferred_creates;
        }

        // 2. Reconcile unknown message sends before ever restoring a composer
        //    draft, so already-delivered messages never reappear in the input.
        let sends = std::mem::take(&mut *self.pending_unknown_sends.borrow_mut());
        let mut deferred_sends = Vec::new();
        for entry in sends {
            if !self.alive.get() {
                deferred_sends.push(entry);
                hit_offline = true;
                continue;
            }
            if hit_offline {
                deferred_sends.push(entry);
                continue;
            }
            if self.has_authoritative_turn_after(&entry.session_id, entry.baseline_sequence) {
                continue;
            }
            let Ok(session_id) = VibexSessionId::parse(entry.session_id.clone()) else {
                continue;
            };
            let decision = match &entry.reconcile_mode {
                UnknownSendReconcileMode::Submission {
                    request_id,
                    message_idempotency_key,
                } => {
                    let web = self.web.clone();
                    let backend = self.backend.clone();
                    let request_id = request_id.clone();
                    let query_session_id = session_id.clone();
                    let message_key = message_idempotency_key.clone();
                    let query_result = crate::runtime::handle()
                        .spawn(async move {
                            match web.resolve_unknown_mutation(&request_id).await {
                                Err(error)
                                    if error.code == "remote_mutation_result_query_unavailable" =>
                                {
                                    backend
                                        .agent_message_submission(
                                            vibex_core::GetMessageSubmissionRequest {
                                                session_id: query_session_id,
                                                message_idempotency_key: message_key,
                                            },
                                        )
                                        .await
                                }
                                other => other,
                            }
                        })
                        .await;
                    if !self.alive.get() {
                        deferred_sends.push(entry);
                        hit_offline = true;
                        continue;
                    }
                    match query_result {
                        Ok(result) => classify_submission_reconcile(&result),
                        Err(_) => SubmissionReconcileDecision::RetryLater,
                    }
                }
                UnknownSendReconcileMode::TimelineOnly => {
                    SubmissionReconcileDecision::FallbackTimelineCheck
                }
            };
            match decision {
                SubmissionReconcileDecision::ConfirmedAccepted => {
                    if self.active.get_untracked().as_deref() == Some(entry.session_id.as_str()) {
                        self.reload(&session_id);
                    }
                }
                SubmissionReconcileDecision::ConfirmedAbsent => {
                    self.finish_pending_turn(entry.pending_token);
                    if let Some((raw_draft, raw_attachments)) = entry.composer_snapshot
                        && !self.has_authoritative_turn_after(
                            &entry.session_id,
                            entry.baseline_sequence,
                        )
                    {
                        self.restore_composer_after_failed_send(
                            &entry.session_id,
                            raw_draft,
                            raw_attachments,
                        );
                    }
                    self.publish();
                }
                SubmissionReconcileDecision::RetryLater => {
                    deferred_sends.push(entry);
                    hit_offline = true;
                }
                SubmissionReconcileDecision::FallbackTimelineCheck => {
                    let backend = self.backend.clone();
                    let fetch_session_id = session_id.clone();
                    let resume =
                        entry
                            .baseline_sequence
                            .filter(|seq| *seq > 0)
                            .map(|after_sequence| MobileTimelineResume {
                                after_sequence,
                                verify_first: None,
                                max_items: MOBILE_TIMELINE_DELTA_MAX_ITEMS,
                            });
                    let fetched = crate::runtime::handle()
                        .spawn(fetch_timeline_incremental_or_full(
                            backend,
                            fetch_session_id,
                            resume,
                        ))
                        .await;
                    if !self.alive.get() {
                        deferred_sends.push(entry);
                        hit_offline = true;
                        continue;
                    }
                    match fetched {
                        Ok(Ok(outcome)) => {
                            let has_new_turn = timeline_outcome_has_turn_after(
                                &outcome,
                                &entry.session_id,
                                entry.baseline_sequence,
                            );
                            if self.active.get_untracked().as_deref()
                                == Some(entry.session_id.as_str())
                            {
                                self.apply_timeline_outcome(&session_id, outcome);
                            }
                            if !has_new_turn
                                && !self.has_authoritative_turn_after(
                                    &entry.session_id,
                                    entry.baseline_sequence,
                                )
                            {
                                self.finish_pending_turn(entry.pending_token);
                                if let Some((raw_draft, raw_attachments)) = entry.composer_snapshot
                                {
                                    self.restore_composer_after_failed_send(
                                        &entry.session_id,
                                        raw_draft,
                                        raw_attachments,
                                    );
                                }
                                self.publish();
                            }
                        }
                        Ok(Err(error)) if is_retryable_reconcile_error(&error) => {
                            deferred_sends.push(entry);
                            hit_offline = true;
                        }
                        Ok(Err(error)) => {
                            log::warn!(
                                "dropping unknown send reconcile for {} after permanent timeline error: {} ({})",
                                entry.session_id,
                                error.code,
                                error.message
                            );
                            self.finish_pending_turn(entry.pending_token);
                            self.publish();
                        }
                        Err(error) => {
                            log::warn!(
                                "dropping unknown send reconcile for {} after timeline task join error: {error}",
                                entry.session_id
                            );
                            self.finish_pending_turn(entry.pending_token);
                            self.publish();
                        }
                    }
                }
            }
        }
        if !deferred_sends.is_empty() {
            let mut queue = self.pending_unknown_sends.borrow_mut();
            deferred_sends.append(&mut *queue);
            *queue = deferred_sends;
        }

        // 3. Reconcile unknown queued/scheduled sidebar sends against a fresh
        //    sidebar snapshot (and timeline if already dispatched).
        let sidebar_sends = std::mem::take(&mut *self.pending_unknown_sidebar_sends.borrow_mut());
        if !sidebar_sends.is_empty() {
            let mut deferred_sidebar = Vec::new();
            if hit_offline {
                deferred_sidebar = sidebar_sends;
            } else {
                match self.reload_sidebar().await {
                    Ok(()) => {
                        for entry in sidebar_sends {
                            if !self.alive.get() || hit_offline {
                                deferred_sidebar.push(entry);
                                hit_offline = true;
                                continue;
                            }
                            if sidebar_snapshot_confirms_send(
                                &self.sidebar_snapshot.borrow(),
                                &entry,
                            ) {
                                continue;
                            }
                            if self.has_matching_user_message_after(
                                &entry.session_id,
                                entry.baseline_sequence,
                                &entry.text,
                            ) {
                                continue;
                            }
                            // The queued/scheduled message may have been accepted
                            // and already dispatched into the session timeline
                            // while the app was backgrounded. Check the fresh
                            // timeline before restoring the draft.
                            if let Ok(session_id) = VibexSessionId::parse(entry.session_id.clone())
                            {
                                let backend = self.backend.clone();
                                let fetch_session_id = session_id.clone();
                                let resume = entry.baseline_sequence.filter(|seq| *seq > 0).map(
                                    |after_sequence| MobileTimelineResume {
                                        after_sequence,
                                        verify_first: None,
                                        max_items: MOBILE_TIMELINE_DELTA_MAX_ITEMS,
                                    },
                                );
                                let fetched = crate::runtime::handle()
                                    .spawn(fetch_timeline_incremental_or_full(
                                        backend,
                                        fetch_session_id,
                                        resume,
                                    ))
                                    .await;
                                if !self.alive.get() {
                                    deferred_sidebar.push(entry);
                                    hit_offline = true;
                                    continue;
                                }
                                match fetched {
                                    Ok(Ok(outcome)) => {
                                        let dispatched = timeline_outcome_has_user_message_after(
                                            &outcome,
                                            &entry.session_id,
                                            entry.baseline_sequence,
                                            &entry.text,
                                        );
                                        if self.active.get_untracked().as_deref()
                                            == Some(entry.session_id.as_str())
                                        {
                                            self.apply_timeline_outcome(&session_id, outcome);
                                        }
                                        if dispatched {
                                            continue;
                                        }
                                    }
                                    Ok(Err(error)) if is_retryable_reconcile_error(&error) => {
                                        deferred_sidebar.push(entry);
                                        hit_offline = true;
                                        continue;
                                    }
                                    Ok(Err(error)) => {
                                        log::warn!(
                                            "dropping unknown sidebar send reconcile for {} after permanent timeline error: {} ({})",
                                            entry.session_id,
                                            error.code,
                                            error.message
                                        );
                                        continue;
                                    }
                                    Err(error) => {
                                        log::warn!(
                                            "dropping unknown sidebar send reconcile for {} after timeline task join error: {error}",
                                            entry.session_id
                                        );
                                        continue;
                                    }
                                }
                            }
                            self.restore_composer_after_failed_send(
                                &entry.session_id,
                                entry.raw_draft,
                                entry.raw_attachments,
                            );
                        }
                    }
                    Err(error) if is_retryable_reconcile_error(&error) => {
                        deferred_sidebar = sidebar_sends;
                        hit_offline = true;
                    }
                    Err(error) => {
                        log::warn!(
                            "dropping {} unknown sidebar send reconciles after permanent sidebar reload error: {} ({})",
                            sidebar_sends.len(),
                            error.code,
                            error.message
                        );
                    }
                }
            }
            if !deferred_sidebar.is_empty() {
                let mut queue = self.pending_unknown_sidebar_sends.borrow_mut();
                deferred_sidebar.append(&mut *queue);
                *queue = deferred_sidebar;
            }
        }

        hit_offline
    }

    /// Appends an optimistic pending turn to an existing session immediately on
    /// send so the bubble, working header, and generating row appear before the
    /// runtime answers.
    fn begin_existing_pending_turn(
        &self,
        session_id: &VibexSessionId,
        text: &str,
        attachments: &[AttachmentItem],
    ) -> (u64, Option<i64>) {
        let id = session_id.as_str();
        let baseline_sequence = self
            .model
            .borrow()
            .items
            .iter()
            .filter(|item| item.session_id == *session_id)
            .map(|item| item.sequence)
            .max();
        let mut previous_state = None;
        self.sessions.update(|sessions| {
            if let Some(row) = sessions.iter_mut().find(|row| row.id == id) {
                previous_state = Some(row.state);
                row.state = SessionState::Running;
            }
        });
        let token = self.next_pending_turn_token();
        let title = self.sessions.with_untracked(|sessions| {
            sessions
                .iter()
                .find(|row| row.id == id)
                .map(|row| row.title.clone())
                .unwrap_or_default()
        });
        let agent_id = self.session_agent_id(id);
        self.pending_turn.set(Some(PendingTurn {
            token,
            session_id: id.to_owned(),
            text: text.to_owned(),
            attachments: attachments.to_vec(),
            title,
            agent_id,
            baseline_sequence,
            previous_state,
            started_at_ms: unix_timestamp_ms(),
        }));
        self.publish();
        (token, baseline_sequence)
    }

    fn existing_or_new_pending_turn(
        &self,
        session_id: &VibexSessionId,
        text: &str,
        attachments: &[AttachmentItem],
    ) -> (u64, Option<i64>) {
        if let Some(pending) = self.pending_turn.get_untracked()
            && pending.session_id == session_id.as_str()
        {
            return (pending.token, pending.baseline_sequence);
        }
        self.begin_existing_pending_turn(session_id, text, attachments)
    }

    fn finish_pending_turn(&self, token: u64) {
        let Some(pending) = self.pending_turn.get_untracked() else {
            return;
        };
        if pending.token != token {
            return;
        }
        self.pending_turn.set(None);
        let authoritative = self
            .session_states
            .borrow()
            .get(&pending.session_id)
            .copied()
            .map(display_state);
        if let Some(state) = authoritative.or(pending.previous_state) {
            self.sessions.update(|sessions| {
                if let Some(row) = sessions.iter_mut().find(|row| row.id == pending.session_id) {
                    row.state = state;
                }
            });
        }
    }

    /// Puts the reader's own turn on the page while the session is being made.
    ///
    /// The sheet closes the moment they press create, and the runtime may take
    /// a while to answer over a link that is still pairing. Showing their
    /// message with a working header over it is the difference between "this
    /// has begun" and "this app is stuck".
    fn begin_pending_turn(
        &self,
        session_id: &VibexSessionId,
        workspace: &WorkspaceSummary,
        draft: &NewSessionDraft,
        selection: &SessionRuntimeSelection,
    ) -> Option<u64> {
        let title = draft
            .title
            .clone()
            .or_else(|| (!draft.text.trim().is_empty()).then(|| draft.text.trim().to_owned()))
            .unwrap_or_else(|| copy::text("New session", "新建会话", "新增工作階段").to_owned());
        let has_prompt =
            draft.command.is_some() || !draft.text.is_empty() || !draft.attachments.is_empty();
        self.new_runtime_open.set(false);
        self.new_session_open.set(false);
        self.new_session_filing.set(None);
        self.new_prompt.set(String::new());
        self.new_attachments.set(Vec::new());
        self.new_title.set(String::new());
        self.new_armed_command.borrow_mut().take();
        self.new_armed_mentions.borrow_mut().clear();
        self.reset_palettes();
        // A row of its own in the drawer, so the session the reader is on is
        // where they expect it, under the words they just wrote.
        self.record_pending_session(
            session_id,
            workspace,
            &title,
            selection.agent_id.as_str(),
            has_prompt,
        );
        let token = has_prompt.then(|| {
            let token = self.next_pending_turn_token();
            self.pending_turn.set(Some(PendingTurn {
                token,
                session_id: session_id.as_str().to_owned(),
                text: draft.text.clone(),
                attachments: draft.attachments.clone(),
                title,
                agent_id: selection.agent_id.as_str().to_owned(),
                baseline_sequence: None,
                previous_state: None,
                started_at_ms: unix_timestamp_ms(),
            }));
            token
        });
        // Open locally without firing premature backend reads: the session does
        // not exist on the desktop until `create_session` resolves, so fetching
        // now would only race a failing reload against the optimistic view.
        self.open_local_session(session_id.as_str());
        // Seed the composer chip with the selection just submitted so it does
        // not sit on the "Model" placeholder while the runtime creates the session.
        let options = self.new_runtime_options.borrow().clone();
        self.rebuild_runtime_summary(selection, &options);
        self.publish();
        token
    }

    fn new_session_draft(&self) -> NewSessionDraft {
        let title = self.new_title.get_untracked().trim().to_owned();
        let text = self.new_prompt.get_untracked().trim().to_owned();
        let command = matching_armed_command(self.new_armed_command.borrow().as_ref(), &text);
        let mentions = armed_mentions_matching(&self.new_armed_mentions.borrow(), &text);
        NewSessionDraft {
            title: (!title.is_empty()).then_some(title),
            text,
            attachments: self.new_attachments.get_untracked(),
            command,
            mentions,
            filing: self.new_session_filing.get_untracked(),
        }
    }

    fn finish_new_session(
        &self,
        session: AgentSession,
        draft: NewSessionDraft,
        selection: Option<SessionRuntimeSelection>,
    ) {
        if !self.alive.get() {
            return;
        }
        {
            let mut pending = self.pending_created_session.borrow_mut();
            if pending
                .as_ref()
                .is_some_and(|created| created.id == session.id.as_str())
            {
                pending.take();
            }
        }
        self.new_session_open.set(false);
        self.record_sidebar_session(&session);
        self.session_states
            .borrow_mut()
            .entry(session.id.as_str().to_owned())
            .or_insert(session.state);
        let has_prompt =
            draft.command.is_some() || !draft.text.is_empty() || !draft.attachments.is_empty();
        let already_active = self.active.get_untracked().as_deref() == Some(session.id.as_str());
        match draft.filing.as_ref() {
            Some(NewSessionFilingTarget::Folder(folder)) => {
                let valid = self.sidebar_view.with(|view| {
                    view.organization.folder(folder).is_some_and(|item| {
                        item.project_id
                            .as_deref()
                            .is_some_and(|project| project == session.project_id.as_str())
                            && item
                                .workspace_id
                                .as_deref()
                                .is_none_or(|workspace| workspace == session.workspace_id.as_str())
                    })
                });
                if valid {
                    self.set_sidebar_row_collapsed(SidebarRowKind::Folder, folder, false);
                    self.sidebar_mutation(RemoteSidebarOrganizationMutation::MoveItems {
                        items: vec![vibex_core::RemoteSidebarItemRef {
                            kind: RemoteSidebarItemKind::Session,
                            id: session.id.as_str().to_owned(),
                        }],
                        anchor: Some(vibex_core::RemoteSidebarItemRef {
                            kind: RemoteSidebarItemKind::Folder,
                            id: folder.clone(),
                        }),
                        position: vibex_core::RemoteSidebarDropPosition::Into,
                        project_id: Some(session.project_id.as_str().to_owned()),
                    });
                }
            }
            Some(NewSessionFilingTarget::Group(group_id)) => {
                let members = self.sidebar_view.with(|view| {
                    view.organization
                        .group(group_id)
                        .filter(|group| {
                            group.project_id == session.project_id.as_str()
                                && group.workspace_id == session.workspace_id.as_str()
                        })
                        .map(|group| group.member_session_ids.clone())
                });
                if let Some(mut members) = members {
                    let new_id = session.id.as_str().to_owned();
                    if !members.contains(&new_id) {
                        members.push(new_id);
                    }
                    self.set_sidebar_row_collapsed(SidebarRowKind::Group, group_id, false);
                    self.set_group_members(group_id, &members);
                }
            }
            None => {}
        }
        self.new_session_filing.set(None);
        self.new_armed_command.borrow_mut().take();
        self.new_armed_mentions.borrow_mut().clear();

        // Keep or seed the placeholder turn through the handover so the
        // transcript never blanks or remounts while the first message is sent.
        let pending_title = draft
            .title
            .clone()
            .or_else(|| (!draft.text.trim().is_empty()).then(|| draft.text.trim().to_owned()))
            .unwrap_or_else(|| copy::text("New session", "新建会话", "新增工作階段").to_owned());
        let has_matching_pending = self
            .pending_turn
            .get_untracked()
            .is_some_and(|pending| pending.session_id == session.id.as_str());
        if has_matching_pending {
            self.pending_turn.update(|pending| {
                if let Some(pending) = pending.as_mut() {
                    pending.session_id = session.id.as_str().to_owned();
                    pending.agent_id = session.agent_id.as_str().to_owned();
                }
            });
        } else if has_prompt {
            let token = self.next_pending_turn_token();
            self.pending_turn.set(Some(PendingTurn {
                token,
                session_id: session.id.as_str().to_owned(),
                text: draft.text.clone(),
                attachments: draft.attachments.clone(),
                title: pending_title.clone(),
                agent_id: session.agent_id.as_str().to_owned(),
                baseline_sequence: None,
                previous_state: None,
                started_at_ms: unix_timestamp_ms(),
            }));
        }

        // Update the drawer/header summary in place, keeping the reader's prompt
        // title until the runtime generates one and keeping the row running while
        // the first turn is still being dispatched.
        let mut row = self
            .workspace_records
            .with(|workspaces| summary(&session, workspaces));
        if is_placeholder_session_title(&session) && !pending_title.trim().is_empty() {
            row.title = pending_title;
        }
        if has_prompt {
            row.state = SessionState::Running;
        }
        self.sessions.update(|sessions| {
            if let Some(existing) = sessions.iter_mut().find(|existing| existing.id == row.id) {
                *existing = row;
            } else {
                sessions.insert(0, row);
            }
        });

        // If `begin_pending_turn` already opened this exact session id, stay in
        // place: calling `open()` here would clear `timeline` and `runtime_summary`
        // and fire a racing empty `reload()`, causing a visible flash/jump.
        if already_active {
            self.conversation.set(ConversationState::Ready);
            if self.runtime_summary.get_untracked().is_none()
                && let Some(selection) = selection.as_ref()
            {
                let options = self.new_runtime_options.borrow().clone();
                self.rebuild_runtime_summary(selection, &options);
            }
            self.refresh_runtime(&session.id);
            self.refresh();
            self.publish();
        } else {
            self.open_local_session(session.id.as_str());
            if let Some(selection) = selection.as_ref() {
                let options = self.new_runtime_options.borrow().clone();
                self.rebuild_runtime_summary(selection, &options);
            }
            self.refresh_runtime(&session.id);
            self.refresh();
            if !has_prompt {
                self.reload(&session.id);
            }
        }
        if let Some(command) = draft.command {
            let fallback = Some((draft.text.clone(), draft.attachments.clone()));
            self.execute_command_with_fallback(
                command,
                draft.text,
                draft.attachments,
                false,
                fallback,
            );
        } else if !draft.text.is_empty() || !draft.attachments.is_empty() {
            let fallback = Some((draft.text.clone(), draft.attachments.clone()));
            self.deliver_with_selection_and_fallback(
                draft.text,
                draft.attachments,
                draft.mentions,
                false,
                selection,
                fallback,
            );
        }
    }

    /// Takes the placeholder turn down once the runtime's own rows and state
    /// have taken over for this session.
    fn settle_pending_turn(&self) {
        let Some(pending) = self.pending_turn.get_untracked() else {
            return;
        };
        if self.active.get_untracked().as_deref() != Some(pending.session_id.as_str()) {
            return;
        }
        if !self.has_authoritative_turn_after(&pending.session_id, pending.baseline_sequence) {
            return;
        }
        let settled_state = self
            .session_states
            .borrow()
            .get(&pending.session_id)
            .copied()
            .is_some_and(|state| {
                matches!(
                    state,
                    AgentSessionState::Running
                        | AgentSessionState::Initializing
                        | AgentSessionState::NeedsInput
                        | AgentSessionState::Error
                        | AgentSessionState::Closed
                )
            });
        let has_response = self.has_response_after(&pending.session_id, pending.baseline_sequence);
        if settled_state || has_response {
            self.pending_turn.set(None);
        }
    }

    fn browse_project_dirs(&self, path: Option<String>) {
        if self.project_busy.get_untracked() {
            return;
        }
        self.project_busy.set(true);
        self.project_error.set(None);
        let service = self.clone();
        let workspaces = self.workspace_backend.clone();
        detach(async move {
            // A browse on a link that stopped answering never comes back, and
            // `project_busy` stays set: every folder in the picker then does
            // nothing, and the sheet sits on "Loading…" forever. The wait is
            // bounded so the reader is told and the picker takes presses again.
            // The bound is on the runtime's clock, around the fetch: awaiting
            // `timeout` in the engine thread's executor never fires, since that
            // executor has no timer.
            let fetched = crate::runtime::handle()
                .spawn(async move {
                    tokio::time::timeout(
                        BROWSE_TIMEOUT,
                        workspaces.browse_authority_directories(path),
                    )
                    .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            service.project_busy.set(false);
            match fetched {
                Ok(Ok(Ok(listing))) => {
                    service.project_dirs.set(
                        listing
                            .entries
                            .into_iter()
                            .map(|entry| DirectoryEntry {
                                name: entry.name,
                                path: entry.path,
                            })
                            .collect(),
                    );
                    service.project_dir_path.set(Some(listing.path));
                    service.project_dir_parent.set(listing.parent);
                    service.project_roots.set(listing.roots);
                }
                Ok(Ok(Err(error))) => service.project_error.set(Some(error_text(&error))),
                Ok(Err(_elapsed)) => service.project_error.set(Some(
                    copy::text(
                        "The folder did not arrive in time.",
                        "文件夹加载超时。",
                        "資料夾載入逾時。",
                    )
                    .into(),
                )),
                Err(error) => service.project_error.set(Some(
                    format!("browsing the directories did not finish: {error}").into(),
                )),
            }
        });
    }

    fn open_project(&self, path: &str) {
        if path.trim().is_empty() || self.project_busy.get_untracked() {
            return;
        }
        self.project_busy.set(true);
        self.project_error.set(None);
        let path = path.to_owned();
        let service = self.clone();
        let workspaces = self.workspace_backend.clone();
        detach(async move {
            // Same bound as the browse, and on the same clock: awaiting
            // `timeout` in the engine thread's executor never fires, so it
            // wraps the work inside the tokio task instead.
            let opened = crate::runtime::handle()
                .spawn(async move {
                    tokio::time::timeout(
                        BROWSE_TIMEOUT,
                        workspaces.open_workspace(MutationRequest::new(OpenWorkspaceRequest {
                            root_path: path,
                            mode: None,
                        })),
                    )
                    .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            service.project_busy.set(false);
            match opened {
                Ok(Ok(Ok(workspace))) => {
                    service.workspace_records.update(|spaces| {
                        if let Some(existing) = spaces
                            .iter_mut()
                            .find(|space| space.workspace.id == workspace.workspace.id)
                        {
                            *existing = workspace;
                        } else {
                            spaces.push(workspace);
                        }
                    });
                    service.project_browser_open.set(false);
                }
                Ok(Ok(Err(error))) => {
                    service.project_error.set(Some(error_text(&error)));
                }
                Ok(Err(_elapsed)) => {
                    service.project_error.set(Some(
                        copy::text(
                            "Opening the project did not finish in time.",
                            "打开项目超时。",
                            "開啟專案逾時。",
                        )
                        .into(),
                    ));
                }
                Err(error) => {
                    service.project_error.set(Some(
                        format!("opening the project did not finish: {error}").into(),
                    ));
                }
            }
        });
    }

    fn create_temporary_session(&self) {
        if self.new_creating.get() {
            return;
        }
        let Some(selection) = self.new_runtime_selection.borrow().clone() else {
            return;
        };
        let options = self.new_runtime_options.borrow().clone();
        self.remember_runtime_selection(&selection, &options);
        self.new_creating.set(true);
        self.refresh_new_busy();
        self.new_error.set(None);
        let mut draft = self.new_session_draft();
        draft.filing = None;
        let raw_new_prompt = self.new_prompt.get_untracked();
        let raw_new_attachments = self.new_attachments.get_untracked();
        let service = self.clone();
        let web = self.web.clone();
        let backend = self.backend.clone();
        let workspaces = self.workspace_backend.clone();
        detach(async move {
            let _disconnect_guard = web.acquire_disconnect_guard();
            let root = crate::runtime::handle()
                .spawn(async move { workspaces.ensure_temporary_session_root().await })
                .await;
            if !service.alive.get() {
                return;
            }
            let root = match root {
                Ok(Ok(root)) => root,
                Ok(Err(error)) => {
                    service.new_creating.set(false);
                    service.refresh_new_busy();
                    service.new_error.set(Some(error_text(&error)));
                    return;
                }
                Err(error) => {
                    service.new_creating.set(false);
                    service.refresh_new_busy();
                    service.new_error.set(Some(
                        format!("creating the temporary root did not finish: {error}").into(),
                    ));
                    return;
                }
            };
            let session_id = VibexSessionId::new();
            let idempotency_key = vibex_core::RequestId::new().into_string();
            let request = CreateAgentSessionRequest {
                runtime: selection.clone(),
                workspace_root: root,
                workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                title: draft.title.clone(),
                safety: None,
                session_id: Some(session_id.clone()),
                defer_runtime_materialization: draft.command.is_none(),
                tools: Default::default(),
            };
            let request_for_rpc = request.clone();
            let key_for_rpc = idempotency_key.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .create_session(
                            MutationRequest::new(request_for_rpc).with_idempotency_key(key_for_rpc),
                        )
                        .await
                })
                .await;
            if !service.alive.get() {
                return;
            }
            service.new_creating.set(false);
            service.refresh_new_busy();
            match result {
                Ok(Ok(session)) => {
                    service.finish_new_session(session, draft, Some(selection));
                }
                Ok(Err(error)) if is_unknown_mutation_error(&error) => {
                    service.queue_unknown_session_create(PendingUnknownSessionCreate {
                        session_id,
                        request,
                        idempotency_key,
                        draft,
                        selection,
                        raw_new_prompt,
                        raw_new_attachments,
                        pending_token: None,
                    });
                }
                Ok(Err(error)) => service.new_error.set(Some(error_text(&error))),
                Err(error) => service.new_error.set(Some(
                    format!("creating the session did not finish: {error}").into(),
                )),
            }
        });
    }

    fn is_terminal_session(&self, session_id: &str) -> bool {
        self.session_records
            .with_untracked(|records| {
                records
                    .iter()
                    .find(|session| session.id.as_str() == session_id)
                    .map(AgentSession::is_terminal)
            })
            .unwrap_or_else(|| {
                self.sessions.with_untracked(|sessions| {
                    sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.terminal)
                })
            })
    }

    fn update_session_snapshot(&self, session: &AgentSession) {
        self.session_states
            .borrow_mut()
            .insert(session.id.as_str().to_owned(), session.state);
        self.session_records.update(|records| {
            if let Some(existing) = records
                .iter_mut()
                .find(|existing| existing.id == session.id)
            {
                *existing = session.clone();
            } else {
                records.insert(0, session.clone());
            }
        });
        let row = self
            .workspace_records
            .with_untracked(|workspaces| summary(session, workspaces));
        self.sessions.update(|sessions| {
            if let Some(existing) = sessions.iter_mut().find(|existing| existing.id == row.id) {
                *existing = row;
            } else {
                sessions.insert(0, row);
            }
        });
    }

    /// Loads the authoritative session snapshot and attaches the main-screen
    /// native terminal Agent PTY (or shows its stopped/restart state).
    fn open_session_terminal(&self, session_id: &VibexSessionId) {
        self.stop_session_terminal_tasks();
        *self.session_terminal_session_id.borrow_mut() = Some(session_id.as_str().to_owned());
        self.session_terminal_busy.set(true);
        self.session_terminal_error.set(None);
        self.session_terminal_stopped.set(None);
        self.session_terminal_restarting.set(false);
        self.session_terminal_id.set(None);
        let initial_title = self
            .session_records
            .with_untracked(|records| {
                records
                    .iter()
                    .find(|session| session.id == *session_id)
                    .map(|session| session.title.clone())
            })
            .or_else(|| {
                self.sessions.with_untracked(|sessions| {
                    sessions
                        .iter()
                        .find(|session| session.id == session_id.as_str())
                        .map(|session| session.title.clone())
                })
            })
            .unwrap_or_else(|| copy::text("Terminal", "终端", "終端").to_owned());
        self.session_terminal_title.set(Some(initial_title.into()));
        let generation = self.session_terminal_generation.get();
        let target_id = session_id.clone();
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let fetch_id = target_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move { backend.open_session(fetch_id).await })
                .await;
            if !service.alive.get()
                || service.session_terminal_generation.get() != generation
                || service.active.get_untracked().as_deref() != Some(target_id.as_str())
            {
                return;
            }
            service.session_terminal_busy.set(false);
            match result {
                Ok(Ok(session)) => {
                    service.update_session_snapshot(&session);
                    service.apply_session_terminal_snapshot(&session);
                }
                Ok(Err(error)) => {
                    service.session_terminal_error.set(Some(error_text(&error)));
                }
                Err(error) => {
                    service.session_terminal_error.set(Some(
                        format!("the session terminal did not open: {error}").into(),
                    ));
                }
            }
        });
    }

    fn apply_session_terminal_snapshot(&self, session: &AgentSession) {
        if !session.is_terminal()
            || self.active.get_untracked().as_deref() != Some(session.id.as_str())
        {
            return;
        }
        *self.session_terminal_session_id.borrow_mut() = Some(session.id.as_str().to_owned());
        if self.session_terminal_title.with_untracked(Option::is_none) {
            self.session_terminal_title
                .set(Some(session.title.clone().into()));
        }
        match session.state {
            AgentSessionState::Closed => {
                self.set_session_terminal_stopped(TerminalSessionStopped::Exited, None);
            }
            AgentSessionState::Error => {
                self.set_session_terminal_stopped(TerminalSessionStopped::Failed, None);
            }
            _ => {
                let terminal_id = session
                    .terminal
                    .as_ref()
                    .and_then(|facts| facts.terminal_id.clone());
                if let Some(terminal_id) = terminal_id {
                    self.session_terminal_stopped.set(None);
                    self.session_terminal_restarting.set(false);
                    let already_attached = self.session_terminal_id.get_untracked().as_deref()
                        == Some(terminal_id.as_str())
                        && self.session_terminal_error.with_untracked(Option::is_none)
                        && self.session_terminal_stream.borrow().is_some();
                    if !already_attached {
                        self.attach_session_terminal(
                            session.id.clone(),
                            terminal_id,
                            session.title.clone(),
                        );
                    }
                } else {
                    self.set_session_terminal_stopped(TerminalSessionStopped::NotRunning, None);
                }
            }
        }
    }

    fn set_session_terminal_stopped(
        &self,
        reason: TerminalSessionStopped,
        detail: Option<SharedString>,
    ) {
        self.stop_session_terminal_tasks();
        self.session_terminal_busy.set(false);
        self.session_terminal_restarting.set(false);
        self.session_terminal_id.set(None);
        self.session_terminal_error.set(detail);
        self.session_terminal_stopped.set(Some(reason));
    }

    /// Attaches the main-screen session terminal to its Agent PTY stream.
    fn attach_session_terminal(&self, session_id: VibexSessionId, id: TerminalId, title: String) {
        self.stop_session_terminal_tasks();
        let generation = self.session_terminal_generation.get();
        self.reset_session_terminal_output();
        *self.session_terminal_session_id.borrow_mut() = Some(session_id.as_str().to_owned());
        self.session_terminal_id.set(Some(id.as_str().to_owned()));
        self.session_terminal_title.set(Some(title.into()));
        self.session_terminal_error.set(None);
        self.session_terminal_stopped.set(None);
        self.session_terminal_restarting.set(false);
        self.session_terminal_busy.set(false);
        let service = self.clone();
        let backend = self.terminal_backend.clone();
        let stream_id = id.clone();
        let (output, mut receive) = mpsc::channel(32);
        let stream =
            spawn_terminal_stream(move || backend.subscribe_terminal(stream_id, 1), output);
        self.session_terminal_stream
            .replace(Some(stream.abort_handle()));
        let (sender, mut commands) = mpsc::channel(128);
        let backend = self.terminal_backend.clone();
        let writer_id = id.clone();
        let (errors, mut command_errors) = mpsc::channel(8);
        let writer = crate::runtime::handle().spawn(async move {
            while let Some(command) = commands.recv().await {
                let result = match command {
                    TerminalCommand::Input(data) => {
                        backend
                            .write_terminal(MutationRequest::new(TerminalWriteRequest {
                                terminal_id: writer_id.clone(),
                                data,
                            }))
                            .await
                    }
                    TerminalCommand::Resize(cols, rows) => backend
                        .resize_terminal(MutationRequest::new(TerminalResizeRequest {
                            terminal_id: writer_id.clone(),
                            cols,
                            rows,
                        }))
                        .await
                        .map(|_| ()),
                };
                if let Err(error) = result
                    && errors.send(error).await.is_err()
                {
                    break;
                }
            }
        });
        self.session_terminal_writer
            .replace(Some(writer.abort_handle()));
        self.session_terminal_tx.replace(Some(sender));
        if let Some((cols, rows)) = self.session_terminal_size.get() {
            self.queue_session_terminal_command(TerminalCommand::Resize(cols, rows));
        }
        detach({
            let service = self.clone();
            let session_id = session_id.clone();
            let id = id.clone();
            async move {
                while let Some(error) = command_errors.recv().await {
                    if !service.alive.get()
                        || service.session_terminal_generation.get() != generation
                    {
                        break;
                    }
                    if error.code == "terminal_not_found" {
                        service.handle_session_terminal_missing(
                            session_id.clone(),
                            id.clone(),
                            generation,
                            true,
                        );
                        break;
                    }
                    service.session_terminal_error.set(Some(error_text(&error)));
                }
            }
        });
        detach(async move {
            while let Some(batch) = receive.recv().await {
                if !service.alive.get() || service.session_terminal_generation.get() != generation {
                    return;
                }
                while service.session_terminal_ref.api::<TerminalApi>().is_none() {
                    timer(Duration::from_millis(16)).await;
                    if !service.alive.get()
                        || service.session_terminal_generation.get() != generation
                    {
                        return;
                    }
                }
                if batch.reset_required {
                    service.reset_session_terminal_output();
                }
                for frame in batch.frames {
                    service.write_session_terminal_output(&frame.bytes);
                }
                service
                    .session_terminal_output_revision
                    .update(|revision| *revision = revision.wrapping_add(1));
            }
            let result = stream.await;
            if service.alive.get() && service.session_terminal_generation.get() == generation {
                match result {
                    Ok(Err(error)) if error.code == "terminal_not_found" => {
                        service.handle_session_terminal_missing(session_id, id, generation, true);
                    }
                    Ok(Ok(())) => {
                        service.handle_session_terminal_missing(session_id, id, generation, false);
                    }
                    Ok(Err(error)) => {
                        service.session_terminal_error.set(Some(error_text(&error)));
                    }
                    Err(error) => {
                        service.session_terminal_error.set(Some(
                            format!("reading the terminal did not finish: {error}").into(),
                        ));
                    }
                }
            }
        });
    }

    /// Reconciles a missing or ended session PTY against the authoritative
    /// session record so a stale `terminal_id` never strands a raw
    /// `terminal_not_found` error.
    fn handle_session_terminal_missing(
        &self,
        session_id: VibexSessionId,
        failed_terminal_id: TerminalId,
        generation: u64,
        missing_pty: bool,
    ) {
        if !self.alive.get()
            || self.session_terminal_generation.get() != generation
            || self.active.get_untracked().as_deref() != Some(session_id.as_str())
        {
            return;
        }
        self.stop_session_terminal_tasks();
        let next_generation = self.session_terminal_generation.get();
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let fetch_id = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move { backend.open_session(fetch_id).await })
                .await;
            if !service.alive.get()
                || service.session_terminal_generation.get() != next_generation
                || service.active.get_untracked().as_deref() != Some(session_id.as_str())
            {
                return;
            }
            match result {
                Ok(Ok(session)) => {
                    service.update_session_snapshot(&session);
                    match session.state {
                        AgentSessionState::Closed => {
                            service
                                .set_session_terminal_stopped(TerminalSessionStopped::Exited, None);
                        }
                        AgentSessionState::Error => {
                            service
                                .set_session_terminal_stopped(TerminalSessionStopped::Failed, None);
                        }
                        _ => {
                            let latest_id = session
                                .terminal
                                .as_ref()
                                .and_then(|facts| facts.terminal_id.clone());
                            match latest_id {
                                Some(new_id) if new_id != failed_terminal_id => {
                                    service.attach_session_terminal(
                                        session.id,
                                        new_id,
                                        session.title,
                                    );
                                }
                                Some(_) if missing_pty => {
                                    service.set_session_terminal_stopped(
                                        TerminalSessionStopped::NotRunning,
                                        None,
                                    );
                                }
                                Some(_) => {
                                    service.session_terminal_error.set(Some(
                                        copy::text(
                                            "Terminal disconnected",
                                            "终端连接已断开",
                                            "終端機已中斷連線",
                                        )
                                        .into(),
                                    ));
                                }
                                None => {
                                    service.set_session_terminal_stopped(
                                        TerminalSessionStopped::NotRunning,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                }
                Ok(Err(error)) => {
                    if missing_pty {
                        service.set_session_terminal_stopped(
                            TerminalSessionStopped::NotRunning,
                            Some(error_text(&error)),
                        );
                    } else {
                        service.session_terminal_error.set(Some(error_text(&error)));
                    }
                }
                Err(error) => {
                    let message: SharedString =
                        format!("checking the terminal session did not finish: {error}").into();
                    if missing_pty {
                        service.set_session_terminal_stopped(
                            TerminalSessionStopped::NotRunning,
                            Some(message),
                        );
                    } else {
                        service.session_terminal_error.set(Some(message));
                    }
                }
            }
        });
    }

    fn restart_session_terminal(&self) {
        if self.session_terminal_restarting.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        let Ok(session_id) = VibexSessionId::parse(active.as_str()) else {
            return;
        };
        self.session_terminal_restarting.set(true);
        self.session_terminal_error.set(None);
        let generation = self.session_terminal_generation.get();
        let service = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let target_id = session_id.clone();
            let result = crate::runtime::handle()
                .spawn(async move { backend.restart_terminal_session(target_id).await })
                .await;
            if !service.alive.get()
                || service.session_terminal_generation.get() != generation
                || service.active.get_untracked().as_deref() != Some(session_id.as_str())
            {
                return;
            }
            service.session_terminal_restarting.set(false);
            match result {
                Ok(Ok(session)) => {
                    service.update_session_snapshot(&session);
                    service.apply_session_terminal_snapshot(&session);
                }
                Ok(Err(error)) => {
                    service.session_terminal_error.set(Some(error_text(&error)));
                }
                Err(error) => {
                    service.session_terminal_error.set(Some(
                        format!("restarting the terminal session did not finish: {error}").into(),
                    ));
                }
            }
        });
    }

    fn retry_session_terminal(&self) {
        let Some(active) = self.active.get_untracked() else {
            return;
        };
        if let Ok(session_id) = VibexSessionId::parse(active.as_str()) {
            self.open_session_terminal(&session_id);
        }
    }

    fn reset_session_terminal(&self) {
        self.stop_session_terminal_tasks();
        self.session_terminal_session_id.replace(None);
        self.session_terminal_id.set(None);
        self.session_terminal_title.set(None);
        self.session_terminal_error.set(None);
        self.session_terminal_busy.set(false);
        self.session_terminal_stopped.set(None);
        self.session_terminal_restarting.set(false);
        self.reset_session_terminal_output();
    }

    fn stop_session_terminal_tasks(&self) {
        self.session_terminal_generation
            .set(self.session_terminal_generation.get().wrapping_add(1));
        self.session_terminal_tx.take();
        for task in [&self.session_terminal_stream, &self.session_terminal_writer] {
            if let Some(task) = task.take() {
                task.abort();
            }
        }
    }

    fn session_terminal_input(&self, data: &str) {
        if !data.is_empty() {
            self.queue_session_terminal_command(TerminalCommand::Input(data.to_owned()));
        }
    }

    fn queue_session_terminal_command(&self, command: TerminalCommand) {
        if let Some(sender) = self.session_terminal_tx.borrow().as_ref()
            && sender.try_send(command).is_err()
        {
            self.session_terminal_error.set(Some(
                copy::text("Terminal input is busy", "终端输入繁忙", "終端機輸入忙碌").into(),
            ));
        }
    }

    fn write_session_terminal_output(&self, bytes: &[u8]) {
        if let Some(api) = self.session_terminal_ref.api::<TerminalApi>() {
            api.write_bytes(bytes);
        }
    }

    fn reset_session_terminal_output(&self) {
        if let Some(api) = self.session_terminal_ref.api::<TerminalApi>() {
            api.reset();
        }
        self.session_terminal_output_revision
            .update(|revision| *revision = revision.wrapping_add(1));
    }

    fn session_terminal_resize(&self, cols: u32, rows: u32) {
        if cols <= 1 || rows <= 1 {
            return;
        }
        let size = (
            cols.min(u32::from(u16::MAX)) as u16,
            rows.min(u32::from(u16::MAX)) as u16,
        );
        if self.session_terminal_size.replace(Some(size)) != Some(size) {
            self.queue_session_terminal_command(TerminalCommand::Resize(size.0, size.1));
        }
    }

    /// Opens the workspace's independent terminal tab on the workbench.
    fn open_terminal(&self) {
        if self.terminal_open.get_untracked() {
            return;
        }
        let Some(active) = self.active.get_untracked() else {
            self.fail_text(copy::text(
                "Open a session first; its workspace owns the terminal.",
                "请先打开一个会话，终端属于它的工作区。",
                "請先開啟一個工作階段，終端屬於它的工作區。",
            ));
            return;
        };
        let Ok(active_id) = VibexSessionId::parse(active.as_str()) else {
            return;
        };
        self.terminal_open.set(true);
        self.terminal_busy.set(true);
        self.terminal_error.set(None);
        self.terminal_title
            .set(Some(copy::text("Terminal", "终端", "終端").into()));
        let service = self.clone();
        let backend = self.backend.clone();
        let terminal_backend = self.terminal_backend.clone();
        let opening = terminal_backend.clone();
        let generation = self.terminal_generation.get();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move {
                    let session = backend.open_session(active_id).await?;
                    let terminals = opening.list_terminals(session.workspace_id.clone()).await?;
                    Ok::<_, BackendError>((session, terminals))
                })
                .await;
            if !service.alive.get() || service.terminal_generation.get() != generation {
                return;
            }
            service.terminal_busy.set(false);
            let (session, terminals) = match result {
                Ok(Ok(opened)) => opened,
                Ok(Err(error)) => {
                    service.terminal_error.set(Some(error_text(&error)));
                    return;
                }
                Err(error) => {
                    service
                        .terminal_error
                        .set(Some(format!("the terminal did not open: {error}").into()));
                    return;
                }
            };
            service.set_terminal_choices(&terminals);
            // Coming back to the terminal surface returns to the shell that is
            // already open. Opening it must not start another one: that is
            // what left a workspace with a tab strip of identical shells.
            let reopen = service.terminal_id.get_untracked().and_then(|open| {
                terminals
                    .iter()
                    .find(|terminal| {
                        terminal.id.as_str() == open && terminal.status == TerminalStatus::Running
                    })
                    .cloned()
            });
            // Otherwise the newest live shell: the list is in creation order,
            // so the last running one is the one used most recently.
            let terminal = reopen.or_else(|| {
                terminals
                    .iter()
                    .rev()
                    .find(|terminal| terminal.status == TerminalStatus::Running)
                    .cloned()
            });
            if let Some(terminal) = terminal {
                service.attach_terminal(terminal.id, terminal.title);
                return;
            }
            let workspace = session.workspace_id;
            let (cols, rows) = service.terminal_size.get();
            service.terminal_busy.set(true);
            let created = crate::runtime::handle()
                .spawn(async move {
                    terminal_backend
                        .create_terminal(MutationRequest::new(TerminalCreateRequest {
                            workspace_id: workspace,
                            title: None,
                            shell: None,
                            cwd: None,
                            rows,
                            cols,
                        }))
                        .await
                })
                .await;
            if !service.alive.get() || service.terminal_generation.get() != generation {
                return;
            }
            service.terminal_busy.set(false);
            match created {
                Ok(Ok(terminal)) => {
                    service
                        .terminal_choices
                        .update(|choices| push_terminal_choice(choices, &terminal));
                    service.attach_terminal(terminal.id, terminal.title);
                }
                Ok(Err(error)) => service.terminal_error.set(Some(error_text(&error))),
                Err(error) => service.terminal_error.set(Some(
                    format!("creating the terminal did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Shows a terminal's current screen and follows it.
    fn attach_terminal(&self, id: TerminalId, title: String) {
        self.stop_terminal_tasks();
        let generation = self.terminal_generation.get();
        self.reset_terminal_output();
        self.terminal_id.set(Some(id.as_str().to_owned()));
        self.terminal_title.set(Some(title.into()));
        self.terminal_error.set(None);
        self.terminal_busy.set(false);
        let service = self.clone();
        let backend = self.terminal_backend.clone();
        let stream_id = id.clone();
        let (output, mut receive) = mpsc::channel(32);
        let stream =
            spawn_terminal_stream(move || backend.subscribe_terminal(stream_id, 1), output);
        self.terminal_stream.replace(Some(stream.abort_handle()));
        let (sender, mut commands) = mpsc::channel(128);
        let backend = self.terminal_backend.clone();
        let (errors, mut command_errors) = mpsc::channel(8);
        let writer = crate::runtime::handle().spawn(async move {
            while let Some(command) = commands.recv().await {
                let result = match command {
                    TerminalCommand::Input(data) => {
                        backend
                            .write_terminal(MutationRequest::new(TerminalWriteRequest {
                                terminal_id: id.clone(),
                                data,
                            }))
                            .await
                    }
                    TerminalCommand::Resize(cols, rows) => backend
                        .resize_terminal(MutationRequest::new(TerminalResizeRequest {
                            terminal_id: id.clone(),
                            cols,
                            rows,
                        }))
                        .await
                        .map(|_| ()),
                };
                if let Err(error) = result
                    && errors.send(error).await.is_err()
                {
                    break;
                }
            }
        });
        self.terminal_writer.replace(Some(writer.abort_handle()));
        self.terminal_tx.replace(Some(sender));
        let (cols, rows) = self.terminal_size.get();
        self.queue_terminal_command(TerminalCommand::Resize(cols, rows));
        detach({
            let service = self.clone();
            async move {
                while let Some(error) = command_errors.recv().await {
                    if !service.alive.get() || service.terminal_generation.get() != generation {
                        break;
                    }
                    service.terminal_error.set(Some(error_text(&error)));
                }
            }
        });
        detach(async move {
            while let Some(batch) = receive.recv().await {
                if !service.alive.get() || service.terminal_generation.get() != generation {
                    return;
                }
                while service.terminal_ref.api::<TerminalApi>().is_none() {
                    timer(Duration::from_millis(16)).await;
                    if !service.alive.get() || service.terminal_generation.get() != generation {
                        return;
                    }
                }
                if batch.reset_required {
                    service.reset_terminal_output();
                }
                for frame in batch.frames {
                    service.write_terminal_output(&frame.bytes);
                }
                service
                    .terminal_output_revision
                    .update(|revision| *revision = revision.wrapping_add(1));
            }
            let result = stream.await;
            if service.alive.get() && service.terminal_generation.get() == generation {
                service.terminal_error.set(Some(match result {
                    Ok(Err(error)) => error_text(&error),
                    Err(error) => format!("reading the terminal did not finish: {error}").into(),
                    Ok(Ok(())) => copy::text(
                        "Terminal disconnected",
                        "终端连接已断开",
                        "終端機已中斷連線",
                    )
                    .into(),
                }));
            }
        });
    }

    /// Starts another terminal in the workspace and shows it.
    fn new_terminal(&self) {
        if self.terminal_busy.get_untracked() {
            return;
        }
        self.terminal_busy.set(true);
        let generation = self.terminal_generation.get();
        let (cols, rows) = self.terminal_size.get();
        let service = self.clone();
        let terminal_backend = self.terminal_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                if service.alive.get() && service.terminal_generation.get() == generation {
                    service.terminal_busy.set(false);
                }
                return;
            };
            let created = crate::runtime::handle()
                .spawn(async move {
                    terminal_backend
                        .create_terminal(MutationRequest::new(TerminalCreateRequest {
                            workspace_id: workspace,
                            title: None,
                            shell: None,
                            cwd: None,
                            rows,
                            cols,
                        }))
                        .await
                })
                .await;
            if !service.alive.get() || service.terminal_generation.get() != generation {
                return;
            }
            service.terminal_busy.set(false);
            match created {
                Ok(Ok(terminal)) => {
                    service
                        .terminal_choices
                        .update(|choices| push_terminal_choice(choices, &terminal));
                    service.attach_terminal(terminal.id, terminal.title);
                }
                Ok(Err(error)) => service.terminal_error.set(Some(error_text(&error))),
                Err(error) => service.terminal_error.set(Some(
                    format!("creating the terminal did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Shows another of the workspace's terminals.
    fn select_terminal(&self, id: &str) {
        if self.terminal_busy.get_untracked()
            || self.terminal_id.get_untracked().as_deref() == Some(id)
                && self.terminal_error.with(Option::is_none)
        {
            return;
        }
        let Ok(id) = TerminalId::parse(id) else {
            return;
        };
        let title = self
            .terminal_choices
            .with(|choices| {
                choices
                    .iter()
                    .find(|choice| choice.id == id.as_str())
                    .map(|choice| choice.title.clone())
            })
            .unwrap_or_else(|| copy::text("Terminal", "终端", "終端").to_owned());
        self.attach_terminal(id, title);
    }

    fn retry_terminal(&self) {
        if let Some(id) = self.terminal_id.get_untracked() {
            if let Ok(id) = TerminalId::parse(id) {
                let title = self.terminal_title.get_untracked().unwrap_or_default();
                self.attach_terminal(id, title.to_string());
            }
        } else {
            self.close_terminal();
            self.open_terminal();
        }
    }

    fn kill_terminal(&self, id: &str) {
        if self.terminal_busy.get_untracked() {
            return;
        }
        let Ok(id) = TerminalId::parse(id) else {
            return;
        };
        self.terminal_busy.set(true);
        let generation = self.terminal_generation.get();
        let service = self.clone();
        let backend = self.terminal_backend.clone();
        // Run detached from the confirmation card's reactive owner: confirming
        // closes the card immediately (`confirm.set(None)`), which disposes its
        // owner on the next flush and would cancel an owner-scoped `spawn`
        // before `close_terminal` finishes — leaving `terminal_busy` stuck true.
        detach(async move {
            let target = id.clone();
            let result = crate::runtime::handle()
                .spawn(async move { backend.close_terminal(MutationRequest::new(target)).await })
                .await;
            if !service.alive.get() || service.terminal_generation.get() != generation {
                return;
            }
            service.terminal_busy.set(false);
            match result {
                Ok(Ok(_)) => service.retire_terminal(&id),
                Ok(Err(error)) if error.code == "terminal_not_found" => {
                    // The PTY is already gone on the runtime; drop the stale tab
                    // instead of stranding it in the strip.
                    service.retire_terminal(&id);
                }
                Ok(Err(error)) => service.terminal_error.set(Some(error_text(&error))),
                Err(error) => service.terminal_error.set(Some(
                    format!("closing the terminal did not finish: {error}").into(),
                )),
            }
        });
    }

    fn retire_terminal(&self, id: &TerminalId) {
        self.terminal_choices
            .update(|choices| choices.retain(|choice| choice.id != id.as_str()));
        if self.terminal_id.get_untracked().as_deref() == Some(id.as_str()) {
            self.stop_terminal_tasks();
            self.terminal_id.set(None);
            self.terminal_title.set(None);
            self.terminal_error.set(None);
            self.reset_terminal_output();
            if let Some(next) = self.terminal_choices.with(|choices| {
                choices
                    .iter()
                    .rev()
                    .find(|choice| choice.status == "running")
                    .map(|choice| choice.id.clone())
            }) {
                self.select_terminal(&next);
            }
        }
    }

    /// Replaces the terminal list from a backend listing.
    fn set_terminal_choices(&self, terminals: &[vibex_core::TerminalSession]) {
        let choices = terminals.iter().map(terminal_choice).collect::<Vec<_>>();
        self.terminal_choices.set(choices);
    }

    /// Closes the terminal surface; the PTY keeps running on the runtime.
    fn close_terminal(&self) {
        self.stop_terminal_tasks();
        self.terminal_open.set(false);
        self.terminal_busy.set(false);
        self.terminal_id.set(None);
    }

    fn stop_terminal_tasks(&self) {
        self.terminal_generation
            .set(self.terminal_generation.get().wrapping_add(1));
        self.terminal_tx.take();
        for task in [&self.terminal_stream, &self.terminal_writer] {
            if let Some(task) = task.take() {
                task.abort();
            }
        }
    }

    /// Sends what the person typed to the PTY.
    fn terminal_input(&self, data: &str) {
        if !data.is_empty() {
            self.queue_terminal_command(TerminalCommand::Input(data.to_owned()));
        }
    }

    fn queue_terminal_command(&self, command: TerminalCommand) {
        if let Some(sender) = self.terminal_tx.borrow().as_ref()
            && sender.try_send(command).is_err()
        {
            self.terminal_error.set(Some(
                copy::text("Terminal input is busy", "终端输入繁忙", "終端機輸入忙碌").into(),
            ));
        }
    }

    /// Feeds a frame to the emulator as the bytes the program wrote.
    ///
    /// The emulator parses bytes itself (`vte`), so decoding to a `String`
    /// first is both lossy and wrong: a character split across two frames, or
    /// a sequence the terminal's encoding does not spell in UTF-8, becomes a
    /// replacement mark. Handing over the bytes lets the parser see exactly
    /// what the PTY produced.
    fn write_terminal_output(&self, bytes: &[u8]) {
        if let Some(api) = self.terminal_ref.api::<TerminalApi>() {
            api.write_bytes(bytes);
        }
    }

    fn reset_terminal_output(&self) {
        if let Some(api) = self.terminal_ref.api::<TerminalApi>() {
            api.reset();
        }
        self.terminal_output_revision
            .update(|revision| *revision = revision.wrapping_add(1));
    }

    /// Tells the runtime the grid's new size.
    ///
    /// The terminal grid already ignores hidden `0x0` layout bounds, so any
    /// resize reaching here carries a real viewport dimension. Always record
    /// it — even if it arrives on the first layout frame before
    /// `terminal_visible` flips — so the initial PTY attach/create uses the
    /// phone's actual column count instead of the `80x24` fallback.
    fn terminal_resize(&self, cols: u32, rows: u32) {
        if cols <= 1 || rows <= 1 {
            return;
        }
        let size = (
            cols.min(u32::from(u16::MAX)) as u16,
            rows.min(u32::from(u16::MAX)) as u16,
        );
        if self.terminal_size.replace(size) != size {
            self.queue_terminal_command(TerminalCommand::Resize(size.0, size.1));
        }
    }

    fn open_files(&self) {
        if self.files_open.get_untracked() {
            return;
        }
        self.files_open.set(true);
        self.files_preview.set(None);
        self.files_error.set(None);
        let root_loaded = self.file_tree.borrow().load_state("") == FileTreeLoadState::Loaded;
        if !root_loaded || self.files_tree_stale.get() {
            self.load_tree(String::new());
        }
    }

    fn force_refresh_files(&self) {
        let ws = self.files_workspace.borrow().clone();
        self.invalidate_file_caches(ws.as_ref());
        self.load_tree(String::new());
    }

    fn search_files(&self, query: &str, options: SearchOptions) {
        let run = self.file_search_run.get().wrapping_add(1);
        self.file_search_run.set(run);
        let query = query.trim().to_owned();
        self.files_error.set(None);
        self.files_searching.set(!query.is_empty());
        self.files_search.set(Vec::new());
        if query.is_empty() {
            return;
        }
        let service = self.clone();
        let file_backend = self.file_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            timer(Duration::from_millis(180)).await;
            if service.file_search_run.get() != run {
                return;
            }
            let Some(workspace) = service.workspace(&agent).await else {
                if service.file_search_run.get() == run {
                    service.files_searching.set(false);
                }
                return;
            };
            let result = crate::runtime::handle()
                .spawn(async move {
                    file_backend
                        .search_files(FileSearchRequest {
                            workspace_id: workspace,
                            query,
                            include_content: options.contents,
                            case_sensitive: options.case_sensitive,
                            whole_word: options.whole_word,
                            regex: options.regex,
                            include_ignored: false,
                            path_prefix: None,
                            include_globs: Vec::new(),
                            exclude_globs: Vec::new(),
                            fuzzy: false,
                            limit: Some(50),
                        })
                        .await
                })
                .await;
            if !service.alive.get() || service.file_search_run.get() != run {
                return;
            }
            service.files_searching.set(false);
            match result {
                Ok(Ok(results)) => service.files_search.set(
                    results
                        .into_iter()
                        .map(|result| FileSearchRow {
                            path: result.path,
                            name: result.name,
                            line: result.line,
                            snippet: result.snippet.unwrap_or_default(),
                        })
                        .collect(),
                ),
                Ok(Err(error)) => service.files_error.set(Some(error_text(&error))),
                Err(error) => service.files_error.set(Some(
                    format!("searching the files did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Opens or closes the directory a row of the file tree stands for.
    ///
    /// A row can stand for several directories at once: the tree compacts a
    /// chain of single-child directories into one row (`src/main/java`), and
    /// toggling only the last of them left the outer ones closed, so the
    /// second folder of a nested pair never opened and its spinner never
    /// cleared. The chain is read from the tree and every directory in it is
    /// opened or closed together, exactly as the desktop does.
    fn toggle_directory(&self, path: &str) {
        let loads = {
            let mut tree = self.file_tree.borrow_mut();
            let chain = tree
                .all_visible_rows()
                .iter()
                .find(|row| row.path == path)
                .map(|row| row.path_chain.clone())
                .unwrap_or_else(|| vec![path.to_owned()]);
            let expanding = !tree.chain_is_expanded(&chain);
            if !tree.set_chain_expanded(&chain, expanding) {
                return;
            }
            if !expanding {
                Vec::new()
            } else {
                // Every directory the row just opened may hold children that
                // were never read, not only the deepest one.
                chain
                    .into_iter()
                    .filter(|path| {
                        !path.is_empty()
                            && !matches!(
                                tree.load_state(path),
                                FileTreeLoadState::Loaded | FileTreeLoadState::Loading
                            )
                    })
                    .collect::<Vec<_>>()
            }
        };
        self.publish_file_tree();
        for path in loads {
            self.load_tree(path);
        }
    }

    /// Opens every folder the tree shows, or closes them all.
    ///
    /// The button used to restore an empty navigation state, which only ever
    /// collapsed: pressing it a second time did nothing, and there was no way
    /// to open the whole tree at once. It now flips between the two, and every
    /// folder it opens is read if it was never loaded; folders that only
    /// appear once their parent is read are opened as each read lands.
    fn toggle_all_folders(&self) {
        let (expanding, loads) = {
            let mut tree = self.file_tree.borrow_mut();
            let chains = tree
                .all_visible_rows()
                .iter()
                .filter(|row| {
                    row.kind == vibex_core::FileEntryKind::Directory && !row.path.is_empty()
                })
                .map(|row| {
                    if row.path_chain.is_empty() {
                        vec![row.path.clone()]
                    } else {
                        row.path_chain.clone()
                    }
                })
                .collect::<Vec<_>>();
            if chains.is_empty() {
                return;
            }
            let all_open = chains.iter().all(|chain| tree.chain_is_expanded(chain));
            if all_open {
                tree.restore_navigation_state([], None);
                (false, Vec::new())
            } else {
                let directories = chains
                    .into_iter()
                    .flatten()
                    .filter(|path| !path.is_empty())
                    .collect::<Vec<_>>();
                tree.restore_navigation_state(directories.clone(), None);
                let loads = directories
                    .into_iter()
                    .filter(|path| {
                        !matches!(
                            tree.load_state(path),
                            FileTreeLoadState::Loaded | FileTreeLoadState::Loading
                        )
                    })
                    .collect::<Vec<_>>();
                (true, loads)
            }
        };
        self.expanding_all.set(expanding);
        self.publish_file_tree();
        for path in loads {
            self.load_tree(path);
        }
    }

    /// Opens the folders that a finished read just revealed, when the reader
    /// asked for the whole tree to be open.
    fn continue_expand_all(&self) {
        if !self.expanding_all.get() {
            return;
        }
        let loads = {
            let mut tree = self.file_tree.borrow_mut();
            let directories = tree
                .all_visible_rows()
                .iter()
                .filter(|row| {
                    row.kind == vibex_core::FileEntryKind::Directory
                        && !row.path.is_empty()
                        && !tree.chain_is_expanded(&row.path_chain)
                })
                .flat_map(|row| {
                    if row.path_chain.is_empty() {
                        vec![row.path.clone()]
                    } else {
                        row.path_chain.clone()
                    }
                })
                .filter(|path| !path.is_empty())
                .collect::<Vec<_>>();
            if directories.is_empty() {
                return;
            }
            let mut expanded = tree.expanded_directory_paths();
            expanded.extend(directories.iter().cloned());
            tree.restore_navigation_state(expanded, None);
            directories
                .into_iter()
                .filter(|path| {
                    !matches!(
                        tree.load_state(path),
                        FileTreeLoadState::Loaded | FileTreeLoadState::Loading
                    )
                })
                .collect::<Vec<_>>()
        };
        self.publish_file_tree();
        for path in loads {
            self.load_tree(path);
        }
    }

    fn publish_file_tree(&self) {
        self.files_entries.set(
            self.file_tree
                .borrow()
                .all_visible_rows()
                .iter()
                .filter(|row| !row.path.is_empty())
                .map(|row| FileEntry {
                    path: row.path.clone(),
                    name: if row.segments.len() > 1 {
                        row.segments
                            .iter()
                            .map(|segment| segment.name.as_str())
                            .collect::<Vec<_>>()
                            .join(" / ")
                    } else {
                        row.name.clone()
                    },
                    directory: row.kind == vibex_core::FileEntryKind::Directory,
                    depth: row.depth.saturating_sub(1),
                    expanded: row.expanded,
                    loading: row.load_state == FileTreeLoadState::Loading,
                    git: row.git.map(|git| git.signal.short_label().to_owned()),
                    ignored: row.ignored,
                    icon: match row.icon.kind {
                        FileIconKind::Code
                        | FileIconKind::Rust
                        | FileIconKind::Java
                        | FileIconKind::TypeScript
                        | FileIconKind::JavaScript
                        | FileIconKind::Markup => FileGlyph::Code,
                        FileIconKind::Markdown => FileGlyph::Markdown,
                        FileIconKind::Script => FileGlyph::Script,
                        FileIconKind::Database => FileGlyph::Database,
                        FileIconKind::Style => FileGlyph::Style,
                        FileIconKind::Image | FileIconKind::Svg => FileGlyph::Image,
                        FileIconKind::Json | FileIconKind::Spreadsheet => FileGlyph::Data,
                        FileIconKind::Archive => FileGlyph::Archive,
                        _ => FileGlyph::Text,
                    },
                })
                .collect(),
        );
    }

    fn load_tree(&self, path: String) {
        self.files_error.set(None);
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let file_backend = self.file_backend.clone();
        let agent = self.backend.clone();
        // Tree rows live inside `virtual_list`'s `dynamic` branches: tapping a
        // folder updates `files_entries` immediately, disposing the pressed
        // row's reactive owner before the listing returns. Detach so row
        // rebuilds never cancel in-flight directory reads.
        detach(async move {
            if !service.workbench_is_current(generation) {
                return;
            }
            let Some(workspace) = service.workspace(&agent).await else {
                if !service.workbench_is_current(generation) {
                    return;
                }
                service.files_error.set(Some(
                    copy::text(
                        "Open a session first; the files belong to its workspace.",
                        "请先打开一个会话，文件属于它的工作区。",
                        "請先開啟一個工作階段，檔案屬於它的工作區。",
                    )
                    .into(),
                ));
                return;
            };
            if !service.workbench_is_current(generation) {
                return;
            }
            let run = {
                let mut tree = service.file_tree.borrow_mut();
                if tree.workspace_id() != Some(&workspace) {
                    tree.reset_workspace(workspace.clone());
                    let name = service.workspace_records.with(|spaces| {
                        spaces
                            .iter()
                            .find(|space| space.workspace.id == workspace)
                            .map(|space| space.project.name.clone())
                    });
                    if let Some(name) = name {
                        tree.set_root_name(name);
                    }
                }
                // A directory already being read is not asked for again: the
                // second begin_load would replace the generation the first
                // request answers to, so the answer would be dropped and the
                // row would spin for good.
                if tree.load_state(&path) == FileTreeLoadState::Loading {
                    return;
                }
                tree.begin_load(&path)
            };
            service.publish_file_tree();
            let max_depth = if path.is_empty() { 1 } else { 4 };
            let tree_path = (!path.is_empty()).then(|| path.clone());
            let requested_workspace = workspace.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    // A directory that never answers would leave its row
                    // spinning with no way back: the load is bounded, and a
                    // timeout is reported as a failure the row can retry.
                    match tokio::time::timeout(
                        FILE_TREE_LOAD_TIMEOUT,
                        file_backend.file_tree(FileTreeRequest {
                            workspace_id: requested_workspace,
                            path: tree_path,
                            max_depth: Some(max_depth),
                            include_hidden: true,
                        }),
                    )
                    .await
                    {
                        Ok(result) => result,
                        Err(_) => Err(BackendError::failed(
                            "file_tree_load_timeout",
                            "listing the files took too long",
                        )),
                    }
                })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            let reload = match result {
                Ok(Ok(entries)) => {
                    let applied = service
                        .file_tree
                        .borrow_mut()
                        .apply_entries(&workspace, run, &path, entries);
                    if applied && path.is_empty() {
                        service.files_tree_stale.set(false);
                    }
                    applied
                }
                failed => {
                    if service
                        .file_tree
                        .borrow_mut()
                        .fail_load(run, &path, "file_tree_load_failed")
                    {
                        let error = match failed {
                            Ok(Err(error)) => error_text(&error),
                            Err(error) => {
                                format!("listing the files did not finish: {error}").into()
                            }
                            Ok(Ok(_)) => unreachable!(),
                        };
                        service.files_error.set(Some(error));
                    }
                    false
                }
            };
            service.publish_file_tree();
            if reload {
                // A reader who asked for the whole tree open keeps it open as
                // each folder's children arrive; the folders just revealed are
                // then read in turn.
                service.continue_expand_all();
                let mut dirs = std::collections::BTreeSet::new();
                {
                    let tree = service.file_tree.borrow();
                    let prefix = (!path.is_empty()).then(|| format!("{path}/"));
                    for row in tree.all_visible_rows() {
                        if row.kind != vibex_core::FileEntryKind::Directory
                            || row.path.is_empty()
                            || !row.expanded
                            || row.load_state != FileTreeLoadState::Unloaded
                            || tree.has_children(&row.path)
                        {
                            continue;
                        }
                        let under_loaded = match prefix.as_deref() {
                            None => true,
                            Some(prefix) => row.path == path || row.path.starts_with(prefix),
                        };
                        if under_loaded {
                            dirs.insert(row.path.clone());
                        }
                    }
                    for directory in tree.expanded_directory_paths() {
                        if directory.rsplit_once('/').map_or("", |(parent, _)| parent) == path
                            && tree.load_state(&directory) == FileTreeLoadState::Unloaded
                        {
                            dirs.insert(directory);
                        }
                    }
                }
                for dir in dirs {
                    service.load_tree(dir);
                }
            }
        });
    }

    /// Reads a file into the preview.
    fn open_file(&self, path: String, line: Option<u32>) {
        let run = self.file_read_run.get().wrapping_add(1);
        self.file_read_run.set(run);
        self.files_error.set(None);
        self.files_preview.set(None);
        self.files_path.set(Some(path.clone()));
        let service = self.clone();
        let file_backend = self.file_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                if service.file_read_run.get() == run {
                    service.files_error.set(Some(
                        copy::text(
                            "The workspace is unavailable",
                            "工作区不可用",
                            "工作區無法使用",
                        )
                        .into(),
                    ));
                }
                return;
            };
            let read_workspace = workspace.clone();
            let root = service.workspace_records.with_untracked(|spaces| {
                spaces
                    .iter()
                    .find(|space| space.workspace.id == workspace)
                    .map(|space| space.workspace.root_path.clone())
            });
            let path = workspace_file_path(&path, root.as_deref());
            let cache_key = (workspace.as_str().to_owned(), path.clone());
            if let Some(mut cached) = service
                .file_preview_cache
                .borrow_mut()
                .get_mut(&cache_key)
                .map(|entry| {
                    entry.touched_at_ms = unix_timestamp_ms();
                    entry.preview.clone()
                })
            {
                if service.alive.get() && service.file_read_run.get() == run {
                    cached.line = line;
                    service.files_preview.set(Some(cached));
                }
                return;
            }
            let result = crate::runtime::handle()
                .spawn(async move {
                    file_backend
                        .read_file(FileReadRequest {
                            workspace_id: read_workspace,
                            path,
                            max_bytes: Some(512 * 1024),
                        })
                        .await
                })
                .await;
            if !service.alive.get() || service.file_read_run.get() != run {
                return;
            }
            match result {
                Ok(Ok(file)) => {
                    let kind = match file.preview_kind {
                        FilePreviewKind::Markdown => FilePreviewKindView::Markdown,
                        FilePreviewKind::Image => FilePreviewKindView::Image,
                        FilePreviewKind::Binary => FilePreviewKindView::Binary,
                        FilePreviewKind::Text => FilePreviewKindView::Text,
                    };
                    let image_uri = if kind == FilePreviewKindView::Image {
                        let image_backend = service.file_backend.clone();
                        let image_path = file.path.clone();
                        let image_workspace = workspace;
                        crate::runtime::handle()
                            .spawn(async move {
                                image_backend
                                    .read_file_bytes(image_workspace, image_path, 8 * 1024 * 1024)
                                    .await
                            })
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .map(|bytes| {
                                format!(
                                    "data:{};base64,{}",
                                    image_mime(&file.name),
                                    base64::engine::general_purpose::STANDARD.encode(bytes)
                                )
                            })
                    } else {
                        None
                    };
                    if !service.alive.get() || service.file_read_run.get() != run {
                        return;
                    }
                    if kind == FilePreviewKindView::Image && image_uri.is_none() {
                        service.files_error.set(Some(
                            copy::text(
                                "The image could not be loaded",
                                "无法加载图片",
                                "無法載入圖片",
                            )
                            .into(),
                        ));
                        return;
                    }
                    let preview = FilePreview {
                        title: file.name,
                        body: file.content.unwrap_or_default(),
                        truncated: file.truncated,
                        language: file.language.unwrap_or_default(),
                        kind,
                        image_uri,
                        line,
                    };
                    if matches!(
                        preview.kind,
                        FilePreviewKindView::Text | FilePreviewKindView::Markdown
                    ) && preview.body.len() <= FILE_PREVIEW_CACHE_MAX_ITEM_BYTES
                    {
                        let mut cache = service.file_preview_cache.borrow_mut();
                        cache.insert(
                            cache_key,
                            CachedFilePreview {
                                touched_at_ms: unix_timestamp_ms(),
                                preview: preview.clone(),
                            },
                        );
                        evict_oldest_entries(&mut cache, FILE_PREVIEW_CACHE_LIMIT, |e| {
                            e.touched_at_ms
                        });
                    }
                    service.files_preview.set(Some(preview));
                }
                Ok(Err(error)) => service.files_error.set(Some(error_text(&error))),
                Err(error) => service.files_error.set(Some(
                    format!("reading the file did not finish: {error}").into(),
                )),
            }
        });
    }

    fn files_back(&self) {
        self.file_read_run
            .set(self.file_read_run.get().wrapping_add(1));
        self.files_preview.set(None);
        self.files_path.set(None);
        self.files_error.set(None);
    }

    fn workbench_is_current(&self, generation: u64) -> bool {
        self.alive.get()
            && self.workbench_generation.get() == generation
            && self.active.get_untracked().is_some()
    }

    /// The open session's workspace, fetched once.
    async fn workspace(&self, agent: &Arc<dyn AgentBackend>) -> Option<WorkspaceId> {
        if let Some(workspace) = self.files_workspace.borrow().clone() {
            return Some(workspace);
        }
        let active = self.active.get_untracked()?;
        let session_id = VibexSessionId::parse(active.as_str()).ok()?;
        if let Some(workspace) = self.session_records.with(|sessions| {
            sessions
                .iter()
                .find(|session| session.id == session_id)
                .map(|session| session.workspace_id.clone())
        }) {
            *self.files_workspace.borrow_mut() = Some(workspace.clone());
            return Some(workspace);
        }
        let agent = agent.clone();
        let session = crate::runtime::handle()
            .spawn(async move { agent.open_session(session_id).await })
            .await
            .ok()?
            .ok()?;
        if self.active.get_untracked().as_deref() != Some(active.as_str()) {
            return None;
        }
        let workspace = session.workspace_id;
        *self.files_workspace.borrow_mut() = Some(workspace.clone());
        Some(workspace)
    }

    /// Opens the workspace's Git status over the shell.
    fn open_git(&self) {
        self.git_open.set(true);
        self.git_diff.set(None);
        self.git_amend.set(false);
        self.git_push_after.set(false);
        if self.git_branches.get_untracked().is_empty() || self.git_branches_stale.get() {
            self.load_git_branches();
        }
        if self.git_model.borrow().status.is_none() || self.git_status_stale.get() {
            self.refresh_git();
        }
    }

    fn force_refresh_git(&self) {
        let ws = self.files_workspace.borrow().clone();
        self.invalidate_git_caches(ws.as_ref());
        self.refresh_git();
    }

    /// Reads what the Changes tab shows without opening it.
    ///
    /// The tab carries the branch's pull/push counts, and the workbench draws
    /// that tab whichever surface is open. Waiting for the tab to be pressed
    /// left the arrows off until the reader was already looking at the
    /// changes, so the counts and the list are read as the workbench opens.
    fn prime_git(&self) {
        if self.git_branches.get_untracked().is_empty() {
            self.load_git_branches();
        }
        if self.git_model.borrow().status.is_none() {
            self.refresh_git();
        }
    }

    /// Reloads the status list.
    fn refresh_git(&self) {
        self.git_error.set(None);
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            if !service.workbench_is_current(generation) {
                return;
            }
            let Some(workspace) = service.workspace(&agent).await else {
                if !service.workbench_is_current(generation) {
                    return;
                }
                service.git_error.set(Some(
                    copy::text(
                        "Open a session first; Git belongs to its workspace.",
                        "请先打开一个会话，Git 属于它的工作区。",
                        "請先開啟一個工作階段，Git 屬於它的工作區。",
                    )
                    .into(),
                ));
                return;
            };
            let result = crate::runtime::handle()
                .spawn(async move { git.git_status(workspace).await })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            match result {
                Ok(Ok(status)) => service.apply_git_status(status),
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("reading Git status did not finish: {error}").into(),
                )),
            }
        });
    }

    fn apply_git_status(&self, status: GitStatusSummary) {
        let mut model = self.git_model.borrow_mut();
        if model.workspace_id() != Some(&status.workspace_id) {
            model.reset_workspace(status.workspace_id.clone());
        }
        let Some(ticket) = model.begin_query(GitQueryKind::Status, "status") else {
            return;
        };
        self.file_tree.borrow_mut().set_git_changes(&status.changes);
        self.publish_file_tree();
        self.git_totals.set(status.changes.iter().fold(
            (0_u32, 0_u32),
            |(added, removed), change| {
                (
                    added.saturating_add(change.additions),
                    removed.saturating_add(change.deletions),
                )
            },
        ));
        self.git_branch.set(
            status
                .branch
                .clone()
                .map(SharedString::from)
                .map(Some)
                .unwrap_or(None),
        );
        model.apply_status(&ticket, status);
        drop(model);
        self.git_status_stale.set(false);
        self.publish_git_changes();
    }

    fn publish_git_changes(&self) {
        use vibex_mobile_ui::screens::git::PathSelection;
        let model = self.git_model.borrow();
        let selected = model.selected_change_paths();
        let selected_paths = selected
            .iter()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        let mut prefix_counts = BTreeMap::<&str, (usize, usize)>::new();
        for change in model.status.iter().flat_map(|status| &status.changes) {
            let checked = usize::from(selected_paths.contains(change.path.as_str()));
            for prefix in std::iter::once(change.path.as_str()).chain(
                change
                    .path
                    .match_indices('/')
                    .map(|(slash, _)| &change.path[..slash]),
            ) {
                let (total, selected) = prefix_counts.entry(prefix).or_default();
                *total += 1;
                *selected += checked;
            }
        }
        self.git_changes.set(
            (0..model.change_tree_row_count())
                .filter_map(|index| model.change_tree_row(index))
                .map(|(row, change)| GitChangeRow {
                    path: row.path.clone(),
                    name: if row.kind == GitTreeRowKind::Directory {
                        row.segments
                            .iter()
                            .map(|segment| segment.name.as_str())
                            .collect::<Vec<_>>()
                            .join(" / ")
                    } else {
                        row.path.rsplit('/').next().unwrap_or(&row.path).to_owned()
                    },
                    directory: row.kind == GitTreeRowKind::Directory,
                    depth: row.depth,
                    expanded: row.expanded,
                    segments: row
                        .segments
                        .iter()
                        .map(|segment| segment.path.clone())
                        .collect(),
                    selection: match prefix_counts.get(row.path.as_str()).copied() {
                        Some((_, 0)) | None => PathSelection::Unchecked,
                        Some((total, selected)) if total == selected => PathSelection::Checked,
                        Some(_) => PathSelection::Partial,
                    },
                    status: change
                        .map_or_else(String::new, |change| change_letter(change.kind).to_owned()),
                    staged: change.is_some_and(|change| change.staged),
                    unstaged: change.is_some_and(|change| change.unstaged || !change.staged),
                    additions: change.map_or(0, |change| change.additions),
                    deletions: change.map_or(0, |change| change.deletions),
                })
                .collect(),
        );
        self.git_selected.set(selected);
    }

    /// Reads a path's diff into the preview.
    fn open_git_diff(&self, path: &str, staged: bool) {
        self.git_error.set(None);
        let generation = self.workbench_generation.get();
        let path = path.to_owned();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                return;
            };
            let title = path.clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_diff(GitDiffRequest {
                        workspace_id: workspace,
                        path,
                        staged,
                    })
                    .await
                })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            match result {
                Ok(Ok(diff)) => service.git_diff.set(Some(GitDiffPreview {
                    title,
                    body: diff.diff,
                    truncated: diff.truncated,
                    path: diff.path,
                    staged: diff.staged,
                })),
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("reading the diff did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Stages or unstages one path and applies the status that comes back.
    fn stage_path(&self, path: &str, stage: bool) {
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        let path = path.to_owned();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                return;
            };
            if !service.workbench_is_current(generation) {
                return;
            }
            let result = crate::runtime::handle()
                .spawn(async move {
                    let request = MutationRequest::new(GitStageRequest {
                        workspace_id: workspace,
                        paths: vec![path],
                    });
                    if stage {
                        git.stage(request).await
                    } else {
                        git.unstage(request).await
                    }
                })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            match result {
                Ok(Ok(status)) => service.apply_git_status(status),
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("staging the path did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Commits what is staged with the message in the composer.
    fn open_worktrees(&self) {
        self.worktree_menu.set(true);
        self.load_worktrees();
    }

    fn load_worktrees(&self) {
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let result = crate::runtime::handle()
                .spawn(async move { git.git_worktree_snapshot(workspace).await })
                .await;
            service.worktree_busy.set(false);
            match result {
                Ok(Ok(snapshot)) => {
                    let rows = snapshot
                        .managed_worktrees
                        .iter()
                        .map(|worktree| WorktreeRow {
                            id: worktree.worktree_id.as_str().to_owned(),
                            branch: worktree
                                .branch
                                .clone()
                                .or_else(|| worktree.target_branch.clone())
                                .unwrap_or_default(),
                            path: worktree.worktree_path.clone(),
                            status: worktree_status_label(worktree.status).to_owned(),
                            can_archive: worktree.status == GitManagedWorktreeStatus::Active,
                            can_restore: worktree.status == GitManagedWorktreeStatus::Archived,
                            can_merge: worktree.status == GitManagedWorktreeStatus::Active
                                && worktree.target_workspace_id.is_some(),
                            can_discard: matches!(
                                worktree.status,
                                GitManagedWorktreeStatus::Archived
                                    | GitManagedWorktreeStatus::Merged
                                    | GitManagedWorktreeStatus::Failed
                            ),
                        })
                        .collect();
                    let operations = snapshot
                        .operations
                        .iter()
                        .filter(|operation| {
                            matches!(
                                operation.status,
                                GitWorktreeOperationStatus::NeedsResolution
                                    | GitWorktreeOperationStatus::Recoverable
                                    | GitWorktreeOperationStatus::NeedsAttention
                            )
                        })
                        .map(|operation| WorktreeOperationRow {
                            id: operation.operation_id.as_str().to_owned(),
                            label: operation
                                .branch
                                .clone()
                                .or_else(|| operation.worktree_path.clone())
                                .unwrap_or_default(),
                            status: worktree_operation_status_label(operation.status).to_owned(),
                            can_continue: operation.status
                                == GitWorktreeOperationStatus::NeedsResolution,
                            can_abort: true,
                            conflicts: operation
                                .detail
                                .conflicts
                                .iter()
                                .filter(|conflict| !conflict.resolved)
                                .map(|conflict| WorktreeConflictRow {
                                    path: conflict.path.clone(),
                                })
                                .collect(),
                        })
                        .collect();
                    *service.worktree_records.borrow_mut() = snapshot.managed_worktrees;
                    service.worktrees.set(rows);
                    service.worktree_operations.set(operations);
                }
                Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                Err(error) => service.worktree_error.set(Some(
                    format!("reading the worktrees did not finish: {error}").into(),
                )),
            }
        });
    }

    fn archive_worktree(&self, id: &str) {
        let Some(record) = self
            .worktree_records
            .borrow()
            .iter()
            .find(|worktree| worktree.worktree_id.as_str() == id)
            .cloned()
        else {
            return;
        };
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let archive = GitWorktreeArchiveRequest {
                workspace_id: workspace.clone(),
                worktree_path: record.worktree_path.clone(),
                expected_head: record.head.clone(),
                preflight_revision: None,
            };
            let preflight_git = git.clone();
            let preflight = crate::runtime::handle()
                .spawn(async move { preflight_git.git_worktree_archive_preflight(archive).await })
                .await;
            match preflight {
                Ok(Ok(preflight)) if preflight.allowed => {
                    let request = GitWorktreeArchiveRequest {
                        workspace_id: workspace,
                        worktree_path: record.worktree_path.clone(),
                        expected_head: record.head.clone(),
                        preflight_revision: Some(preflight.revision),
                    };
                    let result = crate::runtime::handle()
                        .spawn(async move {
                            git.git_worktree_archive(MutationRequest::new(request))
                                .await
                        })
                        .await;
                    service.worktree_busy.set(false);
                    match result {
                        Ok(Ok(_)) => service.load_worktrees(),
                        Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                        Err(error) => service.worktree_error.set(Some(
                            format!("archiving the worktree did not finish: {error}").into(),
                        )),
                    }
                }
                Ok(Ok(_)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        copy::text(
                            "The runtime did not allow archiving this worktree.",
                            "运行时不允许归档这个 Worktree。",
                            "執行環境不允許封存這個 Worktree。",
                        )
                        .into(),
                    ));
                }
                Ok(Err(error)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(error_text(&error)));
                }
                Err(error) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        format!("checking the worktree did not finish: {error}").into(),
                    ));
                }
            }
        });
    }

    fn resolve_worktree_conflict(&self, id: &str, path: &str, source: bool) {
        let Ok(operation_id) = RequestId::parse(id) else {
            return;
        };
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        let path = path.to_owned();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let request = GitWorktreeConflictResolveRequest {
                operation_id,
                workspace_id: workspace,
                path,
                version: if source {
                    GitWorktreeConflictVersion::Source
                } else {
                    GitWorktreeConflictVersion::Target
                },
            };
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_worktree_resolve_conflict(MutationRequest::new(request))
                        .await
                })
                .await;
            service.worktree_busy.set(false);
            match result {
                Ok(Ok(_)) => service.load_worktrees(),
                Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                Err(error) => service.worktree_error.set(Some(
                    format!("resolving the conflict did not finish: {error}").into(),
                )),
            }
        });
    }

    fn continue_worktree_merge(&self, id: &str) {
        let Ok(operation_id) = RequestId::parse(id) else {
            return;
        };
        self.worktree_operation(operation_id, true);
    }

    fn abort_worktree_merge(&self, id: &str) {
        let Ok(operation_id) = RequestId::parse(id) else {
            return;
        };
        self.worktree_operation(operation_id, false);
    }

    fn worktree_operation(&self, operation_id: RequestId, cont: bool) {
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let request = GitWorktreeOperationRequest {
                operation_id,
                workspace_id: workspace,
            };
            let result = crate::runtime::handle()
                .spawn(async move {
                    if cont {
                        git.git_worktree_continue_merge(MutationRequest::new(request))
                            .await
                    } else {
                        git.git_worktree_abort_merge(MutationRequest::new(request))
                            .await
                    }
                })
                .await;
            service.worktree_busy.set(false);
            match result {
                Ok(Ok(_)) => service.load_worktrees(),
                Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                Err(error) => service.worktree_error.set(Some(
                    format!("the merge action did not finish: {error}").into(),
                )),
            }
        });
    }

    fn discard_worktree(&self, id: &str) {
        let Some(record) = self
            .worktree_records
            .borrow()
            .iter()
            .find(|worktree| worktree.worktree_id.as_str() == id)
            .cloned()
        else {
            return;
        };
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let request = GitWorktreeDiscardRequest {
                workspace_id: workspace.clone(),
                worktree_path: record.worktree_path.clone(),
                force: true,
                delete_branch: false,
                expected_head: record.head.clone(),
                preflight_revision: None,
            };
            let preflight_git = git.clone();
            let preflight = crate::runtime::handle()
                .spawn(async move { preflight_git.git_worktree_discard_preflight(request).await })
                .await;
            match preflight {
                Ok(Ok(preflight)) if preflight.allowed => {
                    let request = GitWorktreeDiscardRequest {
                        workspace_id: workspace,
                        worktree_path: record.worktree_path.clone(),
                        force: true,
                        delete_branch: false,
                        expected_head: record.head.clone(),
                        preflight_revision: Some(preflight.revision),
                    };
                    let result = crate::runtime::handle()
                        .spawn(async move {
                            git.git_worktree_discard(MutationRequest::new(request))
                                .await
                        })
                        .await;
                    service.worktree_busy.set(false);
                    match result {
                        Ok(Ok(_)) => service.load_worktrees(),
                        Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                        Err(error) => service.worktree_error.set(Some(
                            format!("discarding the worktree did not finish: {error}").into(),
                        )),
                    }
                }
                Ok(Ok(_)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        copy::text(
                            "The runtime did not allow discarding this worktree.",
                            "运行时不允许丢弃这个 Worktree。",
                            "執行環境不允許丟棄這個 Worktree。",
                        )
                        .into(),
                    ));
                }
                Ok(Err(error)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(error_text(&error)));
                }
                Err(error) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        format!("checking the worktree did not finish: {error}").into(),
                    ));
                }
            }
        });
    }

    fn merge_worktree(&self, id: &str) {
        let Some(record) = self
            .worktree_records
            .borrow()
            .iter()
            .find(|worktree| worktree.worktree_id.as_str() == id)
            .cloned()
        else {
            return;
        };
        let Some(target) = record.target_workspace_id.clone() else {
            return;
        };
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let plan_request = GitWorktreeMergeRequest {
                workspace_id: workspace,
                source_path: record.worktree_path.clone(),
                target_workspace_id: Some(target),
                strategy: None,
                expected_source_head: record.head.clone(),
                expected_target_head: None,
                preflight_revision: None,
            };
            let plan_git = git.clone();
            let plan = crate::runtime::handle()
                .spawn(async move { plan_git.git_worktree_merge_plan(plan_request).await })
                .await;
            match plan {
                Ok(Ok(plan)) if plan.preflight.allowed => {
                    let request = GitWorktreeMergeRequest {
                        workspace_id: plan.source_workspace_id.clone(),
                        source_path: plan.source_path.clone(),
                        target_workspace_id: Some(plan.target_workspace_id.clone()),
                        strategy: None,
                        expected_source_head: Some(plan.source_head.clone()),
                        expected_target_head: Some(plan.target_head.clone()),
                        preflight_revision: Some(plan.preflight.revision.clone()),
                    };
                    let result = crate::runtime::handle()
                        .spawn(async move {
                            git.git_worktree_merge(MutationRequest::new(request)).await
                        })
                        .await;
                    service.worktree_busy.set(false);
                    match result {
                        Ok(Ok(_)) => service.load_worktrees(),
                        Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                        Err(error) => service.worktree_error.set(Some(
                            format!("merging the worktree did not finish: {error}").into(),
                        )),
                    }
                }
                Ok(Ok(_)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        copy::text(
                            "The runtime did not allow merging this worktree.",
                            "运行时不允许合并这个 Worktree。",
                            "執行環境不允許合併這個 Worktree。",
                        )
                        .into(),
                    ));
                }
                Ok(Err(error)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(error_text(&error)));
                }
                Err(error) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        format!("planning the merge did not finish: {error}").into(),
                    ));
                }
            }
        });
    }

    fn restore_worktree(&self, id: &str) {
        let Ok(worktree_id) = RequestId::parse(id) else {
            return;
        };
        if self.worktree_busy.get_untracked() {
            return;
        }
        self.worktree_busy.set(true);
        self.worktree_error.set(None);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.worktree_busy.set(false);
                return;
            };
            let restore = GitWorktreeRestoreRequest {
                workspace_id: workspace.clone(),
                worktree_id: worktree_id.clone(),
                preflight_revision: None,
            };
            let preflight_git = git.clone();
            let preflight = crate::runtime::handle()
                .spawn(async move { preflight_git.git_worktree_restore_preflight(restore).await })
                .await;
            match preflight {
                Ok(Ok(preflight)) if preflight.allowed => {
                    let request = GitWorktreeRestoreRequest {
                        workspace_id: workspace,
                        worktree_id,
                        preflight_revision: Some(preflight.revision),
                    };
                    let result = crate::runtime::handle()
                        .spawn(async move {
                            git.git_worktree_restore(MutationRequest::new(request))
                                .await
                        })
                        .await;
                    service.worktree_busy.set(false);
                    match result {
                        Ok(Ok(_)) => service.load_worktrees(),
                        Ok(Err(error)) => service.worktree_error.set(Some(error_text(&error))),
                        Err(error) => service.worktree_error.set(Some(
                            format!("restoring the worktree did not finish: {error}").into(),
                        )),
                    }
                }
                Ok(Ok(_)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        copy::text(
                            "The runtime did not allow restoring this worktree.",
                            "运行时不允许恢复这个 Worktree。",
                            "執行環境不允許還原這個 Worktree。",
                        )
                        .into(),
                    ));
                }
                Ok(Err(error)) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(error_text(&error)));
                }
                Err(error) => {
                    service.worktree_busy.set(false);
                    service.worktree_error.set(Some(
                        format!("checking the worktree did not finish: {error}").into(),
                    ));
                }
            }
        });
    }

    fn open_git_branches(&self) {
        self.git_branch_menu.set(true);
        self.load_git_branches();
    }

    fn load_git_branches(&self) {
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                return;
            };
            let result = crate::runtime::handle()
                .spawn(async move { git.git_branch_list(workspace).await })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            match result {
                Ok(Ok(list)) => {
                    service.git_branches_stale.set(false);
                    service.git_branches.set(
                        list.branches
                            .into_iter()
                            .map(|branch| BranchRow {
                                name: branch.name,
                                current: branch.current,
                                ahead: branch.ahead,
                                behind: branch.behind,
                                detail: branch
                                    .upstream
                                    .filter(|upstream| !upstream.trim().is_empty())
                                    .unwrap_or_default(),
                            })
                            .collect(),
                    );
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("reading the branches did not finish: {error}").into(),
                )),
            }
        });
    }

    fn select_git_branch(&self, name: &str) {
        self.git_branch_menu.set(false);
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        let name = name.to_owned();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                return;
            };
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_branch_checkout(MutationRequest::new(GitBranchCheckoutRequest {
                        workspace_id: workspace,
                        name,
                    }))
                    .await
                })
                .await;
            match result {
                Ok(Ok(status)) => {
                    service.invalidate_file_caches(Some(&status.workspace_id));
                    service.invalidate_git_caches(Some(&status.workspace_id));
                    service
                        .git_branch
                        .set(status.branch.clone().map(Into::into));
                    *service.git_history_ref.borrow_mut() = None;
                    service.load_git_branches();
                    service.refresh_git();
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("switching the branch did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Fetches, pulls or pushes the open workspace's branch.
    fn git_remote(&self, kind: GitRemoteActionKind) {
        if self.git_remote_busy.get_untracked().is_some() {
            return;
        }
        let activity = match kind {
            GitRemoteActionKind::Fetch => GitRemoteActivity::Fetch,
            GitRemoteActionKind::Pull => GitRemoteActivity::Pull,
            GitRemoteActionKind::Push => GitRemoteActivity::Push,
        };
        self.git_remote_busy.set(Some(activity));
        self.git_error.set(None);
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                if service.workbench_is_current(generation) {
                    service.git_remote_busy.set(None);
                }
                return;
            };
            if !service.workbench_is_current(generation) {
                service.git_remote_busy.set(None);
                return;
            }
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_remote_action(MutationRequest::new(GitRemoteActionRequest {
                        workspace_id: workspace,
                        kind,
                        remote: None,
                        branch: None,
                        pull_strategy: None,
                    }))
                    .await
                })
                .await;
            if !service.workbench_is_current(generation) {
                // The page moved on while the action ran: the spinner must not
                // stay on for a workbench that no longer exists.
                service.git_remote_busy.set(None);
                return;
            }
            service.git_remote_busy.set(None);
            match result {
                Ok(Ok(result)) => {
                    if kind == GitRemoteActionKind::Pull {
                        let ws = service.files_workspace.borrow().clone();
                        service.invalidate_file_caches(ws.as_ref());
                        service.git_history_stale.set(true);
                    }
                    if let Some(status) = result.status_after {
                        service.apply_git_status(status);
                    } else {
                        service.refresh_git();
                    }
                    // A fetch, pull or push moves the branch's ahead/behind
                    // counts, which the Changes tab draws.
                    service.load_git_branches();
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("the remote action did not finish: {error}").into(),
                )),
            }
        });
    }

    fn commit_changes(&self) {
        if self.git_committing.get_untracked() {
            return;
        }
        let message = self.git_message.get_untracked().trim().to_owned();
        let paths = self.git_model.borrow().selected_change_paths();
        if message.is_empty() || paths.is_empty() {
            return;
        }
        self.git_committing.set(true);
        self.git_error.set(None);
        let amend = self.git_amend.get_untracked();
        let push_after = self.git_push_after.get_untracked();
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                if service.workbench_is_current(generation) {
                    service.git_committing.set(false);
                }
                return;
            };
            if !service.workbench_is_current(generation) {
                return;
            }
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.commit(MutationRequest::new(GitCommitRequest {
                        workspace_id: workspace,
                        message,
                        paths,
                        amend,
                        push_after,
                    }))
                    .await
                })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            service.git_committing.set(false);
            match result {
                Ok(Ok(_)) => {
                    service.git_message.set(String::new());
                    service.git_amend.set(false);
                    service.git_push_after.set(false);
                    service.git_history_stale.set(true);
                    service.git_branches_stale.set(true);
                    service.refresh_git();
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service
                    .git_error
                    .set(Some(format!("committing did not finish: {error}").into())),
            }
        });
    }

    /// Shows the history, or goes back to the changes.
    fn toggle_git_history(&self) {
        if self.git_show_history.get_untracked() {
            self.git_show_history.set(false);
            return;
        }
        self.git_show_history.set(true);
        self.git_diff.set(None);
        let had_query = !self.git_history_query.get_untracked().trim().is_empty();
        self.git_history_query.set(String::new());
        if had_query || self.git_history.get_untracked().is_empty() || self.git_history_stale.get()
        {
            self.load_git_history();
        }
    }

    /// Reads the first page of the history, replacing what is shown.
    fn load_git_history(&self) {
        self.git_history.set(Vec::new());
        self.git_history_more.set(false);
        self.load_git_history_page(None);
    }

    /// Reads one more page of the history, after the last commit shown.
    ///
    /// The page is asked for by the last commit's hash, so scrolling past the
    /// first page keeps walking back through the whole history instead of
    /// stopping at the forty rows the surface opened with.
    fn load_git_history_more(&self) {
        if self.git_history_loading.get_untracked() || !self.git_history_more.get_untracked() {
            return;
        }
        let before = next_history_cursor(&self.git_history.get_untracked());
        self.load_git_history_page(before);
    }

    /// Searches the whole history rather than the page already read.
    ///
    /// The runtime filters its own scan, so a commit older than the first page
    /// is still found. An empty query goes back to the unfiltered first page.
    fn search_git_history(&self, query: &str) {
        self.git_history_query.set(query.to_owned());
        let query = query.trim().to_owned();
        self.git_history.set(Vec::new());
        self.git_history_more.set(false);
        if query.is_empty() {
            self.load_git_history();
            return;
        }
        self.load_git_history_page_with(None, Some(query));
    }

    fn load_git_history_page(&self, before_commit: Option<String>) {
        self.load_git_history_page_with(before_commit, None);
    }

    fn load_git_history_page_with(&self, before_commit: Option<String>, query: Option<String>) {
        if self.git_history_loading.get_untracked() {
            return;
        }
        self.git_history_loading.set(true);
        self.git_error.set(None);
        let generation = self.workbench_generation.get();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                service.git_history_loading.set(false);
                return;
            };
            let is_initial_unfiltered = before_commit.is_none() && query.is_none();
            let ref_name = service.git_history_ref.borrow().clone();
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_history(GitHistoryRequest {
                        workspace_id: workspace,
                        limit: Some(GIT_HISTORY_PAGE),
                        before_commit,
                        ref_name,
                        author: None,
                        query,
                        authored_after_ms: None,
                        authored_before_ms: None,
                    })
                    .await
                })
                .await;
            if !service.workbench_is_current(generation) {
                service.git_history_loading.set(false);
                return;
            }
            service.git_history_loading.set(false);
            match result {
                Ok(Ok(history)) => {
                    if is_initial_unfiltered {
                        service.git_history_stale.set(false);
                    }
                    service.git_history_more.set(history.has_more);
                    let rows = history
                        .commits
                        .into_iter()
                        .map(|commit| CommitRow {
                            hash: commit.hash,
                            short_hash: commit.short_hash,
                            subject: commit.subject,
                            detail: commit.author_name,
                            authored_at_ms: commit.authored_at_ms,
                        })
                        .collect::<Vec<_>>();
                    // A page follows the rows already read; a first page or a
                    // new search replaces them.
                    if service.git_history.get_untracked().is_empty() {
                        service.git_history.set(rows);
                    } else {
                        service.git_history.update(|history| history.extend(rows));
                    }
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("reading the history did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Reads one commit's message and patch.
    fn open_git_commit(&self, hash: &str) {
        self.git_error.set(None);
        let generation = self.workbench_generation.get();
        let hash = hash.to_owned();
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        spawn(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                return;
            };
            let cache_key = (workspace.as_str().to_owned(), hash.clone());
            if let Some(cached) = service
                .commit_detail_cache
                .borrow_mut()
                .get_mut(&cache_key)
                .map(|entry| {
                    entry.touched_at_ms = unix_timestamp_ms();
                    entry.detail.clone()
                })
            {
                if service.workbench_is_current(generation) {
                    service.git_commit_detail.set(Some(cached));
                }
                return;
            }
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_commit_detail(GitCommitDetailRequest {
                        workspace_id: workspace,
                        commit_hash: hash,
                        include_patch: true,
                    })
                    .await
                })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            match result {
                Ok(Ok(detail)) => {
                    let mut body = detail.summary.subject.clone();
                    let message_body = detail.body.clone().unwrap_or_default();
                    if !message_body.is_empty() {
                        body.push_str("\n\n");
                        body.push_str(&message_body);
                    }
                    if let Some(patch) = detail.patch.as_deref() {
                        body.push_str("\n\n");
                        body.push_str(patch);
                    }
                    // The patch is split by the same headers the runtime uses,
                    // so each changed file is drawn as its own collapsible
                    // card with its own hunks instead of one wall of text.
                    let patches = detail
                        .patch
                        .as_deref()
                        .map(vibex_mobile_ui::screens::git_diff::split_raw_patch_by_file)
                        .unwrap_or_default();
                    let patches = patches
                        .into_iter()
                        .collect::<std::collections::BTreeMap<_, _>>();
                    let files = detail
                        .files
                        .iter()
                        .map(|file| {
                            let path = file.path.clone();
                            vibex_mobile_ui::screens::git_diff::CommitFileDiff {
                                patch: patches
                                    .get(&path)
                                    .or_else(|| {
                                        file.original_path.as_ref().and_then(|old| patches.get(old))
                                    })
                                    .cloned()
                                    .unwrap_or_default(),
                                old_path: file.original_path.clone(),
                                status: git_change_kind_label(file.kind).to_owned(),
                                additions: file.additions,
                                deletions: file.deletions,
                                binary: patches.get(&path).is_some_and(|patch| {
                                    patch.contains("Binary files ")
                                        || patch.contains("GIT binary patch")
                                }),
                                path,
                            }
                        })
                        .collect();
                    let preview = CommitDetailPreview {
                        title: detail.summary.short_hash.clone(),
                        body,
                        truncated: detail.patch_truncated,
                        subject: detail.summary.subject.clone(),
                        message_body,
                        author: detail.summary.author_name.clone(),
                        authored_at: format_authored_at(detail.summary.authored_at_ms),
                        files,
                    };
                    {
                        let mut cache = service.commit_detail_cache.borrow_mut();
                        cache.insert(
                            cache_key,
                            CachedCommitDetail {
                                touched_at_ms: unix_timestamp_ms(),
                                detail: preview.clone(),
                            },
                        );
                        evict_oldest_entries(&mut cache, COMMIT_DETAIL_CACHE_LIMIT, |e| {
                            e.touched_at_ms
                        });
                    }
                    service.git_commit_detail.set(Some(preview));
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("reading the commit did not finish: {error}").into(),
                )),
            }
        });
    }

    fn revert_paths(&self, paths: Vec<String>) {
        if paths.is_empty() || self.git_remote_busy.get_untracked().is_some() {
            return;
        }
        let generation = self.workbench_generation.get();
        self.git_remote_busy.set(Some(GitRemoteActivity::Revert));
        let service = self.clone();
        let git = self.git_backend.clone();
        let agent = self.backend.clone();
        detach(async move {
            let Some(workspace) = service.workspace(&agent).await else {
                if service.workbench_is_current(generation) {
                    service.git_remote_busy.set(None);
                }
                return;
            };
            if !service.workbench_is_current(generation) {
                return;
            }
            let result = crate::runtime::handle()
                .spawn(async move {
                    git.git_revert(MutationRequest::new(GitStageRequest {
                        workspace_id: workspace,
                        paths,
                    }))
                    .await
                })
                .await;
            if !service.workbench_is_current(generation) {
                return;
            }
            service.git_remote_busy.set(None);
            match result {
                Ok(Ok(status)) => {
                    service.invalidate_file_caches(Some(&status.workspace_id));
                    service.git_diff.set(None);
                    service.git_error.set(None);
                    service.apply_git_status(status);
                }
                Ok(Err(error)) => service.git_error.set(Some(error_text(&error))),
                Err(error) => service.git_error.set(Some(
                    format!("reverting the path did not finish: {error}").into(),
                )),
            }
        });
    }

    /// Leaves the diff, then the surface.
    fn git_back(&self) {
        if self.git_commit_detail.get_untracked().is_some() {
            self.git_commit_detail.set(None);
            return;
        }
        if self.git_show_history.get_untracked() {
            self.git_show_history.set(false);
            return;
        }
        if self.git_diff.get_untracked().is_some() {
            self.git_diff.set(None);
        }
    }

    /// Syncs the open session's transcript, preferring an incremental delta
    /// above the already-loaded sequence when cached history is held.
    fn reload(&self, session_id: &VibexSessionId) {
        self.reload_with_mode(session_id, TimelineReloadMode::Incremental);
    }

    /// Forces a full newest-window read (e.g. after editing a message or
    /// retrying from an empty/failed state).
    fn reload_full(&self, session_id: &VibexSessionId) {
        self.reload_with_mode(session_id, TimelineReloadMode::Full);
    }

    fn timeline_resume_plan_for_active(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<MobileTimelineResume> {
        if self.active_has_live_gap.get() {
            return None;
        }
        let session_is_live = self
            .session_states
            .borrow()
            .get(session_id.as_str())
            .is_some_and(|state| {
                matches!(
                    state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
            });
        let model = self.model.borrow();
        build_mobile_timeline_resume_plan(&model, session_id, session_is_live)
    }

    fn reload_with_mode(&self, session_id: &VibexSessionId, mode: TimelineReloadMode) {
        // A lagged stream may name a session the reader is not on; its page
        // must not replace the open transcript.
        if self.active.get_untracked().as_deref() != Some(session_id.as_str()) {
            return;
        }
        if mode == TimelineReloadMode::Full {
            self.timeline_generation
                .set(self.timeline_generation.get().wrapping_add(1));
            self.loading_older.set(false);
        }
        // Coalesce duplicate reloads for the same session (e.g. a burst of
        // `BackendEvent::Lagged` frames) into a single in-flight fetch plus at
        // most one trailing pass.
        if self.reload_in_flight.borrow().as_deref() == Some(session_id.as_str()) {
            self.reload_dirty.set(true);
            if mode == TimelineReloadMode::Full {
                self.reload_full_pending.set(true);
            }
            return;
        }
        *self.reload_in_flight.borrow_mut() = Some(session_id.as_str().to_owned());
        self.reload_dirty.set(false);
        self.reload_full_pending.set(false);
        let has_cached = !self.model.borrow().items.is_empty();
        if mode == TimelineReloadMode::Full || !has_cached {
            self.conversation.set(ConversationState::Loading);
        }
        let service = self.clone();
        let session_id = session_id.clone();
        // Detached, because the press that asked for this page outlives the
        // surface that took it: `open` runs from a drawer row's callback, and
        // opening a session tears that drawer down. A task owned by it would be
        // cancelled before its first poll — the state would already be
        // `Loading`, and the page would wait on a fetch that never started.
        detach(async move {
            struct ClearReloadInFlight {
                slot: Rc<RefCell<Option<String>>>,
                id: String,
            }
            impl Drop for ClearReloadInFlight {
                fn drop(&mut self) {
                    let mut slot = self.slot.borrow_mut();
                    if slot.as_deref() == Some(self.id.as_str()) {
                        *slot = None;
                    }
                }
            }
            let _guard = ClearReloadInFlight {
                slot: service.reload_in_flight.clone(),
                id: session_id.as_str().to_owned(),
            };
            let mut pass_mode = mode;
            loop {
                // A fetch on a link that stops answering never comes back, and
                // the page would wait on it for as long as the session stays
                // open. The wait is bounded on the Tokio runtime's timer.
                let resume = match pass_mode {
                    TimelineReloadMode::Incremental => {
                        service.timeline_resume_plan_for_active(&session_id)
                    }
                    TimelineReloadMode::Full => None,
                };
                let backend = service.backend.clone();
                let fetch_id = session_id.clone();
                let fetched = crate::runtime::handle()
                    .spawn(async move {
                        tokio::time::timeout(
                            OPEN_TIMEOUT,
                            fetch_timeline_incremental_or_full(backend, fetch_id, resume),
                        )
                        .await
                    })
                    .await;
                if !service.alive.get() {
                    return;
                }
                // The reader may have moved to another session while this page
                // was on its way: its rows are not theirs to see.
                if service.active.get_untracked().as_deref() != Some(session_id.as_str()) {
                    return;
                }
                let has_visible_items = !service.model.borrow().items.is_empty();
                let retry_queued = service.reload_dirty.get();
                match fetched {
                    Ok(Ok(Ok(outcome))) => {
                        let (items, has_older) = match &outcome {
                            TimelineFetchOutcome::Full(page) => (page.items.len(), page.has_older),
                            TimelineFetchOutcome::Delta { items, .. } => (items.len(), false),
                        };
                        log::info!(
                            "timeline load: session={} mode={:?} items={} has_older={}",
                            session_id.as_str(),
                            pass_mode,
                            items,
                            has_older
                        );
                        service.apply_timeline_outcome_with_mode(&session_id, outcome, pass_mode)
                    }
                    Ok(Ok(Err(error))) => {
                        log::warn!(
                            "timeline load failed: session={} mode={:?} {} ({})",
                            session_id.as_str(),
                            pass_mode,
                            error.code,
                            error.message
                        );
                        if retry_queued {
                            if !has_visible_items {
                                service.conversation.set(ConversationState::Loading);
                            }
                        } else if has_visible_items && pass_mode == TimelineReloadMode::Incremental
                        {
                            service.conversation.set(ConversationState::Ready);
                        } else {
                            service
                                .conversation
                                .set(ConversationState::Failed(error_text(&error)));
                        }
                    }
                    Ok(Err(_elapsed)) => {
                        // A timeout here is the page's own bound, not a
                        // transport error: log it with the mode so a stuck
                        // window is distinguishable from a broken link.
                        log::warn!(
                            "timeline load timed out: session={} mode={:?} after {:?}",
                            session_id.as_str(),
                            pass_mode,
                            OPEN_TIMEOUT
                        );
                        if retry_queued {
                            if !has_visible_items {
                                service.conversation.set(ConversationState::Loading);
                            }
                        } else if has_visible_items && pass_mode == TimelineReloadMode::Incremental
                        {
                            service.conversation.set(ConversationState::Ready);
                        } else {
                            service.conversation.set(ConversationState::Failed(
                                copy::text(
                                    "The conversation did not arrive in time.",
                                    "会话加载超时。",
                                    "工作階段載入逾時。",
                                )
                                .into(),
                            ));
                        }
                    }
                    Err(error) => {
                        if retry_queued {
                            if !has_visible_items {
                                service.conversation.set(ConversationState::Loading);
                            }
                        } else if has_visible_items && pass_mode == TimelineReloadMode::Incremental
                        {
                            service.conversation.set(ConversationState::Ready);
                        } else {
                            service.conversation.set(ConversationState::Failed(
                                format!("opening the session did not finish: {error}").into(),
                            ));
                        }
                    }
                }
                if !service.reload_dirty.replace(false) {
                    break;
                }
                pass_mode = if service.reload_full_pending.replace(false) {
                    TimelineReloadMode::Full
                } else {
                    TimelineReloadMode::Incremental
                };
            }
        });
    }

    fn fail(&self, error: &BackendError) {
        self.sending.set(false);
        self.resolving.set(false);
        self.error.set(Some(error_text(error)));
        crate::settings::haptic(nsh_core::Haptic::Notification(
            nsh_core::HapticNotification::Error,
        ));
    }

    fn fail_text(&self, message: &str) {
        self.sending.set(false);
        self.resolving.set(false);
        self.error.set(Some(message.to_owned().into()));
        crate::settings::haptic(nsh_core::Haptic::Notification(
            nsh_core::HapticNotification::Error,
        ));
    }
}

fn initial_timeline_request(session_id: VibexSessionId) -> FetchTimelineRequest {
    FetchTimelineRequest {
        session_id,
        after_sequence: None,
        before_sequence: None,
        limit: TIMELINE_LIMIT,
        max_turns: Some(MOBILE_TIMELINE_TURN_WINDOW),
        max_bytes: Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES),
    }
}

fn older_timeline_request(
    session_id: VibexSessionId,
    before_sequence: i64,
) -> FetchTimelineRequest {
    FetchTimelineRequest {
        session_id,
        after_sequence: None,
        before_sequence: Some(before_sequence),
        limit: TIMELINE_LIMIT,
        max_turns: Some(MOBILE_TIMELINE_TURN_WINDOW),
        max_bytes: Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES),
    }
}

/// Fetches one backward turn-windowed page strictly before `before_sequence`.
async fn fetch_timeline_before_raw(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
    before_sequence: i64,
) -> BackendResult<TimelinePage> {
    backend
        .fetch_timeline(older_timeline_request(session_id, before_sequence))
        .await
}

fn prepend_older_timeline_page(page: &mut TimelinePage, older: TimelinePage) -> bool {
    let Some(newer_start) = page
        .start_sequence
        .or_else(|| page.items.first().map(|item| item.sequence))
    else {
        return false;
    };
    if older.session_id != page.session_id
        || older.items.is_empty()
        || older.omitted.as_ref().is_some_and(|gap| !gap.is_empty())
        || older.items.iter().any(|item| item.sequence >= newer_start)
    {
        return false;
    }
    let mut items = older.items;
    items.append(&mut page.items);
    page.start_sequence = items.first().map(|item| item.sequence);
    page.items = items;
    // The page now opens where the older one did, so its leading end is what
    // describes the merged window. `omitted` stays with the newest page: a hole
    // it reported is in the middle of the span this read did not fill.
    page.has_older = older.has_older;
    page.starts_at_turn_start = older.starts_at_turn_start;
    page.leading_turn_start = older.leading_turn_start;
    true
}

fn count_turn_boundaries(page: &TimelinePage) -> usize {
    let user_messages = page
        .items
        .iter()
        .filter(|item| item.kind == vibex_core::TimelineItemKind::UserMessage)
        .count();
    if page.starts_at_turn_start {
        user_messages.max(1)
    } else {
        user_messages
    }
}

/// Walks a page backward (bounded) so it starts on a turn boundary and, when
/// `min_turns > 1`, carries at least `min_turns` whole turns if older history
/// exists.
async fn align_timeline_window_to_turn_start<F, Fut>(
    mut page: TimelinePage,
    min_turns: usize,
    mut fetch_before: F,
) -> TimelinePage
where
    F: FnMut(i64) -> Fut,
    Fut: std::future::Future<Output = BackendResult<TimelinePage>>,
{
    let mut pages = 0;
    while page.has_older
        && (!page.starts_at_turn_start || count_turn_boundaries(&page) < min_turns)
        && pages < MOBILE_TIMELINE_WINDOW_TURN_ALIGN_PAGES
        && page.items.len() < MOBILE_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS
    {
        let Some(start_sequence) = page
            .start_sequence
            .or_else(|| page.items.first().map(|item| item.sequence))
        else {
            break;
        };
        let Ok(older) = fetch_before(start_sequence).await else {
            break;
        };
        if !prepend_older_timeline_page(&mut page, older) {
            break;
        }
        pages += 1;
    }
    page
}

/// Fetches older turns before `before_sequence`, aligned to a turn boundary.
async fn fetch_older(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
    before_sequence: i64,
) -> BackendResult<TimelinePage> {
    let page =
        fetch_timeline_before_raw(backend.clone(), session_id.clone(), before_sequence).await?;
    Ok(align_timeline_window_to_turn_start(page, 1, |cursor| {
        fetch_timeline_before_raw(backend.clone(), session_id.clone(), cursor)
    })
    .await)
}

fn evict_oldest_entries<K, V>(map: &mut BTreeMap<K, V>, limit: usize, timestamp: impl Fn(&V) -> i64)
where
    K: Ord + Clone,
{
    while map.len() > limit {
        let oldest = map
            .iter()
            .min_by_key(|(_, value)| timestamp(value))
            .map(|(key, _)| key.clone());
        let Some(oldest) = oldest else {
            break;
        };
        map.remove(&oldest);
    }
}

fn timeline_item_is_in_progress(item: &vibex_core::TimelineItem) -> bool {
    match &item.payload {
        TimelinePayload::AgentMessage(message) => !message.is_final,
        TimelinePayload::ToolCall(tool) => matches!(
            tool.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::Command(command) => command.status == vibex_core::CommandStatus::Started,
        TimelinePayload::WebSearch(search) => matches!(
            search.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::Collaboration(collaboration) => matches!(
            collaboration.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::ImageGeneration(image) => matches!(
            image.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::PermissionRequest(request) => {
            request.status == PermissionRequestStatus::Pending
        }
        TimelinePayload::ElicitationRequest(request) => {
            request.status == ElicitationRequestStatus::Pending
        }
        TimelinePayload::UiSurface(surface) => matches!(
            surface.status,
            vibex_core::UiSurfaceStatus::Streaming | vibex_core::UiSurfaceStatus::Waiting
        ),
        _ => false,
    }
}

/// Builds a forward-delta resume plan for `model` when it is safe to preserve
/// already-loaded history and only pull items after a sequence cursor.
///
/// - Settled sessions resume strictly above `authoritative_end_sequence`.
/// - Sessions that were running, had an unfinished activity, or were flagged
///   for authoritative refetch re-read from the trailing turn's `UserMessage`
///   boundary (verifying that row's `(sequence, id)`), preserving all earlier
///   settled turns without re-downloading them.
fn build_mobile_timeline_resume_plan(
    model: &TimelineModel,
    session_id: &VibexSessionId,
    session_is_live: bool,
) -> Option<MobileTimelineResume> {
    if model.session_id.as_ref() != Some(session_id) || model.items.is_empty() {
        return None;
    }
    let earliest_active_sequence = model
        .items
        .iter()
        .find(|item| timeline_item_is_in_progress(item))
        .map(|item| item.sequence);
    let needs_boundary =
        model.needs_authoritative_refetch || session_is_live || earliest_active_sequence.is_some();
    if !needs_boundary {
        let after_sequence = model
            .authoritative_end_sequence
            .or_else(|| model.items.last().map(|item| item.sequence))?;
        return (after_sequence > 0).then_some(MobileTimelineResume {
            after_sequence,
            verify_first: None,
            max_items: MOBILE_TIMELINE_DELTA_MAX_ITEMS,
        });
    }
    let boundary_index = model
        .items
        .iter()
        .enumerate()
        .rev()
        .find(|(index, item)| {
            *index > 0
                && item.kind == vibex_core::TimelineItemKind::UserMessage
                && earliest_active_sequence.is_none_or(|active| item.sequence <= active)
        })
        .map(|(index, _)| index)?;
    let boundary = &model.items[boundary_index];
    let after_sequence = boundary.sequence.saturating_sub(1);
    if after_sequence <= 0 {
        return None;
    }
    let dropped_tail_items = model.items.len().saturating_sub(boundary_index);
    Some(MobileTimelineResume {
        after_sequence,
        verify_first: Some((boundary.sequence, boundary.id.clone())),
        max_items: MOBILE_TIMELINE_DELTA_MAX_ITEMS
            .saturating_add(dropped_tail_items)
            .min(MOBILE_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS),
    })
}

fn incremental_timeline_request(
    session_id: VibexSessionId,
    after_sequence: i64,
) -> FetchTimelineRequest {
    FetchTimelineRequest {
        session_id,
        after_sequence: Some(after_sequence.max(0)),
        before_sequence: None,
        limit: TIMELINE_LIMIT,
        max_turns: None,
        max_bytes: Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES),
    }
}

/// Fetches only items strictly above `plan.after_sequence` (bounded to a few
/// forward pages). Returns `Ok(None)` when the cached prefix cannot be verified
/// or the backlog is large enough that fetching the newest window is cheaper.
async fn fetch_timeline_delta(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
    plan: &MobileTimelineResume,
) -> BackendResult<Option<Vec<vibex_core::TimelineItem>>> {
    let mut items = Vec::new();
    let mut cursor = plan.after_sequence.max(0);
    let mut first_page = true;
    for _ in 0..MOBILE_TIMELINE_DELTA_MAX_PAGES {
        let page = backend
            .fetch_timeline(incremental_timeline_request(session_id.clone(), cursor))
            .await?;
        if page.session_id != session_id
            || page.omitted.is_some()
            || page
                .items
                .iter()
                .any(|item| item.session_id != session_id || item.sequence <= cursor)
        {
            return Ok(None);
        }
        items.extend(page.items);
        if first_page {
            first_page = false;
            if let Some((expected_seq, expected_id)) = plan.verify_first.as_ref()
                && !items
                    .first()
                    .is_some_and(|item| item.sequence == *expected_seq && item.id == *expected_id)
            {
                return Ok(None);
            }
        }
        if items.len() > plan.max_items {
            return Ok(None);
        }
        if !page.has_newer {
            return Ok(Some(items));
        }
        let Some(next) = page
            .end_sequence
            .or_else(|| items.last().map(|item| item.sequence))
            .filter(|next| *next > cursor)
        else {
            return Ok(None);
        };
        cursor = next;
    }
    Ok(None)
}

async fn fetch_timeline_incremental_or_full(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
    resume: Option<MobileTimelineResume>,
) -> BackendResult<TimelineFetchOutcome> {
    if let Some(plan) = resume
        && let Some(items) =
            fetch_timeline_delta(backend.clone(), session_id.clone(), &plan).await?
    {
        return Ok(TimelineFetchOutcome::Delta {
            after_sequence: plan.after_sequence,
            items,
        });
    }
    let page = fetch_page(backend, session_id).await?;
    Ok(TimelineFetchOutcome::Full(page))
}

/// Fetches the newest turn-windowed page of a session's timeline.
///
/// The runtime already answers a turn-windowed read: `initial_timeline_request`
/// asks for `MOBILE_TIMELINE_TURN_WINDOW` turns and the database lands the page
/// on a turn boundary, reporting it in `starts_at_turn_start`. Walking further
/// back here duplicated that work, and on a session whose newest turn alone
/// exceeds the byte budget the walk could never satisfy `min_turns`, so it
/// spent all its pages and the open timed out before the conversation appeared.
/// Older turns stay reachable through the page's own `has_older` cursor.
///
/// A session with a live turn is answered from two bands — the turns above it
/// and the newest rows of it — and the cap between them leaves the live turn's
/// middle out. That page says so through `omitted`, and it is refused here
/// rather than installed: the hole is in the middle of the page's own span, so
/// `has_older` is false while stored rows are missing and no later scroll would
/// ever ask for them. The contiguous read that replaces it cannot omit anything,
/// which is exactly the recovery the desktop's install performs.
async fn fetch_page(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
) -> BackendResult<TimelinePage> {
    let window_backend = backend.clone();
    let fetch_id = session_id.clone();
    let recovery_backend = backend;
    let recovery_id = session_id;
    fetch_newest_page(
        move || async move {
            window_backend
                .fetch_timeline(initial_timeline_request(fetch_id))
                .await
        },
        move || async move { fetch_contiguous_page(recovery_backend, recovery_id).await },
    )
    .await
}

/// [`fetch_page`]'s two reads, apart from the backend that answers them.
///
/// The turn-windowed read is asked first. A page that reports a gap in its own
/// span is refused and the contiguous read answers instead; every other page —
/// including the empty one of a brand-new session — is taken as it came.
async fn fetch_newest_page<F, Fut, R, RFut>(
    read_window: F,
    read_contiguous: R,
) -> BackendResult<TimelinePage>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = BackendResult<TimelinePage>>,
    R: FnOnce() -> RFut,
    RFut: std::future::Future<Output = BackendResult<TimelinePage>>,
{
    let page = read_window().await?;
    if page.omitted.as_ref().is_some_and(|gap| !gap.is_empty()) {
        return read_contiguous().await;
    }
    Ok(page)
}

/// Reads the newest window with no turn window, so the read cannot band it.
///
/// `max_turns: None` is what tells the store a page that skips stored rows is
/// not acceptable: the ordinary window stays anchored at the newest row and
/// pages the live turn in one contiguous run. It is asked for only as the
/// recovery from a page that reported such a hole, so the ordinary open keeps
/// its turn window.
async fn fetch_contiguous_page(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
) -> BackendResult<TimelinePage> {
    backend
        .fetch_timeline(FetchTimelineRequest {
            session_id,
            after_sequence: None,
            before_sequence: None,
            limit: TIMELINE_LIMIT,
            max_turns: None,
            max_bytes: Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES),
        })
        .await
}

/// Sends `text` (and any attachments) and reads back only the incremental
/// delta when `after_sequence` is known (falling back to a full page when
/// cold).
async fn send_and_refetch(
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
    text: String,
    attachments: Vec<MessageAttachment>,
    mentions: Vec<VibexUseMention>,
    cached_selection: Option<SessionRuntimeSelection>,
    after_sequence: Option<i64>,
) -> SendAndRefetchOutcome {
    // Reuse the session's cached desired selection when held to avoid an extra
    // round-trip before every prompt.
    let selection = match cached_selection {
        Some(selection) => selection,
        None => match backend.runtime_selection(session_id.clone()).await {
            Ok(state) => state.desired,
            Err(error) => {
                return SendAndRefetchOutcome::SendFailed {
                    error,
                    unknown_reconcile: None,
                };
            }
        },
    };
    // Send through `send_message_with_mentions` so `@Agent` and `@session`
    // mentions carry their authority-constructed routing notes and read grants;
    // when `mentions` is empty on a backend without team support, the trait's
    // default implementation falls back to `send_message`.
    let payload =
        build_human_message_request(session_id.clone(), selection, text, attachments, mentions);
    let message_idempotency_key = payload.message.message_idempotency_key.clone();
    let mutation = MutationRequest::new(payload);
    let request_id = mutation.request_id.clone();
    if let Err(error) = backend.send_message_with_mentions(mutation).await {
        let unknown_reconcile =
            is_unknown_mutation_error(&error).then_some(UnknownSendReconcileMode::Submission {
                request_id,
                message_idempotency_key,
            });
        return SendAndRefetchOutcome::SendFailed {
            error,
            unknown_reconcile,
        };
    }
    let resume = after_sequence
        .filter(|seq| *seq > 0)
        .map(|after_sequence| MobileTimelineResume {
            after_sequence,
            verify_first: None,
            max_items: MOBILE_TIMELINE_DELTA_MAX_ITEMS,
        });
    let timeline = fetch_timeline_incremental_or_full(backend, session_id, resume).await;
    SendAndRefetchOutcome::Sent { timeline }
}

async fn send_bot_and_refetch(
    bot_backend: Arc<dyn BotBackend>,
    backend: Arc<dyn AgentBackend>,
    session_id: VibexSessionId,
    request: SendBotMessageRequest,
    after_sequence: Option<i64>,
) -> SendAndRefetchOutcome {
    if let Err(error) = bot_backend.send_bot_message(request).await {
        let unknown_reconcile =
            is_unknown_mutation_error(&error).then_some(UnknownSendReconcileMode::TimelineOnly);
        return SendAndRefetchOutcome::SendFailed {
            error,
            unknown_reconcile,
        };
    }
    let resume = after_sequence
        .filter(|seq| *seq > 0)
        .map(|after_sequence| MobileTimelineResume {
            after_sequence,
            verify_first: None,
            max_items: MOBILE_TIMELINE_DELTA_MAX_ITEMS,
        });
    let timeline = fetch_timeline_incremental_or_full(backend, session_id, resume).await;
    SendAndRefetchOutcome::Sent { timeline }
}

fn timeline_outcome_items(outcome: &TimelineFetchOutcome) -> &[vibex_core::TimelineItem] {
    match outcome {
        TimelineFetchOutcome::Full(page) => &page.items,
        TimelineFetchOutcome::Delta { items, .. } => items,
    }
}

fn timeline_outcome_has_turn_after(
    outcome: &TimelineFetchOutcome,
    session_id: &str,
    baseline_sequence: Option<i64>,
) -> bool {
    timeline_outcome_items(outcome).iter().any(|item| {
        is_authoritative_turn_item(item)
            && item.session_id.as_str() == session_id
            && baseline_sequence.is_none_or(|baseline| item.sequence > baseline)
    })
}

fn timeline_outcome_has_user_message_after(
    outcome: &TimelineFetchOutcome,
    session_id: &str,
    baseline_sequence: Option<i64>,
    expected_text: &str,
) -> bool {
    timeline_outcome_items(outcome).iter().any(|item| {
        item.session_id.as_str() == session_id
            && baseline_sequence.is_none_or(|baseline| item.sequence > baseline)
            && matches!(
                &item.payload,
                TimelinePayload::UserMessage(message) if message.text == expected_text
            )
    })
}

fn build_send_agent_message_request(
    session_id: VibexSessionId,
    selection: SessionRuntimeSelection,
    text: String,
    attachments: Vec<MessageAttachment>,
    mentions: Vec<VibexUseMention>,
) -> SendAgentMessageRequest {
    let reasoning_effort = selection.reasoning_effort.clone();
    SendAgentMessageRequest {
        session_id,
        message_idempotency_key: vibex_core::RequestId::new().into_string(),
        desired_runtime: selection,
        text,
        attachments,
        mentions,
        reasoning_effort,
        correlation_id: None,
        delivery: UserMessageDelivery::Prompt,
        prompt_context: None,
        provenance: MessageProvenance::HumanInput,
    }
}

fn build_human_message_request(
    session_id: VibexSessionId,
    selection: SessionRuntimeSelection,
    text: String,
    attachments: Vec<MessageAttachment>,
    mentions: Vec<VibexUseMention>,
) -> vibex_core::HumanAgentMessageRequest {
    vibex_core::HumanAgentMessageRequest {
        mentions,
        message: build_send_agent_message_request(
            session_id,
            selection,
            text,
            attachments,
            Vec::new(),
        ),
    }
}

fn build_replace_user_message_payload(
    user_sequence: i64,
    expected_end_sequence: i64,
    session_id: VibexSessionId,
    selection: SessionRuntimeSelection,
    text: String,
    mentions: Vec<VibexUseMention>,
) -> vibex_core::ReplaceUserMessagePayload {
    vibex_core::ReplaceUserMessagePayload {
        user_sequence,
        expected_end_sequence,
        message: build_send_agent_message_request(
            session_id,
            selection,
            text,
            Vec::new(),
            mentions,
        ),
    }
}

fn worktree_operation_status_label(status: GitWorktreeOperationStatus) -> &'static str {
    match status {
        GitWorktreeOperationStatus::Pending => copy::text("Pending", "等待中", "等待中"),
        GitWorktreeOperationStatus::Queued => copy::text("Queued", "排队中", "排隊中"),
        GitWorktreeOperationStatus::Running => copy::text("Running", "运行中", "執行中"),
        GitWorktreeOperationStatus::Completed => copy::text("Completed", "已完成", "已完成"),
        GitWorktreeOperationStatus::Failed => copy::text("Failed", "失败", "失敗"),
        GitWorktreeOperationStatus::Recoverable => copy::text("Recoverable", "可恢复", "可還原"),
        GitWorktreeOperationStatus::NeedsResolution => {
            copy::text("Needs resolution", "需要解决冲突", "需要解決衝突")
        }
        GitWorktreeOperationStatus::Aborting => copy::text("Aborting", "中止中", "中止中"),
        GitWorktreeOperationStatus::NeedsAttention => {
            copy::text("Needs attention", "需要处理", "需要處理")
        }
        GitWorktreeOperationStatus::Aborted => copy::text("Aborted", "已中止", "已中止"),
        GitWorktreeOperationStatus::Unknown => copy::text("Unknown", "未知", "未知"),
    }
}

fn worktree_status_label(status: GitManagedWorktreeStatus) -> &'static str {
    match status {
        GitManagedWorktreeStatus::Active => copy::text("Active", "使用中", "使用中"),
        GitManagedWorktreeStatus::Archiving => copy::text("Archiving", "归档中", "封存中"),
        GitManagedWorktreeStatus::Archived => copy::text("Archived", "已归档", "已封存"),
        GitManagedWorktreeStatus::Restoring => copy::text("Restoring", "恢复中", "還原中"),
        GitManagedWorktreeStatus::Discarding => copy::text("Discarding", "丢弃中", "丟棄中"),
        GitManagedWorktreeStatus::Merged => copy::text("Merged", "已合并", "已合併"),
        GitManagedWorktreeStatus::Discarded => copy::text("Discarded", "已丢弃", "已丟棄"),
        GitManagedWorktreeStatus::Failed => copy::text("Failed", "失败", "失敗"),
        GitManagedWorktreeStatus::NeedsAttention => {
            copy::text("Needs attention", "需要处理", "需要處理")
        }
        GitManagedWorktreeStatus::Unknown => copy::text("Unknown", "未知", "未知"),
    }
}

fn team_phase_label(phase: DelegationTaskPhase) -> &'static str {
    match phase {
        DelegationTaskPhase::Queued => copy::text("Queued", "排队中", "排隊中"),
        DelegationTaskPhase::Starting => copy::text("Starting", "启动中", "啟動中"),
        DelegationTaskPhase::Active => copy::text("Active", "运行中", "執行中"),
        DelegationTaskPhase::AwaitingReview => copy::text("Awaiting review", "待审核", "待審核"),
        DelegationTaskPhase::Cancelling => copy::text("Cancelling", "取消中", "取消中"),
        DelegationTaskPhase::Completed => copy::text("Completed", "已完成", "已完成"),
        DelegationTaskPhase::Failed => copy::text("Failed", "失败", "失敗"),
        DelegationTaskPhase::Cancelled => copy::text("Cancelled", "已取消", "已取消"),
    }
}

fn sidebar_kind(kind: sidebar::SidebarRowKind) -> SidebarRowKind {
    match kind {
        sidebar::SidebarRowKind::Folder => SidebarRowKind::Folder,
        sidebar::SidebarRowKind::Project => SidebarRowKind::Project,
        sidebar::SidebarRowKind::Workspace => SidebarRowKind::Workspace,
        sidebar::SidebarRowKind::Group => SidebarRowKind::Group,
        sidebar::SidebarRowKind::EmptyWorkspace => SidebarRowKind::EmptyWorkspace,
        sidebar::SidebarRowKind::Session => SidebarRowKind::Session,
    }
}

fn local_sidebar_kind(kind: SidebarRowKind) -> Option<sidebar::SidebarRowKind> {
    Some(match kind {
        SidebarRowKind::Project => sidebar::SidebarRowKind::Project,
        SidebarRowKind::Workspace => sidebar::SidebarRowKind::Workspace,
        SidebarRowKind::Folder => sidebar::SidebarRowKind::Folder,
        SidebarRowKind::Group => sidebar::SidebarRowKind::Group,
        SidebarRowKind::EmptyWorkspace | SidebarRowKind::Session => return None,
    })
}

fn project_mark(appearance: Option<&SidebarProjectAppearance>) -> (ImageSrc, Hsla) {
    use vibex_mobile_ui::theme;
    let default = SidebarProjectAppearance::default();
    let appearance = appearance.unwrap_or(&default);
    macro_rules! svg {
        ($stem:literal) => {
            ImageSrc::svg_markup(include_str!(concat!(
                "../../../crates/vibex-mobile-ui/assets/icons/",
                $stem,
                ".svg"
            )))
        };
    }
    let image = if appearance.custom_logo_file.is_some() {
        svg!("image")
    } else {
        match appearance.logo {
            SidebarProjectLogo::Boxes => svg!("boxes"),
            SidebarProjectLogo::Code => svg!("code-xml"),
            SidebarProjectLogo::Terminal => svg!("file-terminal"),
            SidebarProjectLogo::Database => svg!("database"),
            SidebarProjectLogo::GitBranch => svg!("git-branch"),
            SidebarProjectLogo::Hash => svg!("hash"),
            SidebarProjectLogo::Book => svg!("book-open-text"),
            SidebarProjectLogo::Sparkles => svg!("sparkles"),
            SidebarProjectLogo::Folder => svg!("folder"),
            SidebarProjectLogo::Briefcase => svg!("briefcase"),
            SidebarProjectLogo::Box => svg!("box"),
            SidebarProjectLogo::Globe => svg!("globe"),
            SidebarProjectLogo::Server => svg!("server"),
            SidebarProjectLogo::Cpu => svg!("cpu"),
            SidebarProjectLogo::Layers => svg!("layers"),
            SidebarProjectLogo::Braces => svg!("braces"),
            SidebarProjectLogo::Rocket => svg!("rocket"),
            SidebarProjectLogo::Wrench => svg!("wrench"),
            SidebarProjectLogo::Gift => svg!("gift"),
            SidebarProjectLogo::Chart => svg!("chart-column"),
            SidebarProjectLogo::Palette => svg!("palette"),
            SidebarProjectLogo::Gauge => svg!("gauge"),
            SidebarProjectLogo::Workflow => svg!("workflow"),
            SidebarProjectLogo::Package => svg!("package"),
        }
    };
    let color = match appearance.color {
        SidebarProjectLogoColor::Neutral => theme::sidebar_text_muted(),
        SidebarProjectLogoColor::Blue => theme::accent_blue(),
        SidebarProjectLogoColor::Cyan => nsh_core::color::hsla(187.0 / 360.0, 0.86, 0.54, 1.0),
        SidebarProjectLogoColor::Green => theme::accent_green(),
        SidebarProjectLogoColor::Yellow => theme::accent_yellow(),
        SidebarProjectLogoColor::Orange => nsh_core::color::hsla(24.0 / 360.0, 0.95, 0.53, 1.0),
        SidebarProjectLogoColor::Red => theme::accent_red(),
        SidebarProjectLogoColor::Magenta => nsh_core::color::hsla(292.0 / 360.0, 0.84, 0.76, 1.0),
    };
    (image, color)
}

fn display_state(state: AgentSessionState) -> SessionState {
    match state {
        AgentSessionState::Running | AgentSessionState::Initializing => SessionState::Running,
        AgentSessionState::NeedsInput => SessionState::Waiting,
        AgentSessionState::Error => SessionState::Failed,
        _ => SessionState::Idle,
    }
}

fn is_authoritative_turn_item(item: &vibex_core::TimelineItem) -> bool {
    item.kind != vibex_core::TimelineItemKind::SystemNotice
}

fn is_placeholder_session_title(session: &AgentSession) -> bool {
    let title = session.title.trim();
    title.is_empty() || title == format!("{} session", session.agent_id)
}

fn summary(session: &AgentSession, spaces: &[WorkspaceSummary]) -> SessionSummary {
    let space = spaces
        .iter()
        .find(|space| space.workspace.id == session.workspace_id);
    let project_name = space
        .map(|space| space.project.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| session.project_id.as_str().to_owned());
    let workspace_label = space
        .and_then(|space| space.git_branch.clone())
        .filter(|branch| !branch.trim().is_empty())
        .or_else(|| {
            session
                .workspace_root
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default();
    SessionSummary {
        id: session.id.as_str().to_owned(),
        title: if session.title.trim().is_empty() {
            copy::text("New session", "新会话", "新工作階段").to_owned()
        } else {
            session.title.clone()
        },
        agent: session.agent_id.as_str().to_owned(),
        meta: age(session.updated_at_ms.max(session.last_message_at_ms)),
        state: display_state(session.display_state()),
        terminal: session.transport.is_terminal(),
        project_id: session.project_id.as_str().to_owned(),
        project_name,
        workspace_id: session.workspace_id.as_str().to_owned(),
        workspace_label,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PaletteScope {
    new_session: bool,
    session_id: Option<VibexSessionId>,
    workspace_id: Option<WorkspaceId>,
    agent_id: Option<AgentId>,
    provider_profile_id: Option<vibex_core::ProviderProfileId>,
}

impl PaletteScope {
    fn discover_request(
        &self,
        trigger: AgentCommandTrigger,
        query: Option<String>,
        limit: u32,
    ) -> AgentCommandDiscoverRequest {
        AgentCommandDiscoverRequest {
            agent_id: self.agent_id.clone(),
            provider_profile_id: self.provider_profile_id.clone(),
            session_id: self.session_id.clone(),
            workspace_id: self.workspace_id.clone(),
            trigger: Some(trigger),
            query,
            limit: Some(limit),
        }
    }
}

#[derive(Clone)]
struct NewSessionDraft {
    title: Option<String>,
    text: String,
    attachments: Vec<AttachmentItem>,
    command: Option<AgentCommandEntry>,
    mentions: Vec<VibexUseMention>,
    filing: Option<NewSessionFilingTarget>,
}

/// Builds the ordered list of project folders and session groups the
/// new-session page offers, matching desktop's `new_session_folder_choices`:
/// per project, folders in sidebar tree order (with nesting depth), followed by
/// session groups in sidebar order (indented under any parent folder).
fn filing_choices_from_organization(
    organization: &vibex_desktop_model::SidebarOrganizationState,
) -> Vec<NewSessionFilingChoice> {
    let mut project_ids = std::collections::BTreeSet::new();
    for folder in organization.folders.values() {
        if let Some(project_id) = folder.project_id.as_ref() {
            project_ids.insert(project_id.clone());
        }
    }
    for group in organization.groups.values() {
        project_ids.insert(group.project_id.clone());
    }
    let mut choices = Vec::new();
    for project_id in project_ids {
        let folders = organization.folders_for_project(&project_id);
        let mut depths = BTreeMap::new();
        for (folder_id, _) in &folders {
            let parent = organization.parent_of(
                &vibex_desktop_model::SidebarOrganizationItem::Folder(folder_id.clone()),
            );
            let depth = parent
                .as_ref()
                .and_then(|parent| depths.get(parent).copied())
                .map_or(0, |depth| depth + 1);
            depths.insert(folder_id.clone(), depth);
        }
        for (folder_id, folder) in folders {
            choices.push(NewSessionFilingChoice {
                depth: depths.get(&folder_id).copied().unwrap_or(0),
                target: NewSessionFilingTarget::Folder(folder_id),
                label: folder.name.clone(),
                project_id: project_id.clone(),
                workspace_id: folder.workspace_id.clone(),
            });
        }
        let groups = organization.groups_for_project(&project_id);
        for (group_id, group) in groups {
            let depth = organization
                .parent_of(&vibex_desktop_model::SidebarOrganizationItem::Group(
                    group_id.clone(),
                ))
                .and_then(|parent| depths.get(&parent).copied())
                .map_or(0, |depth| depth + 1);
            choices.push(NewSessionFilingChoice {
                depth,
                target: NewSessionFilingTarget::Group(group_id),
                label: group.name.clone(),
                project_id: project_id.clone(),
                workspace_id: Some(group.workspace_id.clone()),
            });
        }
    }
    choices
}

/// Stable `virtual_list` render keys adopted from a `PendingTurn` when the
/// runtime's authoritative turn replaces the optimistic placeholder rows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AdoptedTurnKeys {
    user_key: String,
    header_key: String,
    live_key: String,
    started_at_ms: i64,
}

/// A turn the page draws before the runtime has answered for it.
///
/// A session is made on the paired computer, and the reader's first message is
/// already written when the request goes out. Waiting for the answer before
/// showing anything reads as a broken app — the sheet is gone, the page is
/// empty, and nothing says work has begun. This is what the transcript shows
/// meanwhile: their message, and a working header over it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingTurn {
    /// Monotonic token so a stale send completion never tears down a newer turn.
    token: u64,
    /// The session this turn belongs to, so it is only drawn on its own page.
    session_id: String,
    /// What the reader wrote, as the bubble shows it.
    text: String,
    attachments: Vec<AttachmentItem>,
    /// The title the drawer and the conversation's header use until the
    /// runtime's own arrives. The reader's own words say more than
    /// "New session" does.
    title: String,
    /// The Agent running this turn, so the working header draws its logo right away.
    agent_id: String,
    /// Highest authoritative sequence already present before this turn was sent.
    /// Any item with a greater sequence (or any item when `None`) signals that
    /// the runtime has taken over the turn.
    baseline_sequence: Option<i64>,
    /// Drawer row state before this turn optimistically switched it to `Running`,
    /// used to roll back cleanly if the send fails before acceptance.
    previous_state: Option<SessionState>,
    started_at_ms: i64,
}

enum TerminalCommand {
    Input(String),
    Resize(u16, u16),
}

/// Runs `task` under an owner of its own, not the caller's.
///
/// Almost every write this service makes is started from a surface that is
/// about to disappear: a drawer row that opens a session, a sheet that closes
/// once the thing it made exists, a menu that dismisses on press. A task
/// spawned under that surface's owner is cancelled with it — often before its
/// first poll — while the state it was going to fill has already been set.
/// The result is a page that waits forever for work that never started.
///
/// What these tasks do belongs to the session, not to the surface that asked
/// for it, so they outlive it.
pub(crate) fn detach(task: impl std::future::Future<Output = ()> + 'static) {
    Owner::detached().run(move || {
        spawn(task);
    });
}

fn spawn_terminal_stream(
    subscribe: impl FnOnce() -> BackendResult<Box<dyn TerminalFrameSubscription>> + Send + 'static,
    output: mpsc::Sender<TerminalFrameBatch>,
) -> tokio::task::JoinHandle<BackendResult<()>> {
    crate::runtime::handle().spawn(async move {
        let mut subscription = subscribe()?;
        while let Some(batch) = subscription.next().await? {
            if output.send(batch).await.is_err() {
                break;
            }
        }
        Ok(())
    })
}

/// The sheet's row for one terminal.
fn terminal_choice(terminal: &TerminalSession) -> TerminalChoice {
    TerminalChoice {
        id: terminal.id.as_str().to_owned(),
        title: terminal.title.clone(),
        status: match terminal.status {
            TerminalStatus::Running => "running",
            TerminalStatus::Exited => "exited",
            TerminalStatus::Killed => "killed",
            TerminalStatus::Stale => "stale",
        }
        .to_owned(),
    }
}

fn push_terminal_choice(choices: &mut Vec<TerminalChoice>, terminal: &TerminalSession) {
    let choice = terminal_choice(terminal);
    if let Some(existing) = choices.iter_mut().find(|existing| existing.id == choice.id) {
        *existing = choice;
    } else {
        choices.push(choice);
    }
}

fn change_letter(kind: GitChangeKind) -> &'static str {
    match kind {
        GitChangeKind::Added => "A",
        GitChangeKind::Modified => "M",
        GitChangeKind::Deleted => "D",
        GitChangeKind::Renamed => "R",
        GitChangeKind::Copied => "C",
        GitChangeKind::TypeChanged => "T",
        GitChangeKind::Untracked => "?",
        GitChangeKind::Unmerged => "U",
        GitChangeKind::Unknown => "·",
    }
}

/// The palette rows a discovery answers with, deduplicated by id.
const COMPOSER_AGENT_REFERENCE_KEY: &str = "vibexUseAgentReference";
const COMPOSER_SELECTION_REFERENCE_KEY: &str = "vibexUseSelectionReference";
const COMPOSER_SESSION_REFERENCE_KEY: &str = "vibexUseSessionReference";
const COMPOSER_DELEGATE_NOW_KEY: &str = "vibexUseDelegateNow";

fn mention_for_entry(entry: &AgentCommandEntry) -> Option<VibexUseMention> {
    let metadata = |key: &str| {
        entry
            .metadata
            .iter()
            .find(|metadata| metadata.key == key)
            .map(|metadata| metadata.value.as_str())
    };
    if let (Some(agent_id), Some(option)) = (
        metadata(COMPOSER_AGENT_REFERENCE_KEY),
        metadata(COMPOSER_SELECTION_REFERENCE_KEY),
    ) {
        let agent_id = AgentId::parse(agent_id).ok()?;
        let option = VibexUseRef::parse(option)?;
        return Some(VibexUseMention::agent(
            &agent_id,
            &option,
            Some(entry.label.as_str()),
        ));
    }
    if let Some(session) = metadata(COMPOSER_SESSION_REFERENCE_KEY) {
        let reference = VibexUseRef::parse(session)?;
        let session_id = reference.session_id()?;
        return Some(VibexUseMention::session(
            &session_id,
            Some(entry.label.as_str()),
        ));
    }
    None
}

fn armed_mentions_matching(
    armed: &[(String, VibexUseMention)],
    text: &str,
) -> Vec<VibexUseMention> {
    armed
        .iter()
        .filter(|(insertion, _)| {
            let needle = insertion.trim();
            !needle.is_empty() && text.contains(needle)
        })
        .map(|(_, mention)| mention.clone())
        .collect()
}

fn matching_armed_command(
    armed: Option<&AgentCommandEntry>,
    text: &str,
) -> Option<AgentCommandEntry> {
    let command = armed?;
    let (name, _) = parse_slash_command_invocation(text)?;
    command
        .command_name
        .as_deref()
        .is_none_or(|candidate| candidate == name)
        .then(|| command.clone())
}

fn parse_slash_command_invocation(text: &str) -> Option<(String, Option<String>)> {
    let rest = text.trim().strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next()?.trim();
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let arguments = parts
        .next()
        .map(str::trim)
        .filter(|arguments| !arguments.is_empty())
        .map(str::to_owned);
    Some((name.to_owned(), arguments))
}

fn command_entries(discovery: vibex_core::AgentCommandDiscovery) -> Vec<CommandEntry> {
    let mut entries = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for entry in discovery
        .response
        .entries
        .into_iter()
        .chain(discovery.quick_phrases)
        .chain(discovery.delegation_entries)
        .chain(discovery.session_entries)
    {
        if entry
            .metadata
            .iter()
            .any(|metadata| metadata.key == COMPOSER_DELEGATE_NOW_KEY)
        {
            continue;
        }
        if seen.insert(entry.id.clone()) {
            entries.push(CommandEntry {
                id: entry.id,
                label: entry.label,
                description: entry
                    .description
                    .or(entry.reference_path)
                    .unwrap_or_default(),
                insertion: entry.insertion_text,
            });
        }
    }
    entries
}

/// What a palette should show when its prefix is typed again.
///
/// The screen empties a palette's list the moment the draft stops looking like
/// that prefix, and the service reads the catalogue once per session. So a
/// prefix the reader deleted and retyped has to be served from the read
/// already made: `None` means there is nothing to refill from, and the palette
/// stays shut — the bug this answers.
fn refill_palette(held: &[CommandEntry], shown: &[CommandEntry]) -> Option<Vec<CommandEntry>> {
    (!held.is_empty() && shown.is_empty()).then(|| held.to_vec())
}

/// The card the phone shows for a pending question.
fn pending_question(request: &ElicitationRequest) -> PendingQuestion {
    PendingQuestion {
        request_id: request.id.as_str().to_owned(),
        title: request
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| copy::text("A question", "一个问题", "一個問題").to_owned()),
        message: request
            .description
            .clone()
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| request.message.clone()),
        fields: request.fields.iter().filter_map(question_field).collect(),
    }
}

fn question_field(field: &ElicitationField) -> Option<QuestionField> {
    let kind = match &field.kind {
        ElicitationFieldKind::Text {
            default, options, ..
        } if !options.is_empty() => QuestionFieldKind::Choice {
            options: options
                .iter()
                .map(|option| QuestionOption {
                    value: option.value.clone(),
                    label: option.title.clone(),
                })
                .collect(),
            default: default.clone(),
        },
        ElicitationFieldKind::Text { default, .. } => QuestionFieldKind::Text {
            default: default.clone(),
        },
        ElicitationFieldKind::Number { default, .. } => QuestionFieldKind::Text {
            default: default.clone(),
        },
        ElicitationFieldKind::Integer { default, .. } => QuestionFieldKind::Text {
            default: default.map(|value| value.to_string()),
        },
        ElicitationFieldKind::Boolean { default } => {
            QuestionFieldKind::Boolean { default: *default }
        }
        ElicitationFieldKind::MultiSelect {
            options, default, ..
        } => QuestionFieldKind::Multi {
            options: options
                .iter()
                .map(|option| QuestionOption {
                    value: option.value.clone(),
                    label: option.title.clone(),
                })
                .collect(),
            default: default.clone(),
        },
        // A schema the phone cannot draw is left out rather than guessed at.
        ElicitationFieldKind::Unsupported { .. } => return None,
    };
    Some(QuestionField {
        id: field.id.clone(),
        title: field.title.clone(),
        description: field.description.clone(),
        required: field.required,
        kind,
    })
}

/// The typed answers a question's fields expect.
fn answers_for(
    request: &ElicitationRequest,
    answers: &[(String, QuestionAnswer)],
) -> Result<BTreeMap<String, ElicitationAnswerValue>, String> {
    let mut typed = BTreeMap::new();
    for field in &request.fields {
        let answer = answers
            .iter()
            .find(|(id, _)| id == &field.id)
            .map(|(_, answer)| answer);
        let value = match (&field.kind, answer) {
            (ElicitationFieldKind::Text { .. }, Some(QuestionAnswer::Text(text))) => {
                ElicitationAnswerValue::String(text.clone())
            }
            (ElicitationFieldKind::Number { .. }, Some(QuestionAnswer::Text(text))) => {
                ElicitationAnswerValue::Number(text.clone())
            }
            (ElicitationFieldKind::Integer { .. }, Some(QuestionAnswer::Text(text))) => {
                let value = text
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("`{}` is not a whole number.", field.title))?;
                ElicitationAnswerValue::Integer(value)
            }
            (ElicitationFieldKind::Boolean { .. }, Some(QuestionAnswer::Boolean(value))) => {
                ElicitationAnswerValue::Boolean(*value)
            }
            (ElicitationFieldKind::MultiSelect { .. }, Some(QuestionAnswer::Texts(values))) => {
                ElicitationAnswerValue::StringArray(values.clone())
            }
            (ElicitationFieldKind::Unsupported { .. }, _) => continue,
            (_, None) if !field.required => continue,
            _ => return Err(format!("`{}` needs an answer.", field.title)),
        };
        typed.insert(field.id.clone(), value);
    }
    Ok(typed)
}

/// The card the phone shows for a pending request.
fn permission_pending(request: &PermissionRequest) -> PendingPermission {
    let options = if request.response_options.is_empty() {
        request
            .allowed_responses
            .iter()
            .map(|kind| PermissionOption {
                id: format!("{kind:?}"),
                label: default_option_label(*kind).to_owned(),
                choice: choice_of(*kind),
            })
            .collect()
    } else {
        request
            .response_options
            .iter()
            .map(|option| PermissionOption {
                id: option.option_id.clone(),
                label: option.label.clone(),
                choice: choice_of(option.response),
            })
            .collect()
    };
    let locale = copy::language().locale();
    PendingPermission {
        request_id: request.id.as_str().to_owned(),
        title: vibex_ui::permission_copy::localize_permission_title(locale, &request.title)
            .unwrap_or_else(|| request.title.clone()),
        details: request
            .details
            .iter()
            .map(|detail| {
                let label = vibex_ui::permission_copy::localize_permission_detail_label(
                    locale,
                    &detail.label,
                );
                if detail.value.trim().is_empty() {
                    label
                } else {
                    let value = vibex_ui::permission_copy::localize_permission_detail_value(
                        locale,
                        &detail.value,
                    );
                    format!("{label}: {value}")
                }
            })
            .take(6)
            .collect(),
        options,
    }
}

fn choice_of(response: PermissionResponseKind) -> PermissionChoice {
    match response {
        PermissionResponseKind::Approve => PermissionChoice::Allow,
        PermissionResponseKind::AlwaysAllowForSession => PermissionChoice::AlwaysAllow,
        PermissionResponseKind::Deny => PermissionChoice::Deny,
    }
}

fn default_option_label(response: PermissionResponseKind) -> &'static str {
    match response {
        PermissionResponseKind::Approve => copy::text("Allow", "允许", "允許"),
        PermissionResponseKind::AlwaysAllowForSession => {
            copy::text("Always allow", "本会话始终允许", "本工作階段一律允許")
        }
        PermissionResponseKind::Deny => copy::text("Deny", "拒绝", "拒絕"),
    }
}

fn image_mime(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "image/jpeg",
    }
}

fn load_pins() -> Vec<String> {
    Storage::get_item(PINS_KEY)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn queued_views(
    snapshot: &RemoteSidebarOrganizationSnapshot,
    session_id: &str,
) -> Vec<QueuedMessageView> {
    snapshot
        .queued_sends
        .iter()
        .filter(|message| message.session_id == session_id)
        .map(|message| QueuedMessageView {
            id: message.message_id,
            text: message.text.clone(),
            attachment_count: message.attachments.len(),
            scheduled_at_ms: message.scheduled_at_ms,
        })
        .collect()
}

/// The cached transcript windows kept on this phone.
fn load_timeline_cache() -> BTreeMap<String, CachedTimeline> {
    Storage::get_item(TIMELINE_CACHE_KEY)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The per-session composer drafts kept on this phone.
fn swap_attachment_draft(
    drafts: &mut BTreeMap<String, Vec<AttachmentItem>>,
    previous: Option<&str>,
    next: &str,
    attachments: Vec<AttachmentItem>,
) -> Vec<AttachmentItem> {
    if let Some(previous) = previous {
        if attachments.is_empty() {
            drafts.remove(previous);
        } else {
            drafts.insert(previous.to_owned(), attachments);
        }
    }
    drafts.remove(next).unwrap_or_default()
}

fn load_drafts() -> BTreeMap<String, String> {
    Storage::get_item(DRAFTS_KEY)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn plan_view(items: &[vibex_core::TimelineItem]) -> Option<PlanView> {
    let plan = items.iter().rev().find_map(|item| match &item.payload {
        TimelinePayload::Plan(plan) => Some(plan),
        _ => None,
    })?;
    let steps = plan
        .steps
        .iter()
        .map(|step| PlanStepView {
            title: step.title.clone(),
            state: match step.status {
                PlanStepStatus::Pending => PlanStepState::Pending,
                PlanStepStatus::Running => PlanStepState::Running,
                PlanStepStatus::Completed => PlanStepState::Completed,
                PlanStepStatus::Failed => PlanStepState::Failed,
            },
        })
        .collect::<Vec<_>>();
    let completed = steps
        .iter()
        .filter(|step| step.state == PlanStepState::Completed)
        .count();
    let current = steps
        .iter()
        .position(|step| step.state == PlanStepState::Running)
        .unwrap_or(completed)
        .min(steps.len().saturating_sub(1));
    Some(PlanView {
        title: plan.title.clone(),
        steps,
        completed,
        current,
    })
}

fn goal_view(items: &[vibex_core::TimelineItem]) -> Option<GoalView> {
    let payload = items.iter().rev().find_map(|item| match &item.payload {
        TimelinePayload::Goal(payload) => Some(payload),
        _ => None,
    })?;
    payload
        .goal
        .as_ref()
        .map(|goal| goal_view_from_snapshot_with_actions(goal, &payload.actions))
}

fn goal_view_from_snapshot(goal: &vibex_core::GoalSnapshot) -> Option<GoalView> {
    Some(goal_view_from_snapshot_with_actions(goal, &[]))
}

fn goal_view_from_snapshot_with_actions(
    goal: &vibex_core::GoalSnapshot,
    actions: &[GoalAction],
) -> GoalView {
    let can_clear = actions.contains(&GoalAction::Clear);
    let progress = match (goal.tokens_used, goal.token_budget) {
        (Some(used), Some(budget)) if budget > 0 => Some(format!("{used} / {budget} tokens")),
        (Some(used), _) => Some(format!("{used} tokens")),
        _ => goal
            .time_used_seconds
            .map(|seconds| format!("{}m", seconds / 60)),
    };
    GoalView {
        objective: goal.objective.clone(),
        phase: match goal.phase {
            GoalPhase::Active => GoalPhaseView::Active,
            GoalPhase::Paused => GoalPhaseView::Paused,
            GoalPhase::Blocked => GoalPhaseView::Blocked,
            GoalPhase::UsageLimited => GoalPhaseView::UsageLimited,
            GoalPhase::BudgetLimited => GoalPhaseView::BudgetLimited,
            GoalPhase::Complete => GoalPhaseView::Complete,
            GoalPhase::Unknown => GoalPhaseView::Unknown,
        },
        progress,
        can_pause: goal.phase == GoalPhase::Active && actions.contains(&GoalAction::Pause),
        can_resume: goal.phase == GoalPhase::Paused && actions.contains(&GoalAction::Resume),
        can_clear,
    }
}

fn token_usage_view(usage: AgentTokenUsage) -> TokenUsageView {
    let percent = match (
        usage.context_window_used_tokens,
        usage.context_window_size_tokens,
    ) {
        (Some(used), Some(size)) if size > 0 => {
            Some(((used.saturating_mul(100) / size).min(100)) as u8)
        }
        _ => None,
    };
    TokenUsageView {
        percent,
        used: usage.context_window_used_tokens.unwrap_or_default(),
        size: usage.context_window_size_tokens.unwrap_or_default(),
        input: usage.input_tokens.unwrap_or_default(),
        output: usage.output_tokens.unwrap_or_default(),
    }
}

/// The lines an edit added and removed, counted from its unified diff.
///
/// A file operation's patch is the only thing on the row that says how much it
/// touched, so the count is read from it rather than from the file snapshots:
/// those are not kept, and a row whose operation left no patch has no count to
/// show. Header lines (`+++`, `---`) are the diff's own, not the file's.
fn patch_line_counts(payload: Option<&TimelinePayload>) -> Option<(u32, u32)> {
    let Some(TimelinePayload::FileOperation(operation)) = payload else {
        return None;
    };
    let patch = operation.canonical_patch()?;
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in patch.text.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added = added.saturating_add(1);
        } else if line.starts_with('-') {
            removed = removed.saturating_add(1);
        }
    }
    (added > 0 || removed > 0).then_some((added, removed))
}

/// How a user message reached its turn, when it was not an ordinary prompt.
///
/// The bubble wears this as a glyph on its lower edge; a prompt needs no mark,
/// so it answers `None`.
/// The provider, account or route a runtime selection draws from.
///
/// The picker groups by this: a flat list of every model says nothing about
/// where each one comes from, and a reader choosing a model is choosing a
/// source as much as a name.
struct RuntimeViews {
    summary: Option<RuntimeSummaryView>,
    options: Vec<RuntimeOptionView>,
    reasoning: Vec<RuntimeChoiceView>,
    modes: Vec<RuntimeChoiceView>,
    features: Vec<RuntimeFeatureView>,
}

fn build_runtime_views(
    selection: Option<&SessionRuntimeSelection>,
    options: &[SessionRuntimeOption],
    prefs: Option<&RuntimePreferences>,
) -> RuntimeViews {
    let matches_model = |option: &SessionRuntimeOption| {
        selection.is_some_and(|selection| {
            let candidate = &option.selection;
            candidate.agent_id == selection.agent_id
                && candidate.auth_source == selection.auth_source
                && candidate.model == selection.model
        })
    };
    let option = selection.and_then(|_| options.iter().find(|option| matches_model(option)));
    let summary = selection.map(|selection| {
        let model = match &selection.model {
            RuntimeModelSelection::Explicit { model_id } => model_id.clone(),
            _ => copy::text("Default", "默认", "預設").to_owned(),
        };
        // The chip's mark is the model's own brand, so a session left on the
        // Agent's default still has to name a model to draw: the option the
        // catalogue matched answers with the model the Agent would run, and
        // only when no option matches does the id stay empty (the mark then
        // falls back to the Agent's, then to the sparkle).
        let model_id = option
            .and_then(|option| option.selection.model.model_id())
            .or_else(|| selection.model.model_id())
            .unwrap_or_default()
            .to_owned();
        let reasoning_label = selection
            .reasoning_effort
            .as_ref()
            .map(|value| {
                option
                    .and_then(|option| {
                        option
                            .reasoning_efforts
                            .iter()
                            .find(|candidate| &candidate.value == value)
                            .map(|candidate| {
                                candidate
                                    .label
                                    .clone()
                                    .unwrap_or_else(|| candidate.value.clone())
                            })
                    })
                    .unwrap_or_else(|| value.clone())
            })
            .unwrap_or_else(|| copy::text("Default", "默认", "預設").to_owned());
        let mode_label = selection
            .mode_id
            .as_ref()
            .map(|value| {
                option
                    .and_then(|option| {
                        option
                            .modes
                            .iter()
                            .find(|candidate| &candidate.value == value)
                            .map(|candidate| {
                                candidate
                                    .label
                                    .clone()
                                    .unwrap_or_else(|| candidate.value.clone())
                            })
                    })
                    .unwrap_or_else(|| value.clone())
            })
            .unwrap_or_else(|| copy::text("Default", "默认", "預設").to_owned());
        RuntimeSummaryView {
            agent_id: selection.agent_id.as_str().to_owned(),
            agent: option
                .map(|option| option.agent_label.clone())
                .unwrap_or_else(|| selection.agent_id.as_str().to_owned()),
            model_id,
            model: option
                .map(|option| option.model_label.clone())
                .unwrap_or(model),
            reasoning: reasoning_label,
            mode: mode_label,
            options_set: !selection.config_values.is_empty(),
            reasoning_set: selection.reasoning_effort.is_some(),
            mode_set: selection.mode_id.is_some(),
            // Before the catalogue arrives (`options.is_empty()`), treat the
            // session's own selection as available so the chip does not flash
            // an unavailable warning color on arrival.
            available: if options.is_empty() {
                true
            } else {
                option.is_some_and(|option| {
                    option.availability == RuntimeOptionAvailability::Available
                })
            },
        }
    });
    let preferred_indices: std::collections::BTreeSet<usize> = if let Some(prefs) = prefs {
        let mut seen_agents = std::collections::BTreeSet::new();
        let mut indices = std::collections::BTreeSet::new();
        for opt in options {
            if seen_agents.insert(opt.selection.agent_id.clone())
                && let Some(index) =
                    prefs.preferred_option_index_for_agent(options, &opt.selection.agent_id)
            {
                indices.insert(index);
            }
        }
        indices
    } else {
        std::collections::BTreeSet::new()
    };
    let option_views = options
        .iter()
        .enumerate()
        .map(|(index, option)| RuntimeOptionView {
            id: index.to_string(),
            agent_id: option.selection.agent_id.as_str().to_owned(),
            agent: option.agent_label.clone(),
            model: option.model_label.clone(),
            // The provider name lives on the outer fold header rather than
            // repeating under every model inside it.
            detail: String::new(),
            selected: matches_model(option),
            preferred: preferred_indices.contains(&index),
            available: option.availability == RuntimeOptionAvailability::Available,
            // The provider, account or route this option draws from: what the
            // picker groups by, so a reader sees which models come from where
            // instead of one flat list.
            source_key: runtime_source_key(&option.selection.auth_source),
            source_label: runtime_source_label(
                &option.selection.auth_source,
                &option.auth_source_label,
            ),
            model_id: option
                .selection
                .model
                .model_id()
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    let reasoning = match (selection, option) {
        (Some(selection), Some(option)) if !option.reasoning_efforts.is_empty() => {
            let mut choices = vec![RuntimeChoiceView {
                value: "default".to_owned(),
                label: copy::text("Default", "默认", "預設").to_owned(),
                selected: selection.reasoning_effort.is_none(),
            }];
            choices.extend(option.reasoning_efforts.iter().map(|candidate| {
                RuntimeChoiceView {
                    value: candidate.value.clone(),
                    label: candidate
                        .label
                        .clone()
                        .unwrap_or_else(|| candidate.value.clone()),
                    selected: selection.reasoning_effort.as_deref()
                        == Some(candidate.value.as_str()),
                }
            }));
            choices
        }
        _ => Vec::new(),
    };
    let modes = match (selection, option) {
        (Some(selection), Some(option)) if !option.modes.is_empty() => {
            let mut choices = vec![RuntimeChoiceView {
                value: "default".to_owned(),
                label: copy::text("Default", "默认", "預設").to_owned(),
                selected: selection.mode_id.is_none(),
            }];
            choices.extend(option.modes.iter().map(|candidate| {
                RuntimeChoiceView {
                    value: candidate.value.clone(),
                    label: candidate
                        .label
                        .clone()
                        .unwrap_or_else(|| candidate.value.clone()),
                    selected: selection.mode_id.as_deref() == Some(candidate.value.as_str()),
                }
            }));
            choices
        }
        _ => Vec::new(),
    };
    let features = match (selection, option) {
        (Some(selection), Some(option)) => option
            .features
            .iter()
            .filter(|feature| feature.kind != SessionRuntimeFeatureKind::String)
            .map(|feature| {
                let current = selection
                    .config_values
                    .get(&feature.id)
                    .cloned()
                    .or_else(|| {
                        feature
                            .current_value
                            .as_ref()
                            .map(|value| value.value.clone())
                    })
                    .or_else(|| {
                        feature
                            .default_value
                            .as_ref()
                            .map(|value| value.value.clone())
                    });
                RuntimeFeatureView {
                    id: feature.id.clone(),
                    label: feature.label.clone(),
                    detail: feature.description.clone().unwrap_or_default(),
                    toggle: feature.kind == SessionRuntimeFeatureKind::Toggle,
                    explicit_value: selection.config_values.get(&feature.id).cloned(),
                    values: feature
                        .values
                        .iter()
                        .map(|value| RuntimeChoiceView {
                            value: value.value.clone(),
                            label: value.label.clone().unwrap_or_else(|| value.value.clone()),
                            selected: current.as_deref() == Some(value.value.as_str()),
                        })
                        .collect(),
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    RuntimeViews {
        summary,
        options: option_views,
        reasoning,
        modes,
        features,
    }
}

fn runtime_source_key(source: &vibex_core::RuntimeAuthSource) -> String {
    match source {
        vibex_core::RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => format!("provider:{}", provider_profile_id.as_str()),
        vibex_core::RuntimeAuthSource::AgentAccount { auth_context_id } => {
            format!("account:{}", auth_context_id.as_str())
        }
        vibex_core::RuntimeAuthSource::ModelRoute { model_route_id } => {
            format!("route:{}", model_route_id.as_str())
        }
    }
}

/// The reader-facing name of a runtime auth source for fold headers and lists.
///
/// Matches desktop and GPUI mobile: an Agent account is localized by kind, and
/// a provider profile or route group keeps the name its owner gave it without
/// falling back to a raw id.
fn runtime_source_label(source: &vibex_core::RuntimeAuthSource, raw_label: &str) -> String {
    match source {
        vibex_core::RuntimeAuthSource::AgentAccount { .. } => {
            copy::text("Agent account", "Agent 账户", "Agent 帳戶").to_owned()
        }
        vibex_core::RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => {
            let label = raw_label.trim();
            if label.is_empty() || label == provider_profile_id.as_str() {
                copy::text("Provider", "供应商", "供應商").to_owned()
            } else {
                raw_label.to_owned()
            }
        }
        vibex_core::RuntimeAuthSource::ModelRoute { model_route_id } => {
            let label = raw_label.trim();
            if label.is_empty() || label == model_route_id.as_str() {
                copy::text("Route group", "路由组", "路由組").to_owned()
            } else {
                raw_label.to_owned()
            }
        }
    }
}

/// Whether a failed card submission can never succeed on a retry.
///
/// A card outlives its provider callback: the request row is durable, the
/// callback is not. Once the process that raised it is gone — the turn failed,
/// the runtime was replaced, another device answered it first — the runtime
/// answers every press with one of these codes. Retrying only repeats the
/// failure, so the card is retired and the transcript re-read instead.
fn card_is_gone(error: &BackendError) -> bool {
    matches!(
        error.code.as_str(),
        "acp_elicitation_process_missing"
            | "acp_permission_process_missing"
            | "acp_elicitation_attachment_mismatch"
            | "elicitation_request_not_pending"
            | "permission_request_not_pending"
            | "agent_elicitation_not_pending"
            | "elicitation_request_not_found"
            | "permission_request_not_found"
    )
}

/// The requests the transcript already carries an answer for.
///
/// Answering appends a resolution row rather than rewriting the request's own,
/// so a request answered on another device stays `pending` in the row it was
/// projected from. A client that reads only the request keeps drawing a card
/// the runtime has already taken, and every press on it comes back as "no
/// longer pending".
fn answered_requests(items: &[vibex_core::TimelineItem]) -> std::collections::HashSet<String> {
    items
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::PermissionResolution(resolution) => {
                Some(resolution.request_id.as_str().to_owned())
            }
            TimelinePayload::ElicitationResolution(resolution) => {
                Some(resolution.request_id.as_str().to_owned())
            }
            _ => None,
        })
        .collect()
}

fn delivery_of(payload: Option<&TimelinePayload>) -> Option<MessageDelivery> {
    let Some(TimelinePayload::UserMessage(message)) = payload else {
        return None;
    };
    match message.delivery {
        UserMessageDelivery::Prompt => None,
        UserMessageDelivery::Steer => Some(MessageDelivery::Steer),
        UserMessageDelivery::Resend => Some(MessageDelivery::Resend),
    }
}

/// The one-line status a permission or question row carries.
fn row_meta(payload: Option<&TimelinePayload>) -> String {
    let Some(payload) = payload else {
        return String::new();
    };
    match payload {
        // A delivery is not a line of status text: the bubble wears a glyph
        // for it on its lower edge, as the desktop draws it, so the row does
        // not carry a sentence about itself above the message.
        TimelinePayload::UserMessage(_) => String::new(),
        TimelinePayload::PermissionRequest(request) => match request.status {
            PermissionRequestStatus::Pending => {
                copy::text("Pending", "待确认", "待確認").to_owned()
            }
            PermissionRequestStatus::Approved => {
                copy::text("Allowed", "已允许", "已允許").to_owned()
            }
            PermissionRequestStatus::Denied => copy::text("Denied", "已拒绝", "已拒絕").to_owned(),
            PermissionRequestStatus::Expired => {
                copy::text("Expired", "已过期", "已過期").to_owned()
            }
        },
        TimelinePayload::PermissionResolution(resolution) => match resolution.response {
            PermissionResponseKind::Approve => copy::text("Allowed", "已允许", "已允許").to_owned(),
            PermissionResponseKind::AlwaysAllowForSession => {
                copy::text("Allowed for session", "本会话允许", "本工作階段允許").to_owned()
            }
            PermissionResponseKind::Deny => copy::text("Denied", "已拒绝", "已拒絕").to_owned(),
        },
        TimelinePayload::ElicitationRequest(request) => match request.status {
            ElicitationRequestStatus::Pending => {
                copy::text("Pending", "待回答", "待回答").to_owned()
            }
            ElicitationRequestStatus::Accepted => {
                copy::text("Answered", "已回答", "已回答").to_owned()
            }
            ElicitationRequestStatus::Declined => {
                copy::text("Declined", "已拒绝", "已拒絕").to_owned()
            }
            ElicitationRequestStatus::Cancelled => {
                copy::text("Cancelled", "已取消", "已取消").to_owned()
            }
        },
        TimelinePayload::ElicitationResolution(resolution) => match resolution.action {
            ElicitationResolutionAction::Accept => {
                copy::text("Answered", "已回答", "已回答").to_owned()
            }
            ElicitationResolutionAction::Decline => {
                copy::text("Declined", "已拒绝", "已拒絕").to_owned()
            }
            _ => String::new(),
        },
        TimelinePayload::UiSurface(surface) => match surface.status {
            vibex_core::UiSurfaceStatus::Streaming => {
                copy::text("Updating", "更新中", "更新中").to_owned()
            }
            vibex_core::UiSurfaceStatus::Waiting => {
                copy::text("Waiting", "待输入", "待輸入").to_owned()
            }
            vibex_core::UiSurfaceStatus::Active => copy::text("Active", "活跃", "活躍").to_owned(),
            vibex_core::UiSurfaceStatus::Settled => {
                copy::text("Submitted", "已提交", "已提交").to_owned()
            }
            vibex_core::UiSurfaceStatus::Dismissed => {
                copy::text("Dismissed", "已关闭", "已關閉").to_owned()
            }
            vibex_core::UiSurfaceStatus::Error => copy::text("Error", "错误", "錯誤").to_owned(),
        },
        TimelinePayload::UiSurfaceAction(action) => match action.action {
            vibex_core::UiResolutionKind::Submit | vibex_core::UiResolutionKind::Action => {
                copy::text("Submitted", "已提交", "已提交").to_owned()
            }
            vibex_core::UiResolutionKind::Dismiss => {
                copy::text("Dismissed", "已关闭", "已關閉").to_owned()
            }
        },
        _ => String::new(),
    }
}

/// The attachments a user row carried, from the items behind it.
fn row_attachments(row: &TimelineRow, payload: Option<&TimelinePayload>) -> Vec<AttachmentItem> {
    let Some(TimelinePayload::UserMessage(message)) = payload else {
        return Vec::new();
    };
    message
        .attachments
        .iter()
        .enumerate()
        .map(|(index, attachment)| AttachmentItem {
            id: format!("{}:{index}", row.id),
            label: attachment.display_label().to_owned(),
            mime_type: attachment.mime_type.clone().unwrap_or_default(),
            uri: attachment.uri.clone().unwrap_or_default(),
        })
        .collect()
}

fn process_header(turn: &TimelineConversationTurn, agent: &str) -> TimelineEntry {
    let finished = activity::turn_finished(turn);
    TimelineEntry {
        id: format!("turn-header:{}", turn.id),
        kind: EntryKind::ProcessHeader,
        streaming: !finished,
        turn_id: turn.id.clone(),
        started_at_ms: turn.started_at_ms,
        ended_at_ms: turn.ended_at_ms.unwrap_or(0),
        complete: finished,
        // The working header leads with the Agent's own mark, as the desktop's
        // does, so a turn reads as run by the Agent it names.
        agent: agent.to_owned(),
        ..TimelineEntry::default()
    }
}

fn changes_entry(turn: &TimelineConversationTurn, files: Vec<TurnFileChange>) -> TimelineEntry {
    TimelineEntry {
        id: format!("turn-changes:{}", turn.id),
        kind: EntryKind::Changes,
        title: format!(
            "{} {}",
            files.len(),
            if files.len() == 1 {
                copy::text("file changed", "个文件已更改", "個檔案已變更")
            } else {
                copy::text("files changed", "个文件已更改", "個檔案已變更")
            }
        ),
        changed_files: files,
        turn_id: turn.id.clone(),
        ..TimelineEntry::default()
    }
}

fn turn_file_change(
    row: &TimelineRow,
    payload: Option<&TimelinePayload>,
) -> Option<TurnFileChange> {
    use vibex_core::FileOperationKind;
    let derived;
    let operation = match payload? {
        TimelinePayload::FileOperation(operation) => operation,
        TimelinePayload::ToolCall(tool) => {
            derived = tool_detail::file_operation(tool)?;
            &derived
        }
        _ => return None,
    };
    (operation.operation != FileOperationKind::Read && !operation.path.trim().is_empty()).then(
        || TurnFileChange {
            path: operation.path.clone(),
            row_id: row.id.clone(),
            deleted: operation.operation == FileOperationKind::Delete,
        },
    )
}

/// What a running turn is doing, as the desktop's own phases name it.
///
/// The row at the foot of a live transcript says the turn's phase rather than
/// one fixed word: a turn that is thinking, calling a tool and writing its
/// answer are three different things to wait for, and a row that always said
/// the same word said none of them.
fn live_turn_phase(turn: &TimelineConversationTurn) -> &'static str {
    if turn.pending_permission {
        return copy::text("Waiting for approval", "等待确认", "等待確認");
    }
    // The newest row still streaming is what the turn is doing now; a turn with
    // none has not started its first step yet.
    let latest = turn
        .conclusion_row
        .iter()
        .chain(turn.process_rows.iter().rev())
        .find(|row| row.streaming);
    match latest.map(|row| row.kind) {
        Some(TimelineRowKind::AgentMessage) => copy::text("Generating", "生成中", "生成中"),
        Some(
            TimelineRowKind::ToolCall
            | TimelineRowKind::Command
            | TimelineRowKind::FileOperation
            | TimelineRowKind::WebSearch
            | TimelineRowKind::Collaboration
            | TimelineRowKind::ImageGeneration,
        ) => copy::text("Calling tool", "调用工具", "呼叫工具"),
        Some(TimelineRowKind::Reasoning) => copy::text("Thinking", "思考中", "思考中"),
        Some(_) | None if turn.live_status.is_some() => copy::text("Thinking", "思考中", "思考中"),
        Some(_) | None => copy::text("Preparing", "准备中", "準備中"),
    }
}

fn live_turn_entry(turn: &TimelineConversationTurn) -> TimelineEntry {
    TimelineEntry {
        id: format!("turn-live:{}", turn.id),
        kind: EntryKind::Generating,
        title: copy::text("Agent", "Agent", "Agent").to_owned(),
        // The runtime's own line while it has one, the phase otherwise: the
        // row is the surface that says work is still arriving, so it closes
        // the wording with the one ellipsis its indicator wears.
        body: match turn.live_status.as_deref().map(str::trim) {
            Some(activity) if !activity.is_empty() => activity.to_owned(),
            _ => format!("{}…", live_turn_phase(turn)),
        },
        meta: String::new(),
        streaming: true,
        turn_id: turn.id.clone(),
        expanded: false,
        expandable: false,
        attachments: Vec::new(),
        last_sequence: turn.process_rows.last().map_or(0, |row| row.last_sequence),
        started_at_ms: turn.started_at_ms,
        ended_at_ms: turn.ended_at_ms.unwrap_or(0),
        complete: false,
        ..TimelineEntry::default()
    }
}

fn row_payload<'a>(
    row: &TimelineRow,
    items: &'a [vibex_core::TimelineItem],
) -> Option<&'a TimelinePayload> {
    row_item(row, items).map(|item| &item.payload)
}

/// The emoji the Agent set on a message, read from the notice it left.
///
/// The Agent answers a message with a reaction through its own tool; the
/// runtime records that as a system notice whose correlation id names the
/// message it was set on. The newest one wins, so a message the Agent reacted
/// to twice shows the mark it was left with.
fn user_message_reaction(
    item_ids: &[String],
    items: &[vibex_core::TimelineItem],
) -> Option<SharedString> {
    use vibex_core::{TimelinePayload, VIBEX_USE_REACTION_CORRELATION_PREFIX};
    items
        .iter()
        .filter_map(|item| {
            let TimelinePayload::SystemNotice(notice) = &item.payload else {
                return None;
            };
            let target = item
                .provider_correlation_id
                .as_deref()?
                .strip_prefix(VIBEX_USE_REACTION_CORRELATION_PREFIX)?;
            item_ids
                .iter()
                .any(|item_id| item_id == target)
                .then(|| (item.sequence, notice.message.clone()))
        })
        .max_by_key(|(sequence, _)| *sequence)
        .map(|(_, emoji)| SharedString::from(emoji))
}

fn row_item<'a>(
    row: &TimelineRow,
    items: &'a [vibex_core::TimelineItem],
) -> Option<&'a vibex_core::TimelineItem> {
    let end = items.partition_point(|item| item.sequence <= row.last_sequence);
    items[..end]
        .iter()
        .rev()
        .take_while(|item| item.sequence >= row.first_sequence)
        .find(|item| row.item_ids.iter().any(|id| id == item.id.as_str()))
}

fn workspace_file_path(path: &str, root: Option<&str>) -> String {
    let normalized = path.replace('\\', "/");
    let root = root.map(|root| root.replace('\\', "/"));
    root.as_deref()
        .and_then(|root| std::path::Path::new(&normalized).strip_prefix(root).ok())
        .filter(|path| !path.as_os_str().is_empty())
        .map_or_else(
            || path.to_owned(),
            |relative| relative.to_string_lossy().into_owned(),
        )
}

fn activity_details(row: &TimelineRow, payload: Option<&TimelinePayload>) -> Vec<ActivityDetail> {
    tool_detail::project(row, payload, None, copy::language().locale())
        .iter()
        .filter_map(|detail| {
            let text = detail.text();
            (!text.trim().is_empty()).then(|| ActivityDetail {
                label: detail.label().to_owned(),
                text,
                copy: detail.copy_text(),
            })
        })
        .collect()
}

fn activity_glyph(kind: ActivityKind) -> ActivityGlyph {
    match kind {
        ActivityKind::Command => ActivityGlyph::Command,
        ActivityKind::Search => ActivityGlyph::Search,
        ActivityKind::Directory => ActivityGlyph::Directory,
        ActivityKind::FileRead => ActivityGlyph::Read,
        ActivityKind::FileEdit => ActivityGlyph::Edit,
        ActivityKind::FileCreate => ActivityGlyph::Create,
        ActivityKind::FileDelete => ActivityGlyph::Delete,
        ActivityKind::Todo => ActivityGlyph::Plan,
        ActivityKind::Collaboration => ActivityGlyph::Agent,
        ActivityKind::Image => ActivityGlyph::Image,
        ActivityKind::Integration => ActivityGlyph::Integration,
        ActivityKind::Web => ActivityGlyph::Web,
        ActivityKind::Retry => ActivityGlyph::Retry,
        ActivityKind::Generic => ActivityGlyph::Tool,
    }
}

fn entry_kind(kind: vibex_desktop_model::TimelineRowKind) -> EntryKind {
    use vibex_desktop_model::TimelineRowKind as Row;
    match kind {
        Row::UserMessage => EntryKind::User,
        Row::AgentMessage => EntryKind::Agent,
        Row::Reasoning => EntryKind::Reasoning,
        Row::Error => EntryKind::Error,
        Row::ToolCall
        | Row::Command
        | Row::FileOperation
        | Row::WebSearch
        | Row::TodoUpdate
        | Row::Plan
        | Row::Collaboration
        | Row::Retry
        | Row::ImageGeneration => EntryKind::Tool,
        Row::PermissionRequest | Row::PermissionResolution => EntryKind::Permission,
        Row::ElicitationRequest | Row::ElicitationResolution => EntryKind::Question,
        Row::UiSurface | Row::UiSurfaceAction => EntryKind::UiSurface,
        Row::GitNotice | Row::SystemNotice => EntryKind::Notice,
    }
}

fn smart_card_from_row(
    row: &TimelineRow,
    items: &[vibex_core::TimelineItem],
) -> Option<vibex_mobile_ui::ui::smart_card::SmartCardModel> {
    let resolved = vibex_ui::resolve_session_ui_surfaces(items);
    if let Some(surface_id_str) = row.id.strip_prefix("ui-surface:")
        && let Ok(surface_id) = vibex_core::UiSurfaceId::parse(surface_id_str.to_string())
        && let Some(entry) = resolved.get(&surface_id)
    {
        return Some(smart_card_from_resolved(entry));
    }
    let payload = row_payload(row, items)?;
    let TimelinePayload::UiSurface(surface) = payload else {
        return None;
    };
    resolved
        .get(&surface.surface_id)
        .map(smart_card_from_resolved)
}

fn smart_card_from_resolved(
    resolved: &vibex_ui::ResolvedUiSurface,
) -> vibex_mobile_ui::ui::smart_card::SmartCardModel {
    use vibex_mobile_ui::ui::smart_card::*;
    let status = match resolved.effective_status {
        vibex_core::UiSurfaceStatus::Streaming => SmartCardStatus::Streaming,
        vibex_core::UiSurfaceStatus::Waiting => SmartCardStatus::Waiting,
        vibex_core::UiSurfaceStatus::Active => SmartCardStatus::Active,
        vibex_core::UiSurfaceStatus::Settled => SmartCardStatus::Settled,
        vibex_core::UiSurfaceStatus::Dismissed => SmartCardStatus::Dismissed,
        vibex_core::UiSurfaceStatus::Error => SmartCardStatus::Error,
    };
    let summary = resolved
        .action
        .as_ref()
        .map(|action| {
            if let Some(label) = &action.label {
                label.clone()
            } else if !action.values.is_empty() {
                action
                    .values
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join(" · ")
            } else {
                format!("{:?}", action.action)
            }
        })
        .unwrap_or_default();
    let submitted_values = resolved
        .action
        .as_ref()
        .map(|a| a.values.clone())
        .unwrap_or_default();
    let has_wide_table = resolved
        .payload
        .spec
        .as_ref()
        .is_some_and(|spec| spec.has_wide_table(3));
    let input_field_count = resolved
        .payload
        .spec
        .as_ref()
        .map(vibex_core::UiSpecDocument::input_field_count)
        .unwrap_or(0);
    SmartCardModel {
        surface_id: resolved.payload.surface_id.to_string(),
        revision: resolved.payload.revision,
        title: resolved.payload.title.clone(),
        status,
        blocking: resolved.payload.interaction == vibex_core::UiInteractionMode::Blocking,
        is_html: resolved.payload.mode == vibex_core::UiSurfaceMode::Html,
        is_mcp_app: resolved.payload.mode == vibex_core::UiSurfaceMode::McpApp,
        pinned: resolved.payload.pinned,
        origin_label: resolved.payload.origin_label.clone(),
        summary,
        fallback_markdown: resolved.payload.fallback_markdown.clone(),
        root: resolved
            .payload
            .spec
            .as_ref()
            .map(|spec| smart_card_node_from_ui_node(&spec.root)),
        submitted_values,
        has_wide_table,
        input_field_count,
        preferred_height_px: resolved
            .payload
            .html_meta
            .as_ref()
            .and_then(|meta| meta.preferred_height_px),
        inline_html: None,
    }
}

fn smart_card_tone(
    tone: vibex_core::UiSemanticTone,
) -> vibex_mobile_ui::ui::smart_card::SmartCardTone {
    use vibex_mobile_ui::ui::smart_card::SmartCardTone;
    match tone {
        vibex_core::UiSemanticTone::Neutral => SmartCardTone::Neutral,
        vibex_core::UiSemanticTone::Accent => SmartCardTone::Accent,
        vibex_core::UiSemanticTone::Success => SmartCardTone::Success,
        vibex_core::UiSemanticTone::Warning => SmartCardTone::Warning,
        vibex_core::UiSemanticTone::Danger => SmartCardTone::Danger,
    }
}

fn smart_card_node_from_ui_node(
    node: &vibex_core::UiNode,
) -> vibex_mobile_ui::ui::smart_card::SmartCardNode {
    use vibex_mobile_ui::ui::smart_card::*;
    match &node.kind {
        vibex_core::UiNodeKind::Stack {
            direction,
            children,
            ..
        } => SmartCardNode::Stack {
            horizontal: *direction == vibex_core::UiStackDirection::Horizontal,
            children: children.iter().map(smart_card_node_from_ui_node).collect(),
        },
        vibex_core::UiNodeKind::Grid {
            columns, children, ..
        } => SmartCardNode::Grid {
            columns: *columns,
            children: children.iter().map(smart_card_node_from_ui_node).collect(),
        },
        vibex_core::UiNodeKind::Section {
            title,
            subtitle,
            children,
        } => SmartCardNode::Section {
            title: title.clone(),
            subtitle: subtitle.clone(),
            children: children.iter().map(smart_card_node_from_ui_node).collect(),
        },
        vibex_core::UiNodeKind::Tabs { default_tab, tabs } => SmartCardNode::Tabs {
            id: node.id.clone(),
            default_tab: default_tab.clone(),
            tabs: tabs
                .iter()
                .map(|tab| SmartCardTabItem {
                    id: tab.id.clone(),
                    label: tab.label.clone(),
                    content: SmartCardNode::Stack {
                        horizontal: false,
                        children: tab
                            .children
                            .iter()
                            .map(smart_card_node_from_ui_node)
                            .collect(),
                    },
                })
                .collect(),
        },
        vibex_core::UiNodeKind::Divider => SmartCardNode::Divider,
        vibex_core::UiNodeKind::Text {
            text,
            tone,
            emphasis,
            monospace,
        } => SmartCardNode::Text {
            text: text.clone(),
            tone: smart_card_tone(*tone),
            emphasis: *emphasis,
            monospace: *monospace,
        },
        vibex_core::UiNodeKind::Metric {
            label,
            value,
            delta,
            tone,
        } => SmartCardNode::Metric {
            label: label.clone(),
            value: value.clone(),
            delta: delta.clone(),
            tone: smart_card_tone(*tone),
        },
        vibex_core::UiNodeKind::Badge { label, tone } => SmartCardNode::Badge {
            label: label.clone(),
            tone: smart_card_tone(*tone),
        },
        vibex_core::UiNodeKind::Kv { items } => SmartCardNode::Kv {
            items: items
                .iter()
                .map(|item| SmartCardKvItem {
                    key: item.key.clone(),
                    value: item.value.clone(),
                    monospace: false,
                })
                .collect(),
        },
        vibex_core::UiNodeKind::Table { columns, rows } => SmartCardNode::Table {
            columns: columns
                .iter()
                .map(|col| SmartCardTableColumn {
                    key: col.key.clone(),
                    label: col.label.clone(),
                })
                .collect(),
            rows: rows.clone(),
        },
        vibex_core::UiNodeKind::Chart {
            kind,
            title,
            labels,
            series,
            unit,
        } => SmartCardNode::Chart {
            kind: match kind {
                vibex_core::UiChartKind::Bar => SmartCardChartKind::Bar,
                vibex_core::UiChartKind::Line => SmartCardChartKind::Line,
                vibex_core::UiChartKind::Area => SmartCardChartKind::Area,
                vibex_core::UiChartKind::Pie => SmartCardChartKind::Pie,
            },
            title: title.clone(),
            labels: labels.clone(),
            series: series
                .iter()
                .map(|s| SmartCardChartSeries {
                    name: s.name.clone(),
                    values: s
                        .values
                        .iter()
                        .map(|v| SmartCardNumber::new(v.get()))
                        .collect(),
                    color_slot: Some(s.color_slot),
                })
                .collect(),
            unit: unit.clone(),
        },
        vibex_core::UiNodeKind::Progress {
            label,
            value,
            max,
            display_value: _,
            tone,
        } => SmartCardNode::Progress {
            label: label.clone(),
            value: SmartCardNumber::new(value.get()),
            max: SmartCardNumber::new(max.get()),
            tone: smart_card_tone(*tone),
        },
        vibex_core::UiNodeKind::DiffSnippet {
            title,
            path,
            language,
            diff,
        } => SmartCardNode::DiffSnippet {
            path: path
                .clone()
                .or_else(|| title.clone())
                .unwrap_or_else(|| "diff".to_owned()),
            hunk_header: language.clone(),
            lines: diff.lines().map(str::to_owned).collect(),
            start_line: None,
        },
        vibex_core::UiNodeKind::Callout { title, text, tone } => SmartCardNode::Callout {
            title: title.clone(),
            text: text.clone(),
            tone: smart_card_tone(*tone),
        },
        vibex_core::UiNodeKind::Select {
            state_key,
            label,
            description,
            options,
            default,
            required,
        } => SmartCardNode::Select {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            options: options
                .iter()
                .map(|opt| SmartCardOption {
                    value: opt.value.clone(),
                    label: opt.label.clone(),
                    description: opt.description.clone(),
                })
                .collect(),
            default: default.clone(),
            required: *required,
        },
        vibex_core::UiNodeKind::TextInput {
            state_key,
            label,
            description,
            placeholder,
            default,
            multiline,
            required,
        } => SmartCardNode::TextInput {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            placeholder: placeholder.clone(),
            default: default.clone(),
            multiline: *multiline,
            required: *required,
        },
        vibex_core::UiNodeKind::CheckboxGroup {
            state_key,
            label,
            description,
            options,
            default,
            required,
        } => SmartCardNode::CheckboxGroup {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            options: options
                .iter()
                .map(|opt| SmartCardOption {
                    value: opt.value.clone(),
                    label: opt.label.clone(),
                    description: opt.description.clone(),
                })
                .collect(),
            default: default.clone(),
            required: *required,
        },
        vibex_core::UiNodeKind::Slider {
            state_key,
            label,
            description,
            min,
            max,
            step,
            default,
            unit,
        } => SmartCardNode::Slider {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            min: SmartCardNumber::new(min.get()),
            max: SmartCardNumber::new(max.get()),
            step: SmartCardNumber::new(step.get()),
            default: SmartCardNumber::new(default.get()),
            unit: unit.clone(),
        },
        vibex_core::UiNodeKind::Switch {
            state_key,
            label,
            description,
            default,
        } => SmartCardNode::Switch {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            default: *default,
        },
        vibex_core::UiNodeKind::NumberInput {
            state_key,
            label,
            description,
            placeholder,
            min,
            max,
            step,
            default,
            unit,
            required,
        } => SmartCardNode::NumberInput {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            placeholder: placeholder.clone(),
            min: min.map(|v| SmartCardNumber::new(v.get())),
            max: max.map(|v| SmartCardNumber::new(v.get())),
            step: step.map(|v| SmartCardNumber::new(v.get())),
            default: default.map(|v| SmartCardNumber::new(v.get())),
            unit: unit.clone(),
            required: *required,
        },
        vibex_core::UiNodeKind::Button {
            action_id,
            label,
            kind,
            submit,
        } => SmartCardNode::Button {
            action_id: action_id.clone(),
            label: label.clone(),
            kind: match kind {
                vibex_core::UiButtonKind::Primary => SmartCardButtonKind::Primary,
                vibex_core::UiButtonKind::Secondary | vibex_core::UiButtonKind::Ghost => {
                    SmartCardButtonKind::Secondary
                }
                vibex_core::UiButtonKind::Danger => SmartCardButtonKind::Danger,
            },
            submit: *submit,
        },
        vibex_core::UiNodeKind::FileLink {
            path,
            line,
            end_line,
            label,
        } => SmartCardNode::FileLink {
            path: path.clone(),
            line: *line,
            end_line: *end_line,
            label: label.clone(),
        },
    }
}

/// A short age for a row ("now", "5m", "2h", "3d").
fn age(timestamp_ms: i64) -> String {
    if timestamp_ms <= 0 {
        return String::new();
    }
    let seconds = (unix_timestamp_ms() - timestamp_ms).max(0) / 1_000;
    match seconds {
        0..=59 => copy::text("now", "刚刚", "剛剛").to_owned(),
        60..=3_599 => format!("{}m", seconds / 60),
        3_600..=86_399 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// The commit the next page of the history is read after.
///
/// Pages walk backwards from the newest commit, so the cursor is the last row
/// already shown; with nothing shown, the first page is read.
fn next_history_cursor(history: &[vibex_mobile_ui::screens::git::CommitRow]) -> Option<String> {
    history.last().map(|commit| commit.hash.clone())
}

/// The one-letter mark a changed file's row carries.
fn git_change_kind_label(kind: vibex_core::GitChangeKind) -> &'static str {
    use vibex_core::GitChangeKind;
    match kind {
        GitChangeKind::Added => "A",
        GitChangeKind::Modified => "M",
        GitChangeKind::Deleted => "D",
        GitChangeKind::Renamed => "R",
        GitChangeKind::Copied => "C",
        GitChangeKind::TypeChanged => "T",
        GitChangeKind::Untracked => "?",
        GitChangeKind::Unmerged => "!",
        GitChangeKind::Unknown => "M",
    }
}

/// When a commit was authored, written for the reader: the date and the time
/// of day, in the local zone, in the language the app is in.
fn format_authored_at(authored_at_ms: Option<i64>) -> String {
    format_authored_at_in(authored_at_ms, copy::language())
}

/// The same, in `language`, so the formatting is testable without a UI.
fn format_authored_at_in(
    authored_at_ms: Option<i64>,
    language: vibex_mobile_ui::copy::Language,
) -> String {
    let Some(millis) = authored_at_ms else {
        return "Unknown".to_owned();
    };
    let Some(timestamp) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)
        .map(|timestamp| timestamp.with_timezone(&chrono::Local))
    else {
        return "Unknown".to_owned();
    };
    match language {
        vibex_mobile_ui::copy::Language::SimplifiedChinese
        | vibex_mobile_ui::copy::Language::TraditionalChinese => {
            timestamp.format("%Y年%-m月%-d日 %H:%M").to_string()
        }
        _ => timestamp.format("%b %-d, %Y, %H:%M").to_string(),
    }
}

fn is_transient_rpc_error(error: &BackendError) -> bool {
    matches!(
        error.code.as_str(),
        "remote_rpc_timeout" | "remote_rpc_concurrency_limit"
    )
}

fn session_snapshot_starts_a_turn(previous: AgentSessionState, current: AgentSessionState) -> bool {
    matches!(previous, AgentSessionState::Idle | AgentSessionState::Error)
        && matches!(
            current,
            AgentSessionState::Running | AgentSessionState::Initializing
        )
}

#[cfg(test)]
mod tests {
    use super::{
        AttachmentItem, BTreeMap, Duration, TerminalFrameBatch, TerminalFrameSubscription,
        TerminalId, answered_requests, mpsc, spawn_terminal_stream, swap_attachment_draft,
        workspace_file_path,
    };

    /// An answer sent from another device must retire the card here too.
    ///
    /// Answering appends a resolution row and leaves the request's own row
    /// `pending`, so a client that reads only the request keeps offering a form
    /// the runtime has taken — and every press comes back "no longer pending".
    /// A prefix typed again fills its palette from the one read already made.
    ///
    /// The screen clears a palette's list as soon as the draft stops matching
    /// its prefix, while the service reads the catalogue once per session. A
    /// refill that only checked "already loaded" left the list empty for good:
    /// `/`, `@` or `$` deleted and retyped never opened the palette again.
    /// The next page of the history is read after the last commit shown.
    ///
    /// The surface walks backwards one page at a time; with the cursor always
    /// `None` every scroll re-read the first page and the older commits were
    /// never reached.
    #[test]
    fn the_history_cursor_follows_the_last_commit_shown() {
        use super::next_history_cursor;
        use vibex_mobile_ui::screens::git::CommitRow;
        let row = |hash: &str| CommitRow {
            hash: hash.to_owned(),
            short_hash: hash.to_owned(),
            subject: String::new(),
            detail: String::new(),
            authored_at_ms: None,
        };
        assert_eq!(next_history_cursor(&[]), None);
        assert_eq!(
            next_history_cursor(&[row("newest"), row("older"), row("oldest")]),
            Some("oldest".to_owned())
        );
    }

    /// A commit is drawn with its authored time, in the reader's own zone.
    #[test]
    fn a_commit_time_is_written_for_the_reader() {
        use super::format_authored_at_in;
        use vibex_mobile_ui::copy::Language;
        assert_eq!(format_authored_at_in(None, Language::English), "Unknown");
        let english = format_authored_at_in(Some(1_700_000_000_000), Language::English);
        assert!(english.contains("2023"), "the year is missing: {english}");
        assert!(
            english.contains(':'),
            "the clock time is missing: {english}"
        );
        let chinese = format_authored_at_in(Some(1_700_000_000_000), Language::SimplifiedChinese);
        assert!(chinese.contains("2023年"), "the year is missing: {chinese}");
        assert_ne!(english, chinese);
    }

    #[test]
    fn a_cleared_palette_refills_from_the_read_already_made() {
        use super::{CommandEntry, refill_palette};
        let entry = |id: &str| CommandEntry {
            id: id.to_owned(),
            label: id.to_owned(),
            description: String::new(),
            insertion: format!("/{id} "),
        };
        let held = vec![entry("review"), entry("test")];
        // Cleared by the screen, catalogue in hand: refill it.
        assert_eq!(
            refill_palette(&held, &[]),
            Some(held.clone()),
            "a cleared palette is filled again from the catalogue"
        );
        // Still showing: nothing to do, and nothing is disturbed.
        assert_eq!(refill_palette(&held, &held), None);
        // Never read: there is nothing to refill from, so the caller must not
        // pretend the palette has content.
        assert_eq!(refill_palette(&[], &[]), None);
    }

    #[test]
    fn a_resolution_retires_the_request_it_answers() {
        use vibex_core::{
            DeviceId, ElicitationResolution, ElicitationResolutionAction, RequestId, TimelineItem,
            TimelineItemId, TimelineItemKind, TimelinePayload, TimelineRedactionState,
            TimelineSource, VibexSessionId,
        };
        let session_id = VibexSessionId::new();
        let request_id = RequestId::new();
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence: 1,
            timestamp_ms: 0,
            source: TimelineSource::User,
            kind: TimelineItemKind::ElicitationResolution,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: Default::default(),
            payload: TimelinePayload::ElicitationResolution(ElicitationResolution {
                request_id: request_id.clone(),
                session_id,
                action: ElicitationResolutionAction::Accept,
                answers: BTreeMap::new(),
                responder_device_id: Some(DeviceId::new()),
                resolved_at_ms: 0,
            }),
        };
        let answered = answered_requests(&[item]);
        assert!(answered.contains(request_id.as_str()));
        assert!(!answered.contains("some-other-request"));
    }

    #[test]
    fn timeline_paths_are_relativized_only_against_their_workspace() {
        assert_eq!(
            workspace_file_path("/work/project/src/main.rs", Some("/work/project/")),
            "src/main.rs"
        );
        assert_eq!(
            workspace_file_path("C:\\work\\project\\src\\main.rs", Some("C:\\work\\project")),
            "src/main.rs"
        );
        assert_eq!(
            workspace_file_path("/work/project-other/main.rs", Some("/work/project")),
            "/work/project-other/main.rs"
        );
        assert_eq!(
            workspace_file_path("src/main.rs", Some("/work/project")),
            "src/main.rs"
        );
    }

    struct TimedTerminalFrames(std::vec::IntoIter<TerminalFrameBatch>);

    impl TerminalFrameSubscription for TimedTerminalFrames {
        fn next(&mut self) -> vibex_backend::BackendFuture<'_, Option<TerminalFrameBatch>> {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(1)).await;
                Ok(self.0.next())
            })
        }
    }

    #[test]
    fn terminal_subscription_has_a_reactor_and_forwards_frames_in_order() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let terminal_id = TerminalId::new();
        let batch = |sequence, reset_required| TerminalFrameBatch {
            terminal_id: terminal_id.clone(),
            frames: vec![vibex_backend::TerminalFrame {
                sequence,
                bytes: b"prompt".to_vec(),
            }],
            next_sequence: sequence + 1,
            dropped_frames: 0,
            reset_required,
        };
        let expected = vec![batch(1, false), batch(4, true)];
        let source = expected.clone();
        let (output, mut frames) = mpsc::channel(1);
        let task = spawn_terminal_stream(
            move || Ok(Box::new(TimedTerminalFrames(source.into_iter()))),
            output,
        );
        crate::runtime::block_on(async move {
            for batch in expected {
                assert_eq!(frames.recv().await, Some(batch));
            }
            assert_eq!(frames.recv().await, None);
            task.await.unwrap().unwrap();
        });
    }

    #[test]
    fn attachment_drafts_stay_with_the_session_they_were_added_to() {
        let mut drafts = BTreeMap::new();
        let first = AttachmentItem {
            id: "photo".to_owned(),
            label: "photo.jpg".to_owned(),
            mime_type: "image/jpeg".to_owned(),
            uri: "data:image/jpeg;base64,".to_owned(),
        };
        assert!(
            swap_attachment_draft(&mut drafts, Some("one"), "two", vec![first.clone()]).is_empty()
        );
        assert_eq!(
            swap_attachment_draft(&mut drafts, Some("two"), "one", Vec::new()),
            vec![first]
        );
        assert!(drafts.is_empty());
    }

    pub(super) static COPY_PREFERENCE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn runtime_source_label_names_providers_routes_and_accounts() {
        let _guard = COPY_PREFERENCE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = super::copy::preference();
        super::copy::set_preference(super::copy::LanguagePreference::SimplifiedChinese);

        let provider = vibex_core::RuntimeAuthSource::ProviderProfile {
            provider_profile_id: vibex_core::ProviderProfileId::parse("provider_openrouter")
                .unwrap(),
        };
        assert_eq!(
            super::runtime_source_label(&provider, "OpenRouter"),
            "OpenRouter"
        );
        assert_eq!(
            super::runtime_source_label(&provider, "provider_openrouter"),
            "供应商"
        );
        assert_eq!(super::runtime_source_label(&provider, "  "), "供应商");

        let route = vibex_core::RuntimeAuthSource::ModelRoute {
            model_route_id: vibex_core::ModelRouteId::parse("model_route_fast").unwrap(),
        };
        assert_eq!(
            super::runtime_source_label(&route, "Fast coding"),
            "Fast coding"
        );
        assert_eq!(
            super::runtime_source_label(&route, "model_route_fast"),
            "路由组"
        );

        let account = vibex_core::RuntimeAuthSource::AgentAccount {
            auth_context_id: vibex_core::AgentAuthContextId::new(),
        };
        assert_eq!(
            super::runtime_source_label(&account, "Agent account"),
            "Agent 账户"
        );

        super::copy::set_preference(super::copy::LanguagePreference::English);
        assert_eq!(
            super::runtime_source_label(&account, "Agent account"),
            "Agent account"
        );
        super::copy::set_preference(previous);
    }
}

#[cfg(test)]
mod queue_view_tests {
    use super::*;

    #[test]
    fn queued_views_keep_only_the_open_session() {
        let snapshot = RemoteSidebarOrganizationSnapshot {
            queued_sends: vec![
                vibex_core::RemoteQueuedSend {
                    message_id: 1,
                    session_id: "a".to_owned(),
                    text: "first".to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    scheduled_at_ms: None,
                    desired_runtime: None,
                },
                vibex_core::RemoteQueuedSend {
                    message_id: 2,
                    session_id: "b".to_owned(),
                    text: "other".to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    scheduled_at_ms: None,
                    desired_runtime: None,
                },
                vibex_core::RemoteQueuedSend {
                    message_id: 3,
                    session_id: "a".to_owned(),
                    text: "third".to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    scheduled_at_ms: None,
                    desired_runtime: None,
                },
            ],
            ..RemoteSidebarOrganizationSnapshot::default()
        };
        let views = queued_views(&snapshot, "a");
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].id, 1);
        assert_eq!(views[1].id, 3);
        assert_eq!(views[1].text, "third");
    }
}

#[cfg(test)]
mod optimistic_send_tests {
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;
    use std::rc::Rc;
    use vibex_core::{
        AgentId, AgentSession, AgentSessionState, DeviceId, ProjectId, RemoteAuthProof,
        RemoteClientType, TimelineItem, TimelineItemId, TimelinePayload, UserMessagePayload,
        VibexSessionId, WorkspaceId,
    };
    use vibex_mobile_pairing::{
        MOBILE_CREDENTIAL_SCHEMA_VERSION, MobileCredentialBundle, MobileRemoteRouteBundle,
    };
    use vibex_remote_client::{ClientDeviceIdentity, RemoteCredentialRecord};

    use super::*;

    fn test_bundle() -> MobileCredentialBundle {
        let device_id = DeviceId::new();
        let identity = ClientDeviceIdentity::generate(device_id.clone()).unwrap();
        let server = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
        MobileCredentialBundle {
            schema_version: MOBILE_CREDENTIAL_SCHEMA_VERSION.to_owned(),
            record: RemoteCredentialRecord {
                server_url: "https://desktop.example".to_owned(),
                auth: RemoteAuthProof {
                    device_id,
                    auth_token: "grant".to_owned(),
                },
                device_identity_public_key: identity.public_key_base64(),
                server_identity_public_key: Some(server.public_key_base64()),
            },
            identity_private_key: identity.private_key_base64(),
            expected_server_id: "server-test".to_owned(),
            client_type: RemoteClientType::Mobile,
            allow_insecure_local_dev: false,
            display_name: Some("Test Studio".to_owned()),
            route: Some(MobileRemoteRouteBundle {
                local_network: None,
                direct_candidates: vec!["https://desktop.example".to_owned()],
                relay: None,
            }),
        }
    }

    fn make_timeline_item(
        session_id: &VibexSessionId,
        sequence: i64,
        timestamp_ms: i64,
        source: vibex_core::TimelineSource,
        payload: TimelinePayload,
    ) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms,
            source,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::default(),
            payload,
        }
    }

    fn seed_existing_session(service: &SessionService) -> (VibexSessionId, AgentSession) {
        let session_id = VibexSessionId::new();
        let session = AgentSession {
            id: session_id.clone(),
            project_id: ProjectId::new(),
            workspace_id: WorkspaceId::new(),
            agent_id: AgentId::parse("codex").unwrap(),
            title: "Existing session".to_owned(),
            state: AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            workspace_root: "/work".to_owned(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
            last_message_at_ms: 2_000,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        };
        service.active.set(Some(session_id.as_str().to_owned()));
        service.session_records.set(vec![session.clone()]);
        service
            .session_states
            .borrow_mut()
            .insert(session_id.as_str().to_owned(), AgentSessionState::Idle);
        service.sessions.set(vec![SessionSummary {
            id: session_id.as_str().to_owned(),
            title: session.title.clone(),
            agent: "codex".to_owned(),
            meta: String::new(),
            state: SessionState::Idle,
            terminal: false,
            project_id: session.project_id.as_str().to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: session.workspace_id.as_str().to_owned(),
            workspace_label: "main".to_owned(),
        }]);
        service.model.borrow_mut().replace_authoritative(
            session_id.clone(),
            vec![
                make_timeline_item(
                    &session_id,
                    1,
                    1_000,
                    vibex_core::TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "First prompt".to_owned(),
                        ..UserMessagePayload::default()
                    }),
                ),
                make_timeline_item(
                    &session_id,
                    2,
                    1_500,
                    vibex_core::TimelineSource::Agent,
                    TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                        text: "First answer".to_owned(),
                        is_final: true,
                    }),
                ),
            ],
        );
        service.publish();
        (session_id, session)
    }

    #[component]
    fn OptimisticSendFlowProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        let (session_id, mut session) = seed_existing_session(&service);

        // 1. Draft with trailing whitespace clears immediately and renders optimistic turn.
        service.draft.set("Follow up   ".to_owned());
        let (raw_draft, raw_attachments) = service.clear_composer_for_send();
        assert_eq!(raw_draft, "Follow up   ");
        assert!(raw_attachments.is_empty());
        assert_eq!(service.draft.get_untracked(), "");

        let (token, baseline) = service.begin_existing_pending_turn(&session_id, "Follow up", &[]);
        assert_eq!(baseline, Some(2));
        assert_eq!(
            service.sessions.with_untracked(|rows| rows[0].state),
            SessionState::Running
        );
        let entries = service.timeline.get_untracked();
        assert!(
            entries
                .iter()
                .any(|entry| entry.kind == EntryKind::User && entry.body == "First prompt")
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.id.starts_with("pending-turn:")
                    && entry.kind == EntryKind::User
                    && entry.body == "Follow up")
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.id.starts_with("pending-header:")
                    && entry.kind == EntryKind::ProcessHeader
                    && !entry.complete
                    && entry.streaming
                    && entry.agent == "codex")
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.id.starts_with("pending-live:")
                    && entry.kind == EntryKind::Generating
                    && entry.streaming)
        );

        // 2. Authoritative UserMessage arrives before SessionUpdated(Running):
        //    optimistic rows step aside with zero duplicates, while ProcessHeader
        //    and Generating stay live seamlessly.
        let live_item = make_timeline_item(
            &session_id,
            3,
            2_500,
            vibex_core::TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Follow up".to_owned(),
                ..UserMessagePayload::default()
            }),
        );
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 3,
            item: live_item,
        }));
        let entries = service.timeline.get_untracked();
        assert!(
            entries
                .iter()
                .all(|entry| !entry.id.starts_with("pending-"))
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.kind == EntryKind::User && entry.body == "Follow up")
                .count(),
            1
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.kind == EntryKind::ProcessHeader
                    && !entry.complete
                    && entry.streaming
                    && entry.agent == "codex")
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.kind == EntryKind::Generating && entry.streaming)
        );

        // 3. SessionUpdated(Running) settles pending_turn and releases sending.
        service.sending.set(true);
        session.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(session.clone()));
        assert!(!service.sending.get_untracked());
        assert!(service.pending_turn.get_untracked().is_none());

        // 4. Failed send on next turn rolls back pending turn, restores state,
        //    and restores draft only if the user has not typed a new draft.
        session.state = AgentSessionState::Idle;
        service.apply_event(BackendEvent::SessionUpdated(session));
        service.draft.set("Retry me ".to_owned());
        let (failed_draft, failed_attachments) = service.clear_composer_for_send();
        let (failed_token, _) = service.begin_existing_pending_turn(&session_id, "Retry me", &[]);
        assert_ne!(failed_token, token);
        assert!(
            service
                .timeline
                .get_untracked()
                .iter()
                .any(|entry| entry.id.starts_with("pending-turn:"))
        );
        service.finish_pending_turn(failed_token);
        service.restore_composer_after_failed_send(
            session_id.as_str(),
            failed_draft,
            failed_attachments,
        );
        service.publish();
        assert_eq!(service.draft.get_untracked(), "Retry me ");
        assert_eq!(
            service.sessions.with_untracked(|rows| rows[0].state),
            SessionState::Idle
        );
        assert!(
            service
                .timeline
                .get_untracked()
                .iter()
                .all(|entry| !entry.id.starts_with("pending-"))
        );

        // If user already started typing something new, rollback must not clobber it.
        service.draft.set("Already typing".to_owned());
        service.restore_composer_after_failed_send(
            session_id.as_str(),
            "Old draft".to_owned(),
            Vec::new(),
        );
        assert_eq!(service.draft.get_untracked(), "Already typing");

        done.set(true);
        view().child(text(move || {
            if done.get() {
                "optimistic-send-ok"
            } else {
                "pending"
            }
        }))
    }

    /// A question an earlier turn left behind must not become the phone's
    /// live card again.
    ///
    /// The reported bug: a session asked a form, the reader ignored it, the
    /// turn then failed, and the conversation was finished. Opening it on a
    /// phone drew the form anyway — the request's own row is still `Pending`
    /// in the transcript, because a cancelled callback never rewrites it — and
    /// pressing either button failed, so the form could never be dismissed.
    /// The card is scoped to the live turn, which is what the desktop
    /// projection already does: a later prompt claims the session, and the
    /// abandoned request stops being its question.
    #[component]
    fn EarlierTurnQuestionProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        let (session_id, _) = seed_existing_session(&service);
        let abandoned = RequestId::new();
        let question = |id: &RequestId| {
            TimelinePayload::ElicitationRequest(vibex_core::ElicitationRequest {
                id: id.clone(),
                session_id: session_id.clone(),
                provider_request_id: Some("acp-elicitation-abandoned".to_owned()),
                tool_call_id: None,
                message: "Which branch should I use?".to_owned(),
                title: Some("Branch".to_owned()),
                description: None,
                fields: Vec::new(),
                status: vibex_core::ElicitationRequestStatus::Pending,
                requested_at_ms: 1_000,
            })
        };
        let prompt = |text: &str| {
            TimelinePayload::UserMessage(UserMessagePayload {
                text: text.to_owned(),
                ..UserMessagePayload::default()
            })
        };
        // The first turn asked and was abandoned; a second prompt then claimed
        // the session and the conversation finished.
        service.apply_page(
            &session_id,
            make_timeline_page(
                &session_id,
                vec![
                    make_timeline_item(
                        &session_id,
                        1,
                        1_000,
                        vibex_core::TimelineSource::User,
                        prompt("first"),
                    ),
                    make_timeline_item(
                        &session_id,
                        2,
                        1_100,
                        vibex_core::TimelineSource::Provider,
                        question(&abandoned),
                    ),
                    make_timeline_item(
                        &session_id,
                        3,
                        1_200,
                        vibex_core::TimelineSource::User,
                        prompt("second"),
                    ),
                    make_timeline_item(
                        &session_id,
                        4,
                        1_300,
                        vibex_core::TimelineSource::Agent,
                        TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                            text: "done".to_owned(),
                            is_final: true,
                        }),
                    ),
                ],
            ),
        );
        assert!(
            service.question.get_untracked().is_none(),
            "a question the live turn did not ask must not open a form"
        );
        assert!(service.pending.get_untracked().is_none());

        // The same request inside the live turn is the live question.
        let current = RequestId::new();
        service.apply_page(
            &session_id,
            make_timeline_page(
                &session_id,
                vec![
                    make_timeline_item(
                        &session_id,
                        1,
                        2_000,
                        vibex_core::TimelineSource::User,
                        prompt("third"),
                    ),
                    make_timeline_item(
                        &session_id,
                        2,
                        2_100,
                        vibex_core::TimelineSource::Provider,
                        question(&current),
                    ),
                ],
            ),
        );
        assert_eq!(
            service
                .question
                .get_untracked()
                .as_ref()
                .map(|question| question.request_id.as_str()),
            Some(current.as_str()),
            "the live turn's question is the one the card must show"
        );

        service.shutdown();
        done.set(true);
        view().child(text(move || {
            if done.get() {
                "earlier-turn-question-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn an_earlier_turns_question_is_not_the_live_card() {
        let config = EngineConfig::new(Root::of::<EarlierTurnQuestionProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("earlier-turn-question-ok").unwrap();
    }

    #[test]
    fn a_dead_card_is_recognized_as_unanswerable() {
        for code in [
            "acp_elicitation_process_missing",
            "acp_permission_process_missing",
            "acp_elicitation_attachment_mismatch",
            "elicitation_request_not_pending",
            "permission_request_not_pending",
            "elicitation_request_not_found",
        ] {
            assert!(
                card_is_gone(&BackendError::failed(code, "gone")),
                "{code} means the card cannot be answered any more"
            );
        }
        assert!(
            !card_is_gone(&BackendError::failed(
                "remote_rpc_timeout",
                "the request may still succeed"
            )),
            "a transient failure must leave the card up for a retry"
        );
    }
    #[test]
    fn existing_session_optimistic_send_handoff_and_rollback() {
        let config = EngineConfig::new(Root::of::<OptimisticSendFlowProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("optimistic-send-ok").unwrap();
    }

    fn render_keys(entries: &[TimelineEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| {
                entry
                    .render_key
                    .as_deref()
                    .unwrap_or(entry.id.as_str())
                    .to_owned()
            })
            .collect()
    }

    #[component]
    fn NewSessionOptimisticHandoffProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let project_id = ProjectId::new();
        let workspace_id = WorkspaceId::new();
        let workspace = WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: project_id.clone(),
                name: "vibex".to_owned(),
                root_path: "/work".to_owned(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: workspace_id.clone(),
                project_id: project_id.clone(),
                root_path: "/work".to_owned(),
                mode: vibex_core::WorkspaceMode::CurrentCheckout,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            git_branch: Some("main".to_owned()),
        };
        service.workspace_records.set(vec![workspace.clone()]);

        let selection = SessionRuntimeSelection {
            agent_id: AgentId::parse("codex").unwrap(),
            auth_source: vibex_core::RuntimeAuthSource::ProviderProfile {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
            },
            model: vibex_core::RuntimeModelSelection::Explicit {
                model_id: "gpt-5.4".to_owned(),
            },
            reasoning_effort: None,
            mode_id: None,
            config_values: BTreeMap::new(),
        };
        *service.new_runtime_options.borrow_mut() = vec![vibex_core::SessionRuntimeOption {
            selection: selection.clone(),
            agent_label: "Codex".to_owned(),
            auth_source_label: "Default".to_owned(),
            model_label: "GPT-5.4".to_owned(),
            availability: vibex_core::RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
            reasoning_efforts: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
        }];

        let session_id = VibexSessionId::new();
        let draft = NewSessionDraft {
            title: None,
            text: "Inspect build".to_owned(),
            attachments: Vec::new(),
            command: None,
            mentions: Vec::new(),
            filing: None,
        };

        let token = service.begin_pending_turn(&session_id, &workspace, &draft, &selection);
        assert!(token.is_some());
        assert_eq!(
            service.active.get_untracked().as_deref(),
            Some(session_id.as_str())
        );
        assert_eq!(
            service.conversation.get_untracked(),
            ConversationState::Ready
        );
        assert!(service.runtime_summary.get_untracked().is_some());

        let optimistic_entries = service.timeline.get_untracked();
        assert_eq!(optimistic_entries.len(), 3);
        let initial_keys = render_keys(&optimistic_entries);
        let initial_started_at_ms = optimistic_entries[1].started_at_ms;

        // Track that the timeline never transiently clears during handoff.
        let saw_empty_timeline = Rc::new(Cell::new(false));
        {
            let timeline = service.timeline;
            let saw_empty = saw_empty_timeline.clone();
            effect(move || {
                if timeline.with(Vec::is_empty) {
                    saw_empty.set(true);
                }
            });
        }

        // Desktop broadcasts SessionUpdated(Idle) with empty title on create.
        let mut created = AgentSession {
            id: session_id.clone(),
            project_id,
            workspace_id,
            agent_id: AgentId::parse("codex").unwrap(),
            title: String::new(),
            state: AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            workspace_root: "/work".to_owned(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            created_at_ms: initial_started_at_ms + 50_000,
            updated_at_ms: initial_started_at_ms + 50_000,
            last_message_at_ms: initial_started_at_ms + 50_000,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        };
        service.apply_event(BackendEvent::SessionUpdated(created.clone()));
        assert_eq!(
            service.sessions.with_untracked(|rows| {
                rows.iter()
                    .find(|row| row.id == session_id.as_str())
                    .map(|row| (row.title.clone(), row.state))
            }),
            Some(("Inspect build".to_owned(), SessionState::Running))
        );

        // `finish_new_session` must hand off in place without clearing timeline
        // or runtime_summary or changing any virtual_list key.
        service.finish_new_session(created.clone(), draft, Some(selection));
        assert!(!saw_empty_timeline.get());
        assert_eq!(
            service.conversation.get_untracked(),
            ConversationState::Ready
        );
        assert!(service.runtime_summary.get_untracked().is_some());
        assert_eq!(render_keys(&service.timeline.get_untracked()), initial_keys);

        // Authoritative UserMessage arrives (with simulated desktop clock skew):
        // IDs become authoritative, while virtual_list render keys and live
        // ProcessHeader start time stay identical.
        let user_item = make_timeline_item(
            &session_id,
            1,
            initial_started_at_ms + 50_000,
            vibex_core::TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Inspect build".to_owned(),
                ..UserMessagePayload::default()
            }),
        );
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 1,
            item: user_item,
        }));
        let handed_off = service.timeline.get_untracked();
        assert!(!saw_empty_timeline.get());
        assert_eq!(handed_off.len(), 3);
        assert!(
            handed_off
                .iter()
                .all(|entry| !entry.id.starts_with("pending-"))
        );
        assert_eq!(render_keys(&handed_off), initial_keys);
        assert_eq!(handed_off[1].kind, EntryKind::ProcessHeader);
        assert_eq!(handed_off[1].started_at_ms, initial_started_at_ms);
        assert!(!handed_off[1].complete);
        assert_eq!(handed_off[2].kind, EntryKind::Generating);

        // SessionUpdated(Running) settles pending_turn while keeping render keys.
        created.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(created.clone()));
        assert!(service.pending_turn.get_untracked().is_none());
        assert_eq!(render_keys(&service.timeline.get_untracked()), initial_keys);

        // Process step + final answer arrive and turn completes cleanly while
        // preserving the adopted User and ProcessHeader render keys.
        let tool_item = make_timeline_item(
            &session_id,
            2,
            initial_started_at_ms + 52_000,
            vibex_core::TimelineSource::Agent,
            TimelinePayload::Command(vibex_core::CommandPayload {
                command: "cargo check".to_owned(),
                cwd: Some("/work".to_owned()),
                status: vibex_core::CommandStatus::Completed,
                exit_code: Some(0),
                output_summary: None,
                raw_extension: None,
            }),
        );
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 2,
            item: tool_item,
        }));
        let answer_item = make_timeline_item(
            &session_id,
            3,
            initial_started_at_ms + 54_000,
            vibex_core::TimelineSource::Agent,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "Build is green.".to_owned(),
                is_final: true,
            }),
        );
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 3,
            item: answer_item,
        }));
        created.state = AgentSessionState::Idle;
        service.apply_event(BackendEvent::SessionUpdated(created));
        let finished = service.timeline.get_untracked();
        assert!(!saw_empty_timeline.get());
        assert_eq!(render_keys(&finished)[0], initial_keys[0]);
        assert_eq!(render_keys(&finished)[1], initial_keys[1]);
        assert_eq!(finished[1].kind, EntryKind::ProcessHeader);
        assert!(finished[1].complete);

        service.alive.set(false);
        done.set(true);
        view().child(text(move || {
            if done.get() {
                "new-session-handoff-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn new_session_optimistic_handoff_keeps_timeline_and_render_keys_stable() {
        let config = EngineConfig::new(Root::of::<NewSessionOptimisticHandoffProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("new-session-handoff-ok").unwrap();
    }

    #[component]
    fn NewSessionInitializingNoticeProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let project_id = ProjectId::new();
        let workspace_id = WorkspaceId::new();
        let workspace = WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: project_id.clone(),
                name: "vibex".to_owned(),
                root_path: "/work".to_owned(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: workspace_id.clone(),
                project_id: project_id.clone(),
                root_path: "/work".to_owned(),
                mode: vibex_core::WorkspaceMode::CurrentCheckout,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            git_branch: Some("main".to_owned()),
        };
        service.workspace_records.set(vec![workspace.clone()]);

        let selection = SessionRuntimeSelection {
            agent_id: AgentId::parse("codex").unwrap(),
            auth_source: vibex_core::RuntimeAuthSource::ProviderProfile {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
            },
            model: vibex_core::RuntimeModelSelection::Explicit {
                model_id: "gpt-5.4".to_owned(),
            },
            reasoning_effort: None,
            mode_id: None,
            config_values: BTreeMap::new(),
        };
        let session_id = VibexSessionId::new();
        let draft = NewSessionDraft {
            title: None,
            text: "Inspect build".to_owned(),
            attachments: Vec::new(),
            command: None,
            mentions: Vec::new(),
            filing: None,
        };

        assert!(
            service
                .begin_pending_turn(&session_id, &workspace, &draft, &selection)
                .is_some()
        );
        let initial_entries = service.timeline.get_untracked();
        assert_eq!(initial_entries.len(), 3);
        let initial_keys = render_keys(&initial_entries);
        let initial_started_at_ms = initial_entries[1].started_at_ms;

        let saw_empty_timeline = Rc::new(Cell::new(false));
        {
            let timeline = service.timeline;
            let saw_empty = saw_empty_timeline.clone();
            effect(move || {
                if timeline.with(Vec::is_empty) {
                    saw_empty.set(true);
                }
            });
        }

        // Desktop broadcasts SessionUpdated(Initializing) with fallback title
        // `<agent> session`, and `finish_new_session` completes while runtime
        // initialization is still running.
        let mut initializing = AgentSession {
            id: session_id.clone(),
            project_id,
            workspace_id,
            agent_id: AgentId::parse("codex").unwrap(),
            title: "codex session".to_owned(),
            state: AgentSessionState::Initializing,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            workspace_root: "/work".to_owned(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            created_at_ms: initial_started_at_ms + 500,
            updated_at_ms: initial_started_at_ms + 500,
            last_message_at_ms: initial_started_at_ms + 500,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        };
        service.apply_event(BackendEvent::SessionUpdated(initializing.clone()));
        service.finish_new_session(initializing.clone(), draft, Some(selection));

        // Desktop writes SystemNotice("Agent session is initializing") at seq 1
        // before ACP finishes initializing and before UserMessage is written.
        let init_notice = make_timeline_item(
            &session_id,
            1,
            initial_started_at_ms + 600,
            vibex_core::TimelineSource::System,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: vibex_core::SESSION_INITIALIZING_NOTICE.to_owned(),
            }),
        );
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 1,
            item: init_notice,
        }));
        service.apply_event(BackendEvent::SessionUpdated(initializing.clone()));

        assert!(
            !saw_empty_timeline.get(),
            "SystemNotice during session initialization must never flash an empty timeline"
        );
        assert!(
            service.pending_turn.get_untracked().is_some(),
            "SystemNotice must not settle the optimistic pending turn"
        );
        assert_eq!(render_keys(&service.timeline.get_untracked()), initial_keys);
        assert_eq!(
            service.sessions.with_untracked(|rows| {
                rows.iter()
                    .find(|row| row.id == session_id.as_str())
                    .map(|row| (row.title.clone(), row.state))
            }),
            Some(("Inspect build".to_owned(), SessionState::Running))
        );

        // Once ACP finishes initializing and dispatches the prompt, authoritative
        // UserMessage arrives at seq 2 and takes over seamlessly.
        let user_item = make_timeline_item(
            &session_id,
            2,
            initial_started_at_ms + 2_000,
            vibex_core::TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Inspect build".to_owned(),
                ..UserMessagePayload::default()
            }),
        );
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 2,
            item: user_item,
        }));
        initializing.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(initializing));

        let handed_off = service.timeline.get_untracked();
        assert!(!saw_empty_timeline.get());
        assert!(service.pending_turn.get_untracked().is_none());
        assert_eq!(render_keys(&handed_off), initial_keys);
        assert!(
            handed_off
                .iter()
                .all(|entry| !entry.id.starts_with("pending-"))
        );

        service.alive.set(false);
        done.set(true);
        view().child(text(move || {
            if done.get() {
                "initializing-notice-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn new_session_optimistic_placeholder_survives_initializing_notice_and_fallback_title() {
        let config = EngineConfig::new(Root::of::<NewSessionInitializingNoticeProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("initializing-notice-ok").unwrap();
    }

    #[component]
    fn LocalSidebarCollapseProbe() -> impl IntoElement {
        let done = signal(false);
        let mut bundle = test_bundle();
        bundle.expected_server_id = format!("sidebar-local-{}", VibexSessionId::new().as_str());
        let service = SessionService::build_unstarted(
            &bundle,
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let (session_id, session) = seed_existing_session(&service);
        let project_id = session.project_id.as_str().to_owned();
        let workspace_id = session.workspace_id.as_str().to_owned();
        let workspace = WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: session.project_id.clone(),
                name: "vibex".to_owned(),
                root_path: "/work".to_owned(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: session.workspace_id.clone(),
                project_id: session.project_id.clone(),
                root_path: "/work".to_owned(),
                mode: vibex_core::WorkspaceMode::CurrentCheckout,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            git_branch: Some("main".to_owned()),
        };
        service.workspace_records.set(vec![workspace]);

        let folder_id = "folder-local-test".to_owned();
        let group_id = "group-local-test".to_owned();
        let desktop_snapshot = RemoteSidebarOrganizationSnapshot {
            hierarchy_mode: RemoteSidebarHierarchyMode::Detailed,
            folders: vec![vibex_core::RemoteSidebarFolder {
                id: folder_id.clone(),
                name: "Inbox".to_owned(),
                project_id: Some(project_id.clone()),
                workspace_id: Some(workspace_id.clone()),
                auto_archive_after_days: None,
            }],
            groups: vec![vibex_core::RemoteSessionGroup {
                id: group_id.clone(),
                name: "Agents".to_owned(),
                project_id: project_id.clone(),
                workspace_id: workspace_id.clone(),
                member_session_ids: vec![session_id.as_str().to_owned()],
                pinned: false,
                auto_continue: None,
            }],
            placements: vec![
                vibex_core::RemoteSidebarPlacement {
                    item: vibex_core::RemoteSidebarItemRef {
                        kind: RemoteSidebarItemKind::Folder,
                        id: folder_id.clone(),
                    },
                    parent_folder_id: None,
                },
                vibex_core::RemoteSidebarPlacement {
                    item: vibex_core::RemoteSidebarItemRef {
                        kind: RemoteSidebarItemKind::Group,
                        id: group_id.clone(),
                    },
                    parent_folder_id: Some(folder_id.clone()),
                },
            ],
            collapsed_project_ids: vec![project_id.clone()],
            collapsed_workspace_ids: vec![workspace_id.clone()],
            collapsed_folder_ids: vec![folder_id.clone()],
            collapsed_group_ids: vec![group_id.clone()],
            ..Default::default()
        };

        // 1. Desktop's collapsed sets must NOT collapse mobile's sidebar rows.
        service.apply_sidebar(desktop_snapshot.clone());
        service.sidebar_view.with_untracked(|view| {
            assert!(view.collapsed_project_ids.is_empty());
            assert!(view.collapsed_workspace_ids.is_empty());
            assert!(view.organization.collapsed_folder_ids.is_empty());
            assert!(view.organization.collapsed_group_ids.is_empty());
        });
        service.sidebar_sections.with_untracked(|sections| {
            assert!(sections.iter().all(|section| !section.collapsed));
        });

        // 2. Local collapse updates immediately with zero backend dependency.
        service.set_sidebar_row_collapsed(SidebarRowKind::Project, &project_id, true);
        service.set_sidebar_row_collapsed(SidebarRowKind::Workspace, &workspace_id, true);
        service.set_sidebar_row_collapsed(SidebarRowKind::Folder, &folder_id, true);
        service.set_sidebar_row_collapsed(SidebarRowKind::Group, &group_id, true);
        service.sidebar_view.with_untracked(|view| {
            assert!(view.collapsed_project_ids.contains(&project_id));
            assert!(view.collapsed_workspace_ids.contains(&workspace_id));
            assert!(view.organization.collapsed_folder_ids.contains(&folder_id));
            assert!(view.organization.collapsed_group_ids.contains(&group_id));
        });
        service.sidebar_sections.with_untracked(|sections| {
            assert!(sections.iter().all(|section| section.collapsed));
        });

        // 3. A subsequent desktop snapshot with empty collapse sets must keep
        //    mobile's own collapsed rows intact.
        let mut desktop_expanded = desktop_snapshot;
        desktop_expanded.collapsed_project_ids.clear();
        desktop_expanded.collapsed_workspace_ids.clear();
        desktop_expanded.collapsed_folder_ids.clear();
        desktop_expanded.collapsed_group_ids.clear();
        service.apply_sidebar(desktop_expanded);
        service.sidebar_view.with_untracked(|view| {
            assert!(view.collapsed_project_ids.contains(&project_id));
            assert!(view.collapsed_workspace_ids.contains(&workspace_id));
            assert!(view.organization.collapsed_folder_ids.contains(&folder_id));
            assert!(view.organization.collapsed_group_ids.contains(&group_id));
        });

        // 4. Reveal active expands all local ancestors without any remote RPC.
        service.reveal_sidebar_session();
        service.sidebar_view.with_untracked(|view| {
            assert!(!view.collapsed_project_ids.contains(&project_id));
            assert!(!view.collapsed_workspace_ids.contains(&workspace_id));
            assert!(!view.organization.collapsed_folder_ids.contains(&folder_id));
            assert!(!view.organization.collapsed_group_ids.contains(&group_id));
        });

        // 5. Collapse-all projects toggles locally.
        service.collapse_sidebar_projects();
        assert!(
            service
                .sidebar_view
                .with_untracked(|view| view.collapsed_project_ids.contains(&project_id))
        );
        service.collapse_sidebar_projects();
        assert!(
            service
                .sidebar_view
                .with_untracked(|view| !view.collapsed_project_ids.contains(&project_id))
        );

        done.set(true);
        view().child(text(move || {
            if done.get() {
                "local-sidebar-collapse-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn mobile_sidebar_collapse_stays_local_and_ignores_desktop_snapshot() {
        let config = EngineConfig::new(Root::of::<LocalSidebarCollapseProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("local-sidebar-collapse-ok").unwrap();
    }

    #[component]
    fn SidebarFilterSortProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let (session_a, _) = seed_existing_session(&service);
        let mut session_b = service.session_records.with_untracked(|s| s[0].clone());
        session_b.id = VibexSessionId::new();
        session_b.title = "Alpha running".to_owned();
        session_b.state = AgentSessionState::Running;
        session_b.created_at_ms = 50;
        session_b.last_message_at_ms = 5_000;
        service.session_records.update(|records| {
            records[0].title = "Zebra idle".to_owned();
            records[0].state = AgentSessionState::Idle;
            records[0].created_at_ms = 500;
            records[0].last_message_at_ms = 1_000;
            records.push(session_b.clone());
        });
        service.active.set(Some(session_a.as_str().to_owned()));

        // Default sort is Creation time: session_a (created 500) before session_b (created 50).
        let created_ids: Vec<String> = service
            .sidebar_rows("")
            .into_iter()
            .filter(|row| row.kind == SidebarRowKind::Session)
            .map(|row| row.id)
            .collect();
        assert_eq!(
            created_ids,
            vec![
                session_a.as_str().to_owned(),
                session_b.id.as_str().to_owned()
            ]
        );

        // Switching to Title puts "Alpha running" first and persists locally.
        service.set_sidebar_session_sort(SidebarSessionSortMode::Title);
        assert_eq!(
            sidebar::load_sidebar_session_sort_for_host(&service.bundle_host_id),
            SidebarSessionSortMode::Title
        );
        let title_ids: Vec<String> = service
            .sidebar_rows("")
            .into_iter()
            .filter(|row| row.kind == SidebarRowKind::Session)
            .map(|row| row.id)
            .collect();
        assert_eq!(
            title_ids,
            vec![
                session_b.id.as_str().to_owned(),
                session_a.as_str().to_owned()
            ]
        );

        // Filtering by Running hides idle session_a.
        service.toggle_sidebar_session_filter(SidebarSessionFilter::Running);
        let filtered_ids: Vec<String> = service
            .sidebar_rows("")
            .into_iter()
            .filter(|row| row.kind == SidebarRowKind::Session)
            .map(|row| row.id)
            .collect();
        assert_eq!(filtered_ids, vec![session_b.id.as_str().to_owned()]);

        // Locating the active session (session_a, hidden by Running) clears the filter.
        service.reveal_sidebar_session();
        assert!(!service.sidebar_session_filters.get_untracked().narrowed());

        // Locating session_b while Running is active keeps Running intact because session_b is visible.
        service.active.set(Some(session_b.id.as_str().to_owned()));
        service.toggle_sidebar_session_filter(SidebarSessionFilter::Running);
        service.reveal_sidebar_session();
        assert!(
            service
                .sidebar_session_filters
                .get_untracked()
                .contains(SidebarSessionFilter::Running)
        );
        service.clear_sidebar_session_filters();

        // Stepping a session row switches sort mode to Manual.
        let first_session = service
            .sidebar_rows("")
            .into_iter()
            .find(|row| row.kind == SidebarRowKind::Session)
            .expect("first session row");
        service.move_sidebar_row_step(&first_session, false);
        assert_eq!(
            service.sidebar_session_sort.get_untracked(),
            SidebarSessionSortMode::Manual
        );

        done.set(true);
        view().child(text(move || {
            if done.get() {
                "sidebar-filter-sort-service-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn mobile_sidebar_filter_and_sort_integrate_with_reveal_and_reorder() {
        let config = EngineConfig::new(Root::of::<SidebarFilterSortProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("sidebar-filter-sort-service-ok").unwrap();
    }

    fn make_timeline_page(
        session_id: &VibexSessionId,
        items: Vec<TimelineItem>,
    ) -> vibex_core::TimelinePage {
        let start_sequence = items.first().map(|item| item.sequence);
        let end_sequence = items.last().map(|item| item.sequence);
        vibex_core::TimelinePage {
            session_id: session_id.clone(),
            items,
            start_sequence,
            end_sequence,
            has_older: false,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        }
    }

    #[component]
    fn SessionSwitchComposerIsolationProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let (session_a, _) = seed_existing_session(&service);
        let session_b = VibexSessionId::new();
        service
            .session_states
            .borrow_mut()
            .insert(session_b.as_str().to_owned(), AgentSessionState::Idle);

        // Session A ends with an interrupted user turn -> needs_continue = true,
        // and carries other session-scoped composer bars / sheets.
        let paused_items = vec![make_timeline_item(
            &session_a,
            1,
            1_000,
            vibex_core::TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Interrupted turn".to_owned(),
                ..UserMessagePayload::default()
            }),
        )];
        service.apply_page(
            &session_a,
            make_timeline_page(&session_a, paused_items.clone()),
        );
        assert!(service.needs_continue.get_untracked());

        service.auto_continue_armed.set(true);
        service.plan.set(Some(PlanView {
            title: "Plan A".to_owned(),
            steps: Vec::new(),
            completed: 0,
            current: 0,
        }));
        service.goal.set(Some(GoalView {
            objective: "Goal A".to_owned(),
            phase: GoalPhaseView::Active,
            progress: None,
            can_pause: true,
            can_resume: false,
            can_clear: true,
        }));
        service.pending.set(Some(PendingPermission {
            request_id: "perm-a".to_owned(),
            title: "Allow tool".to_owned(),
            details: Vec::new(),
            options: Vec::new(),
        }));
        service.question.set(Some(PendingQuestion {
            request_id: "q-a".to_owned(),
            title: "Question".to_owned(),
            message: "Pick one".to_owned(),
            fields: Vec::new(),
        }));
        service.editing.set(true);
        service.schedule_open.set(true);
        service.history_open.set(true);
        service.find_open.set(true);
        service.team_open.set(true);
        service.sending.set(true);
        service.resolving.set(true);

        // Switching to Session B must immediately clear every composer bar and sheet.
        service.open(session_b.as_str());
        assert_eq!(
            service.active.get_untracked().as_deref(),
            Some(session_b.as_str())
        );
        assert!(!service.needs_continue.get_untracked());
        assert!(!service.auto_continue_armed.get());
        assert!(service.plan.get_untracked().is_none());
        assert!(service.goal.get_untracked().is_none());
        assert!(service.pending.get_untracked().is_none());
        assert!(service.question.get_untracked().is_none());
        assert!(!service.editing.get_untracked());
        assert!(!service.schedule_open.get_untracked());
        assert!(!service.history_open.get_untracked());
        assert!(!service.find_open.get_untracked());
        assert!(!service.team_open.get_untracked());
        assert!(!service.sending.get_untracked());
        assert!(!service.resolving.get_untracked());

        // Re-publishing while Session B is still loading (or empty and idle) must NOT
        // raise a false-positive "last turn was paused" banner.
        service.publish();
        assert!(!service.needs_continue.get_untracked());

        service.apply_page(&session_b, make_timeline_page(&session_b, Vec::new()));
        assert!(!service.needs_continue.get_untracked());

        // A normally completed turn on Session B keeps needs_continue = false.
        let normal_items = vec![
            make_timeline_item(
                &session_b,
                1,
                1_000,
                vibex_core::TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Hello B".to_owned(),
                    ..UserMessagePayload::default()
                }),
            ),
            make_timeline_item(
                &session_b,
                2,
                1_200,
                vibex_core::TimelineSource::Agent,
                TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: "Done B".to_owned(),
                    is_final: true,
                }),
            ),
        ];
        service.apply_page(&session_b, make_timeline_page(&session_b, normal_items));
        assert!(!service.needs_continue.get_untracked());

        // Switching back to Session A restores Session A's own cached paused state,
        // and switching back to Session B clears it again.
        service.open(session_a.as_str());
        assert!(service.needs_continue.get_untracked());
        service.apply_page(&session_a, make_timeline_page(&session_a, paused_items));
        assert!(service.needs_continue.get_untracked());

        service.open(session_b.as_str());
        assert!(!service.needs_continue.get_untracked());

        // Clearing the active session (e.g. session deleted) resets every composer bar.
        service.needs_continue.set(true);
        service.queue_manual.set(true);
        service.draft.set("unsent".to_owned());
        service.clear_active_session();
        assert!(service.active.get_untracked().is_none());
        assert!(!service.needs_continue.get_untracked());
        assert!(!service.queue_manual.get_untracked());
        assert_eq!(service.draft.get_untracked(), "");
        assert_eq!(
            service.conversation.get_untracked(),
            ConversationState::Ready
        );

        service.shutdown();
        done.set(true);
        view().child(text(move || {
            if done.get() {
                "session-switch-chrome-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn switching_sessions_clears_composer_bars_and_avoids_false_paused_notice() {
        let config = EngineConfig::new(Root::of::<SessionSwitchComposerIsolationProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("session-switch-chrome-ok").unwrap();
    }

    #[component]
    fn InterruptAutoContinuePauseProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let (session_a, mut session_record) = seed_existing_session(&service);
        let session_b = VibexSessionId::new();
        service
            .session_states
            .borrow_mut()
            .insert(session_b.as_str().to_owned(), AgentSessionState::Idle);
        service.set_auto_continue(true);

        // Session A is running a turn, and the user taps Stop.
        session_record.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(session_record.clone()));
        service.interrupt_active();
        assert!(
            service
                .auto_continue_paused_turn_sessions
                .borrow()
                .contains(session_a.as_str()),
            "stopping a turn must mark that session's stopped turn as paused"
        );
        assert!(
            service.auto_continue.get_untracked(),
            "stopping a turn must not disable the auto-continue setting"
        );

        // The interrupted turn settles to Idle with an unfinished user turn.
        // The Continue banner still appears, but auto-continue must NOT arm.
        session_record.state = AgentSessionState::Idle;
        service.apply_event(BackendEvent::SessionUpdated(session_record.clone()));
        let paused_items = vec![make_timeline_item(
            &session_a,
            1,
            1_000,
            vibex_core::TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Stopped turn".to_owned(),
                ..UserMessagePayload::default()
            }),
        )];
        service.apply_page(
            &session_a,
            make_timeline_page(&session_a, paused_items.clone()),
        );
        assert!(service.needs_continue.get_untracked());
        assert!(
            !service.auto_continue_armed.get(),
            "auto-continue must stay disarmed for the turn the user stopped"
        );

        // Switching away and back to Session A must preserve the turn-scoped pause.
        service.open(session_b.as_str());
        service.open(session_a.as_str());
        service.apply_page(&session_a, make_timeline_page(&session_a, paused_items));
        assert!(service.needs_continue.get_untracked());
        assert!(
            !service.auto_continue_armed.get(),
            "switching sessions must not clear the stopped turn's auto-continue pause"
        );

        // Starting a new turn (Idle -> Running) releases the turn-scoped pause,
        // so an abnormal stop on that next turn arms auto-continue again.
        session_record.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(session_record.clone()));
        assert!(
            !service
                .auto_continue_paused_turn_sessions
                .borrow()
                .contains(session_a.as_str()),
            "starting a new turn must clear the previous stop's turn-scoped pause"
        );
        session_record.state = AgentSessionState::Idle;
        service.apply_event(BackendEvent::SessionUpdated(session_record));
        assert!(service.needs_continue.get_untracked());
        assert!(
            service.auto_continue_armed.get(),
            "a subsequent abnormally ended turn must re-arm auto-continue"
        );

        service.shutdown();
        done.set(true);
        view().child(text(move || {
            if done.get() {
                "interrupt-auto-continue-pause-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn interrupt_pauses_auto_continue_for_stopped_turn_and_rearms_on_next_turn() {
        let config = EngineConfig::new(Root::of::<InterruptAutoContinuePauseProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("interrupt-auto-continue-pause-ok").unwrap();
    }

    #[component]
    fn SessionAutoContinueDisableProbe() -> impl IntoElement {
        let done = signal(false);
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let (session_a, mut session_record) = seed_existing_session(&service);
        service.set_auto_continue(true);

        // User stops the session and disables per-session auto-continue while
        // the global flag remains enabled.
        session_record.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(session_record.clone()));
        service.interrupt_active();
        service.set_session_auto_continue(session_a.as_str(), false);

        assert!(
            service
                .auto_continue_paused_turn_sessions
                .borrow()
                .contains(session_a.as_str()),
            "disabling per-session auto-continue must not erase the stop's turn-scoped pause"
        );
        assert!(
            service
                .auto_continue_disabled_sessions
                .borrow()
                .contains(session_a.as_str()),
            "disabling per-session auto-continue must record the session as disabled"
        );

        let incomplete_items = vec![make_timeline_item(
            &session_a,
            1,
            1_000,
            vibex_core::TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Stopped and disabled".to_owned(),
                ..UserMessagePayload::default()
            }),
        )];
        session_record.state = AgentSessionState::Idle;
        service.apply_event(BackendEvent::SessionUpdated(session_record.clone()));
        service.apply_page(
            &session_a,
            make_timeline_page(&session_a, incomplete_items.clone()),
        );
        assert!(service.needs_continue.get_untracked());
        assert!(
            !service.auto_continue_armed.get(),
            "auto-continue timer must stay disarmed when the session is disabled"
        );

        // Even on a later turn, the per-session disable override keeps the
        // 2-second auto-continue timer disarmed.
        session_record.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(session_record.clone()));
        session_record.state = AgentSessionState::Idle;
        service.apply_event(BackendEvent::SessionUpdated(session_record));
        service.apply_page(&session_a, make_timeline_page(&session_a, incomplete_items));
        assert!(
            !service.auto_continue_armed.get(),
            "a session with per-session auto-continue disabled must not arm on later turns"
        );

        service.shutdown();
        done.set(true);
        view().child(text(move || {
            if done.get() {
                "session-auto-continue-disable-ok"
            } else {
                "pending"
            }
        }))
    }

    #[test]
    fn disabling_session_auto_continue_after_interrupt_keeps_timer_disarmed() {
        let config = EngineConfig::new(Root::of::<SessionAutoContinueDisableProbe>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("session-auto-continue-disable-ok").unwrap();
    }

    struct FakeQueueSidebarBackend {
        snapshot: std::sync::Mutex<RemoteSidebarOrganizationSnapshot>,
    }

    impl FakeQueueSidebarBackend {
        fn new() -> Self {
            Self {
                snapshot: std::sync::Mutex::new(RemoteSidebarOrganizationSnapshot::default()),
            }
        }
    }

    impl SidebarBackend for FakeQueueSidebarBackend {
        fn sidebar_organization(
            &self,
        ) -> vibex_backend::BackendFuture<'_, RemoteSidebarOrganizationSnapshot> {
            let snapshot = self.snapshot.lock().unwrap().clone();
            Box::pin(async move { Ok(snapshot) })
        }

        fn mutate_sidebar_organization(
            &self,
            mutation: RemoteSidebarOrganizationMutation,
            _expected_revision: Option<u64>,
        ) -> vibex_backend::BackendFuture<'_, RemoteSidebarOrganizationSnapshot> {
            let next = {
                let mut snapshot = self.snapshot.lock().unwrap();
                if let RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                    session_id,
                    text,
                    attachments,
                    mentions,
                    desired_runtime,
                } = mutation
                {
                    let next_id = snapshot
                        .queued_sends
                        .iter()
                        .map(|send| send.message_id)
                        .max()
                        .unwrap_or(0)
                        + 1;
                    snapshot.queued_sends.push(vibex_core::RemoteQueuedSend {
                        message_id: next_id,
                        session_id,
                        text,
                        attachments,
                        mentions,
                        scheduled_at_ms: None,
                        desired_runtime,
                    });
                    snapshot.revision += 1;
                }
                snapshot.clone()
            };
            // Yield across a real async boundary so any task tied to the
            // transient composer Send-button owner is cancelled before completion.
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(next)
            })
        }
    }

    #[component]
    fn RunningSessionQueueView() -> impl IntoElement {
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.sidebar_backend = Arc::new(FakeQueueSidebarBackend::new());
        let (_session_id, mut session_record) = seed_existing_session(&service);
        session_record.state = AgentSessionState::Running;
        service.apply_event(BackendEvent::SessionUpdated(session_record));
        view()
            .size_full()
            .child(vibex_mobile_ui::screens::session::session(service.host()))
    }

    #[test]
    fn sending_in_running_session_enqueues_and_shows_queue_card() {
        let mut config = EngineConfig::new(Root::of::<RunningSessionQueueView>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();
        app.wait_for("role:button[Stop]").unwrap();
        app.type_text(
            "text:/ commands @files & refs $skills",
            "Follow up while running",
        )
        .unwrap();
        app.press("role:button[Queue for the turn]").unwrap();
        app.wait_for("Queued · 1").unwrap();
        app.wait_for("Follow up while running").unwrap();
        app.wait_for("role:button[Stop]").unwrap();
    }
}

#[cfg(test)]
mod terminal_lifecycle_tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use nsh_core::prelude::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;
    use tokio::sync::mpsc;
    use vibex_backend::{
        AgentBackend, BackendError, BackendEvent, BackendFuture, BackendProjection, BackendResult,
        MutationRequest, TerminalBackend, TerminalFrame, TerminalFrameBatch,
        TerminalFrameSubscription,
    };
    use vibex_core::{
        AgentId, AgentSession, AgentSessionRuntimeSelectionState, AgentSessionState,
        ContinueAgentTurnRequest, CreateAgentSessionRequest, DeviceId, FetchTimelineRequest,
        RemoteAuthProof, RemoteClientType, RenameAgentSessionRequest, ResolveElicitationRequest,
        ResolvePermissionRequest, SendAgentMessageRequest, SessionRuntimeOptionCatalog,
        SetDesiredAgentSessionRuntimeRequest, TerminalCreateRequest, TerminalId,
        TerminalResizeRequest, TerminalSession, TerminalSnapshot, TerminalStatus,
        TerminalWriteRequest, TimelinePage, VibexSessionId, WorkspaceId,
    };
    use vibex_mobile_pairing::{
        MOBILE_CREDENTIAL_SCHEMA_VERSION, MobileCredentialBundle, MobileRemoteRouteBundle,
    };
    use vibex_mobile_ui::screens::connecting::ConnectionState;
    use vibex_mobile_ui::screens::files::FilePreviewKindView;
    use vibex_mobile_ui::screens::terminal::{
        TerminalApi, TerminalHost, TerminalMode, TerminalSessionStopped, terminal,
    };
    use vibex_remote_client::{ClientDeviceIdentity, RemoteCredentialRecord};

    use super::{SessionService, copy, summary, terminal_choice};

    struct FakeTerminalState {
        sessions: Vec<TerminalSession>,
        /// Output channels for active subscriptions, keyed by terminal id.
        subscribers: BTreeMap<String, Vec<mpsc::UnboundedSender<Vec<u8>>>>,
        /// Initial banner delivered when subscribing to each terminal.
        banners: BTreeMap<String, Vec<u8>>,
        /// Terminal IDs that fail `subscribe_terminal` with `terminal_not_found`.
        missing: BTreeSet<String>,
        /// Terminal IDs that received a `subscribe_terminal` attempt.
        subscribe_calls: Vec<String>,
        next_index: usize,
    }

    #[derive(Clone)]
    struct FakeTerminalBackend {
        state: Arc<Mutex<FakeTerminalState>>,
    }

    impl FakeTerminalBackend {
        fn new(initial_count: usize) -> (Self, WorkspaceId, Vec<TerminalSession>) {
            let workspace_id = WorkspaceId::new();
            let mut sessions = Vec::new();
            let mut banners = BTreeMap::new();
            for index in 1..=initial_count {
                let id = TerminalId::new();
                let title = format!("Shell {index}");
                banners.insert(
                    id.as_str().to_owned(),
                    format!("hello from shell {index}\r\n").into_bytes(),
                );
                sessions.push(TerminalSession {
                    id,
                    workspace_id: workspace_id.clone(),
                    title,
                    shell: "/bin/sh".to_owned(),
                    cwd: "/work".to_owned(),
                    rows: 24,
                    cols: 80,
                    status: TerminalStatus::Running,
                    created_at_ms: index as i64,
                    updated_at_ms: index as i64,
                    closed_at_ms: None,
                });
            }
            let backend = Self {
                state: Arc::new(Mutex::new(FakeTerminalState {
                    sessions: sessions.clone(),
                    subscribers: BTreeMap::new(),
                    banners,
                    missing: BTreeSet::new(),
                    subscribe_calls: Vec::new(),
                    next_index: initial_count + 1,
                })),
            };
            (backend, workspace_id, sessions)
        }

        fn register_session_pty(&self, id: &TerminalId, banner: &str) {
            let mut guard = self.state.lock().unwrap();
            guard.missing.remove(id.as_str());
            guard
                .banners
                .insert(id.as_str().to_owned(), banner.as_bytes().to_vec());
        }

        fn mark_missing(&self, id: &TerminalId) {
            let mut guard = self.state.lock().unwrap();
            guard.missing.insert(id.as_str().to_owned());
        }

        fn subscribe_calls(&self) -> Vec<String> {
            self.state.lock().unwrap().subscribe_calls.clone()
        }
    }

    struct FakeSubscription {
        terminal_id: TerminalId,
        rx: mpsc::UnboundedReceiver<Vec<u8>>,
        seq: i64,
    }

    impl TerminalFrameSubscription for FakeSubscription {
        fn next(&mut self) -> BackendFuture<'_, Option<TerminalFrameBatch>> {
            Box::pin(async move {
                let Some(bytes) = self.rx.recv().await else {
                    return Ok(None);
                };
                let seq = self.seq;
                self.seq += 1;
                Ok(Some(TerminalFrameBatch {
                    terminal_id: self.terminal_id.clone(),
                    frames: vec![TerminalFrame {
                        sequence: seq,
                        bytes,
                    }],
                    next_sequence: self.seq,
                    dropped_frames: 0,
                    reset_required: false,
                }))
            })
        }
    }

    impl TerminalBackend for FakeTerminalBackend {
        fn list_terminals(
            &self,
            _workspace_id: WorkspaceId,
        ) -> BackendFuture<'_, Vec<TerminalSession>> {
            let state = self.state.clone();
            Box::pin(async move { Ok(state.lock().unwrap().sessions.clone()) })
        }

        fn create_terminal(
            &self,
            request: MutationRequest<TerminalCreateRequest>,
        ) -> BackendFuture<'_, TerminalSession> {
            let state = self.state.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let mut guard = state.lock().unwrap();
                let index = guard.next_index;
                guard.next_index += 1;
                let id = TerminalId::new();
                let session = TerminalSession {
                    id: id.clone(),
                    workspace_id: request.payload.workspace_id,
                    title: format!("Shell {index}"),
                    shell: "/bin/sh".to_owned(),
                    cwd: "/work".to_owned(),
                    rows: request.payload.rows,
                    cols: request.payload.cols,
                    status: TerminalStatus::Running,
                    created_at_ms: index as i64,
                    updated_at_ms: index as i64,
                    closed_at_ms: None,
                };
                guard.banners.insert(
                    id.as_str().to_owned(),
                    format!("hello from shell {index}\r\n").into_bytes(),
                );
                guard.sessions.push(session.clone());
                Ok(session)
            })
        }

        fn terminal_snapshot(
            &self,
            _terminal_id: TerminalId,
        ) -> BackendFuture<'_, TerminalSnapshot> {
            Box::pin(async move {
                Err(BackendError::unsupported(
                    "snapshot_unsupported",
                    "not used in fake terminal backend",
                ))
            })
        }

        fn subscribe_terminal(
            &self,
            terminal_id: TerminalId,
            _next_sequence: i64,
        ) -> BackendResult<Box<dyn TerminalFrameSubscription>> {
            let mut guard = self.state.lock().unwrap();
            guard.subscribe_calls.push(terminal_id.as_str().to_owned());
            if guard.missing.contains(terminal_id.as_str()) {
                return Err(BackendError::failed(
                    "terminal_not_found",
                    "terminal session was not found",
                ));
            }
            let (tx, rx) = mpsc::unbounded_channel();
            if let Some(banner) = guard.banners.get(terminal_id.as_str()).cloned() {
                let _ = tx.send(banner);
            }
            guard
                .subscribers
                .entry(terminal_id.as_str().to_owned())
                .or_default()
                .push(tx);
            Ok(Box::new(FakeSubscription {
                terminal_id,
                rx,
                seq: 1,
            }))
        }

        fn write_terminal(
            &self,
            request: MutationRequest<TerminalWriteRequest>,
        ) -> BackendFuture<'_, ()> {
            let state = self.state.clone();
            Box::pin(async move {
                let id = request.payload.terminal_id.as_str().to_owned();
                let echo = format!("echo:{}\r\n", request.payload.data).into_bytes();
                let guard = state.lock().unwrap();
                if let Some(senders) = guard.subscribers.get(&id) {
                    for tx in senders {
                        let _ = tx.send(echo.clone());
                    }
                }
                Ok(())
            })
        }

        fn resize_terminal(
            &self,
            request: MutationRequest<TerminalResizeRequest>,
        ) -> BackendFuture<'_, TerminalSession> {
            let state = self.state.clone();
            Box::pin(async move {
                let guard = state.lock().unwrap();
                if let Some(session) = guard
                    .sessions
                    .iter()
                    .find(|session| session.id == request.payload.terminal_id)
                {
                    return Ok(session.clone());
                }
                let id = request.payload.terminal_id.as_str();
                if !guard.missing.contains(id) && guard.banners.contains_key(id) {
                    return Ok(TerminalSession {
                        id: request.payload.terminal_id,
                        workspace_id: WorkspaceId::new(),
                        title: "Session Terminal".to_owned(),
                        shell: "/bin/sh".to_owned(),
                        cwd: "/work".to_owned(),
                        rows: request.payload.rows,
                        cols: request.payload.cols,
                        status: TerminalStatus::Running,
                        created_at_ms: 1,
                        updated_at_ms: 1,
                        closed_at_ms: None,
                    });
                }
                Err(BackendError::failed(
                    "terminal_not_found",
                    "terminal was not found",
                ))
            })
        }

        fn close_terminal(
            &self,
            request: MutationRequest<TerminalId>,
        ) -> BackendFuture<'_, TerminalSession> {
            let state = self.state.clone();
            Box::pin(async move {
                // Async delay ensures the confirmation card's `when(...)` branch
                // has already unmounted and disposed its reactive `Owner` before
                // the RPC resolves — reproducing the real network timing.
                tokio::time::sleep(Duration::from_millis(25)).await;
                let mut guard = state.lock().unwrap();
                let Some(pos) = guard
                    .sessions
                    .iter()
                    .position(|session| session.id == request.payload)
                else {
                    return Err(BackendError::failed(
                        "terminal_not_found",
                        "terminal was not found",
                    ));
                };
                let mut session = guard.sessions.remove(pos);
                session.status = TerminalStatus::Killed;
                guard.subscribers.remove(request.payload.as_str());
                Ok(session)
            })
        }
    }

    fn test_bundle() -> MobileCredentialBundle {
        let device_id = DeviceId::new();
        let identity = ClientDeviceIdentity::generate(device_id.clone()).unwrap();
        let server = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
        MobileCredentialBundle {
            schema_version: MOBILE_CREDENTIAL_SCHEMA_VERSION.to_owned(),
            record: RemoteCredentialRecord {
                server_url: "https://desktop.example".to_owned(),
                auth: RemoteAuthProof {
                    device_id,
                    auth_token: "grant".to_owned(),
                },
                device_identity_public_key: identity.public_key_base64(),
                server_identity_public_key: Some(server.public_key_base64()),
            },
            identity_private_key: identity.private_key_base64(),
            expected_server_id: "server-test".to_owned(),
            client_type: RemoteClientType::Mobile,
            allow_insecure_local_dev: false,
            display_name: Some("Test Studio".to_owned()),
            route: Some(MobileRemoteRouteBundle {
                local_network: None,
                direct_candidates: vec!["https://desktop.example".to_owned()],
                relay: None,
            }),
        }
    }

    fn build_terminal_service(
        initial_count: usize,
        initial_error: Option<&'static str>,
    ) -> SessionService {
        let (fake, workspace_id, sessions) = FakeTerminalBackend::new(initial_count);
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.terminal_backend = Arc::new(fake);
        *service.files_workspace.borrow_mut() = Some(workspace_id);
        service.terminal_open.set(true);
        service.terminal_visible.set(true);
        service
            .terminal_choices
            .set(sessions.iter().map(terminal_choice).collect());
        if let Some(last) = sessions.last() {
            if let Some(err) = initial_error {
                service.terminal_id.set(Some(last.id.as_str().to_owned()));
                service.terminal_title.set(Some(last.title.clone().into()));
                service.terminal_error.set(Some(err.into()));
            } else {
                service.attach_terminal(last.id.clone(), last.title.clone());
            }
        }
        service
    }

    fn terminal_view(service: SessionService) -> impl IntoElement {
        let find_open = signal(false);
        let host = TerminalHost {
            mode: TerminalMode::Workspace {
                terminals: service.terminal_choices,
                on_kill: {
                    let service = service.clone();
                    Rc::new(move |id: &str| service.kill_terminal(id))
                },
                on_select_terminal: {
                    let service = service.clone();
                    Rc::new(move |id: &str| service.select_terminal(id))
                },
                on_new_terminal: {
                    let service = service.clone();
                    Rc::new(move || service.new_terminal())
                },
            },
            title: service.terminal_title,
            error: service.terminal_error,
            term_ref: service.terminal_ref,
            visible: service.terminal_visible,
            on_data: {
                let service = service.clone();
                Rc::new(move |data: &str| service.terminal_input(data))
            },
            on_resize: {
                let service = service.clone();
                Rc::new(move |cols: u32, rows: u32| service.terminal_resize(cols, rows))
            },
            on_title: Rc::new(|_| {}),
            active: service.terminal_id,
            busy: service.terminal_busy,
            output_revision: service.terminal_output_revision,
            find_open,
            on_retry: {
                let service = service.clone();
                Rc::new(move || service.retry_terminal())
            },
        };
        view().size_full().child(terminal(host))
    }

    #[component]
    fn TwoTerminalsView() -> impl IntoElement {
        terminal_view(build_terminal_service(2, None))
    }

    #[component]
    fn SingleTerminalView() -> impl IntoElement {
        terminal_view(build_terminal_service(1, None))
    }

    #[component]
    fn ErrorTerminalView() -> impl IntoElement {
        terminal_view(build_terminal_service(1, Some("Terminal disconnected")))
    }

    #[test]
    fn closing_active_terminal_from_confirm_card_switches_and_keeps_controls_enabled() {
        let _guard = super::tests::COPY_PREFERENCE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        let mut config = EngineConfig::new(Root::of::<TwoTerminalsView>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("hello from shell 2").unwrap();
        app.press("role:button[Close terminal: Shell 2]").unwrap();
        app.wait_for("Close this terminal and stop its running process?")
            .unwrap();
        app.press("Close terminal").unwrap();

        app.wait_for_gone(
            "role:button[Close terminal: Shell 2]",
            Duration::from_secs(3),
        )
        .unwrap();
        app.wait_for("hello from shell 1").unwrap();

        // Controls must NOT be stuck disabled after closing a terminal: tapping
        // the terminal panel / Keyboard must focus the IME and send input.
        app.press("role:button[Keyboard]").unwrap();
        app.press_key("x").unwrap();
        app.wait_for("text:echo:x").unwrap();
        copy::set_preference(previous);
    }

    #[test]
    fn closing_last_terminal_clears_screen_and_allows_creating_new_terminal() {
        let _guard = super::tests::COPY_PREFERENCE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        let mut config = EngineConfig::new(Root::of::<SingleTerminalView>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("hello from shell 1").unwrap();
        app.press("role:button[Close terminal: Shell 1]").unwrap();
        app.wait_for("Close this terminal and stop its running process?")
            .unwrap();
        app.press("Close terminal").unwrap();

        app.wait_for_gone("hello from shell 1", Duration::from_secs(3))
            .unwrap();
        app.wait_for("Select or create a terminal").unwrap();

        // New terminal button must be enabled and able to spawn a fresh shell.
        app.press("role:button[New terminal]").unwrap();
        app.wait_for("hello from shell 2").unwrap();
        app.press("role:button[Keyboard]").unwrap();
        app.press_key("y").unwrap();
        app.wait_for("text:echo:y").unwrap();
        copy::set_preference(previous);
    }

    #[test]
    fn reconnecting_terminal_from_error_banner_keeps_stream_alive() {
        let _guard = super::tests::COPY_PREFERENCE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        let mut config = EngineConfig::new(Root::of::<ErrorTerminalView>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("Terminal disconnected").unwrap();
        app.press("role:button[Reconnect terminal]").unwrap();

        app.wait_for_gone("Terminal disconnected", Duration::from_secs(3))
            .unwrap();
        app.wait_for("hello from shell 1").unwrap();
        copy::set_preference(previous);
    }

    #[component]
    fn TransientRpcErrorCheckView() -> impl IntoElement {
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.connection.set(super::ConnectionState::Online);
        service.connection_error.set(None);

        let timeout = BackendError::failed(
            "remote_rpc_timeout",
            "remote RPC timed out without changing socket state",
        );
        service.handle_reload_sessions_error(&timeout);
        assert_eq!(
            service.connection.get_untracked(),
            super::ConnectionState::Online
        );
        assert_eq!(service.connection_error.get_untracked(), None);
        assert!(service.refresh_retry_scheduled.get());

        let limit = BackendError::failed(
            "remote_rpc_concurrency_limit",
            "remote RPC concurrency limit was reached",
        );
        service.handle_reload_sessions_error(&limit);
        assert_eq!(
            service.connection.get_untracked(),
            super::ConnectionState::Online
        );
        assert_eq!(service.connection_error.get_untracked(), None);

        let offline =
            BackendError::offline("remote_socket_down", "remote WebSocket is not connected");
        service.handle_reload_sessions_error(&offline);
        assert_eq!(
            service.connection.get_untracked(),
            super::ConnectionState::Offline
        );
        assert_eq!(
            service.connection_error.get_untracked().as_deref(),
            Some("The runtime could not be reached.")
        );
        service.shutdown();
        view().child(text("transient-rpc-ok"))
    }

    #[component]
    fn RefreshCoalesceCheckView() -> impl IntoElement {
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        // Simulate an in-flight refresh worker; a burst of 25 invalidations
        // must only flip `refresh_dirty` without launching new tasks.
        service.refresh_in_flight.set(true);
        for _ in 0..25 {
            service.apply_event(vibex_backend::BackendEvent::ProjectionInvalidated(
                vibex_backend::BackendProjection::Sidebar,
            ));
        }
        assert!(service.refresh_in_flight.get());
        assert!(service.refresh_dirty.get());

        // Similarly, duplicate reloads for the active session coalesce via `reload_dirty`.
        let session_id = vibex_core::VibexSessionId::new();
        service.active.set(Some(session_id.as_str().to_owned()));
        *service.reload_in_flight.borrow_mut() = Some(session_id.as_str().to_owned());
        service.reload_dirty.set(false);
        for _ in 0..10 {
            service.reload(&session_id);
        }
        assert!(service.reload_dirty.get());
        service.shutdown();
        view().child(text("refresh-coalesce-ok"))
    }

    #[test]
    fn transient_rpc_errors_do_not_mark_live_session_offline() {
        let _guard = super::tests::COPY_PREFERENCE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        let config = EngineConfig::new(Root::of::<TransientRpcErrorCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("transient-rpc-ok").unwrap();
        copy::set_preference(previous);
    }

    #[test]
    fn refresh_burst_marks_dirty_and_coalesces_single_flight() {
        let config = EngineConfig::new(Root::of::<RefreshCoalesceCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("refresh-coalesce-ok").unwrap();
    }

    fn synthetic_timeline_item(
        session_id: &vibex_core::VibexSessionId,
        sequence: i64,
        kind: vibex_core::TimelineItemKind,
        text: &str,
    ) -> vibex_core::TimelineItem {
        let (source, payload) = match kind {
            vibex_core::TimelineItemKind::UserMessage => (
                vibex_core::TimelineSource::User,
                vibex_core::TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: text.to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: Default::default(),
                    provenance: Default::default(),
                }),
            ),
            _ => (
                vibex_core::TimelineSource::Agent,
                vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: text.to_owned(),
                    is_final: true,
                }),
            ),
        };
        vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms: sequence * 1000,
            source,
            kind,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: Default::default(),
            payload,
        }
    }

    #[test]
    fn timeline_requests_specify_turn_window_and_byte_budget() {
        let session_id = vibex_core::VibexSessionId::new();
        let initial = super::initial_timeline_request(session_id.clone());
        assert_eq!(initial.max_turns, Some(super::MOBILE_TIMELINE_TURN_WINDOW));
        assert_eq!(
            initial.max_bytes,
            Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES)
        );
        assert_eq!(initial.before_sequence, None);
        assert_eq!(initial.after_sequence, None);

        let older = super::older_timeline_request(session_id, 42);
        assert_eq!(older.before_sequence, Some(42));
        assert_eq!(older.max_turns, Some(super::MOBILE_TIMELINE_TURN_WINDOW));
        assert_eq!(
            older.max_bytes,
            Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES)
        );
    }

    /// A page that skipped stored rows is not installed; the read asks again
    /// without a turn window.
    ///
    /// A session with a live turn is answered from two bands, and the cap
    /// between them leaves the live turn's middle out. The page says so through
    /// `omitted`, and while that hole is on screen the missing rows are
    /// unreachable: they sit inside the page's own span, so `has_older` is false
    /// and no scroll would ever ask for them. Installed as-is, an opened running
    /// session showed the newest rows and the turns above it with its own
    /// working rows missing — the timeline the reader was watching grow on the
    /// desktop. The recovery read cannot band anything, so it is the one answer
    /// that always fills the window.
    #[test]
    fn a_banded_page_is_reread_contiguously() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let session_id = vibex_core::VibexSessionId::new();
        let item = synthetic_timeline_item(
            &session_id,
            100,
            vibex_core::TimelineItemKind::AgentMessage,
            "Newest row of the live turn",
        );
        let banded = TimelinePage {
            session_id: session_id.clone(),
            items: vec![item.clone()],
            start_sequence: Some(100),
            end_sequence: Some(100),
            has_older: false,
            has_newer: false,
            starts_at_turn_start: false,
            leading_turn_start: Some(vibex_core::TimelineTurnStart {
                sequence: 100,
                timestamp_ms: 100_000,
            }),
            omitted: Some(vibex_core::TimelineSequenceGap {
                after: 2,
                before: 40,
            }),
        };
        let contiguous = TimelinePage {
            session_id: session_id.clone(),
            items: vec![item],
            start_sequence: Some(100),
            end_sequence: Some(100),
            has_older: false,
            has_newer: false,
            starts_at_turn_start: false,
            leading_turn_start: None,
            omitted: None,
        };
        let contiguous_asked = Arc::new(AtomicBool::new(false));
        let asked = contiguous_asked.clone();
        let recovery = contiguous.clone();
        let page = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(super::fetch_newest_page(
                move || async move { Ok(banded) },
                move || {
                    let page = recovery.clone();
                    let asked = asked.clone();
                    async move {
                        asked.store(true, Ordering::SeqCst);
                        Ok(page)
                    }
                },
            ))
            .expect("the recovery read answers");
        assert!(
            contiguous_asked.load(Ordering::SeqCst),
            "a page with a hole in it must be re-read without a turn window"
        );
        assert!(
            page.omitted.is_none(),
            "the recovered page describes a whole window"
        );
    }

    #[test]
    fn align_timeline_window_walks_back_from_mid_turn_and_stops_when_two_turns_present() {
        let session_id = vibex_core::VibexSessionId::new();
        let turn1_user = synthetic_timeline_item(
            &session_id,
            1,
            vibex_core::TimelineItemKind::UserMessage,
            "Turn 1 prompt",
        );
        let turn1_reply = synthetic_timeline_item(
            &session_id,
            2,
            vibex_core::TimelineItemKind::AgentMessage,
            "Turn 1 reply",
        );
        let turn2_user = synthetic_timeline_item(
            &session_id,
            10,
            vibex_core::TimelineItemKind::UserMessage,
            "Turn 2 prompt",
        );
        let turn2_tail = synthetic_timeline_item(
            &session_id,
            200,
            vibex_core::TimelineItemKind::AgentMessage,
            "Turn 2 tail",
        );

        let rt = tokio::runtime::Runtime::new().unwrap();

        // Case 1: initial page cut mid-turn (`starts_at_turn_start: false`).
        // Walking back fetches Turn 2's start, then Turn 1 so 2 whole turns are loaded.
        let mid_turn_page = vibex_core::TimelinePage {
            session_id: session_id.clone(),
            items: vec![turn2_tail.clone()],
            start_sequence: Some(200),
            end_sequence: Some(200),
            has_older: true,
            has_newer: false,
            starts_at_turn_start: false,
            leading_turn_start: Some(vibex_core::TimelineTurnStart {
                sequence: 10,
                timestamp_ms: 10_000,
            }),
            omitted: None,
        };
        let mut cursors = Vec::new();
        let aligned = rt.block_on(super::align_timeline_window_to_turn_start(
            mid_turn_page,
            2,
            |before| {
                cursors.push(before);
                let session_id = session_id.clone();
                let turn1_user = turn1_user.clone();
                let turn1_reply = turn1_reply.clone();
                let turn2_user = turn2_user.clone();
                async move {
                    if before == 200 {
                        Ok(vibex_core::TimelinePage {
                            session_id,
                            items: vec![turn2_user],
                            start_sequence: Some(10),
                            end_sequence: Some(10),
                            has_older: true,
                            has_newer: true,
                            starts_at_turn_start: true,
                            leading_turn_start: None,
                            omitted: None,
                        })
                    } else {
                        Ok(vibex_core::TimelinePage {
                            session_id,
                            items: vec![turn1_user, turn1_reply],
                            start_sequence: Some(1),
                            end_sequence: Some(2),
                            has_older: false,
                            has_newer: true,
                            starts_at_turn_start: true,
                            leading_turn_start: None,
                            omitted: None,
                        })
                    }
                }
            },
        ));
        assert_eq!(cursors, vec![200, 10]);
        assert!(aligned.starts_at_turn_start);
        assert!(!aligned.has_older);
        assert_eq!(
            aligned
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 10, 200]
        );

        // Case 2: initial page ALREADY contains 2 complete turns (`has_older: true`).
        // Must not spend an extra RPC.
        let two_turn_page = vibex_core::TimelinePage {
            session_id: session_id.clone(),
            items: vec![turn1_user, turn1_reply, turn2_user, turn2_tail],
            start_sequence: Some(1),
            end_sequence: Some(200),
            has_older: true,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        };
        let mut extra_calls = 0usize;
        let unchanged = rt.block_on(super::align_timeline_window_to_turn_start(
            two_turn_page,
            2,
            |_before| {
                extra_calls += 1;
                async { unreachable!("page with 2 whole turns must not walk back") }
            },
        ));
        assert_eq!(extra_calls, 0);
        assert!(unchanged.has_older);
        assert_eq!(unchanged.items.len(), 4);
    }

    #[component]
    fn ApplyPageAndOlderCheckView() -> impl IntoElement {
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        let session_id = vibex_core::VibexSessionId::new();
        service.active.set(Some(session_id.as_str().to_owned()));

        let initial_lead = vibex_core::TimelineTurnStart {
            sequence: 50,
            timestamp_ms: 50_000,
        };
        service.apply_page(
            &session_id,
            vibex_core::TimelinePage {
                session_id: session_id.clone(),
                items: vec![synthetic_timeline_item(
                    &session_id,
                    100,
                    vibex_core::TimelineItemKind::AgentMessage,
                    "Latest reply",
                )],
                start_sequence: Some(100),
                end_sequence: Some(100),
                has_older: true,
                has_newer: false,
                starts_at_turn_start: false,
                leading_turn_start: Some(initial_lead),
                omitted: None,
            },
        );
        assert_eq!(
            service.model.borrow().leading_turn_start,
            Some(initial_lead)
        );
        assert!(service.has_older.get_untracked());

        // Overlapping older page (contains seq 50 and overlapping seq 100) must fall
        // back to normalized merge instead of being silently dropped.
        service.apply_older_page(
            &session_id,
            100,
            vibex_core::TimelinePage {
                session_id: session_id.clone(),
                items: vec![
                    synthetic_timeline_item(
                        &session_id,
                        50,
                        vibex_core::TimelineItemKind::UserMessage,
                        "Earlier prompt",
                    ),
                    synthetic_timeline_item(
                        &session_id,
                        100,
                        vibex_core::TimelineItemKind::AgentMessage,
                        "Latest reply",
                    ),
                ],
                start_sequence: Some(50),
                end_sequence: Some(100),
                has_older: true,
                has_newer: true,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            },
        );
        assert_eq!(
            service
                .model
                .borrow()
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![50, 100]
        );
        assert_eq!(service.model.borrow().leading_turn_start, None);
        assert!(service.has_older.get_untracked());

        // An empty older page must clear `has_older` to prevent auto-load loops.
        service.apply_older_page(
            &session_id,
            50,
            vibex_core::TimelinePage {
                session_id: session_id.clone(),
                items: Vec::new(),
                start_sequence: None,
                end_sequence: None,
                has_older: true,
                has_newer: true,
                starts_at_turn_start: false,
                leading_turn_start: None,
                omitted: None,
            },
        );
        assert!(!service.has_older.get_untracked());

        service.shutdown();
        view().child(text("apply-older-ok"))
    }

    #[test]
    fn apply_page_preserves_leading_turn_start_and_handles_older_edge_cases() {
        let config = EngineConfig::new(Root::of::<ApplyPageAndOlderCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("apply-older-ok").unwrap();
    }

    #[component]
    fn RunningTurnPreservedAcrossLoadsView() -> impl IntoElement {
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        let session_id = vibex_core::VibexSessionId::new();
        service.active.set(Some(session_id.as_str().to_owned()));
        service
            .session_states
            .borrow_mut()
            .insert(session_id.as_str().to_owned(), AgentSessionState::Running);

        // 1. Initial window [10, 11], then user loads older [1, 2] (reaching start),
        //    then live running turn [12, 13] streams in over WebSocket.
        service.apply_page(
            &session_id,
            vibex_core::TimelinePage {
                session_id: session_id.clone(),
                items: vec![
                    synthetic_timeline_item(
                        &session_id,
                        10,
                        vibex_core::TimelineItemKind::UserMessage,
                        "Turn 2 prompt",
                    ),
                    synthetic_timeline_item(
                        &session_id,
                        11,
                        vibex_core::TimelineItemKind::AgentMessage,
                        "Turn 2 reply",
                    ),
                ],
                start_sequence: Some(10),
                end_sequence: Some(11),
                has_older: true,
                has_newer: false,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            },
        );
        service.apply_older_page(
            &session_id,
            10,
            vibex_core::TimelinePage {
                session_id: session_id.clone(),
                items: vec![
                    synthetic_timeline_item(
                        &session_id,
                        1,
                        vibex_core::TimelineItemKind::UserMessage,
                        "Turn 1 prompt",
                    ),
                    synthetic_timeline_item(
                        &session_id,
                        2,
                        vibex_core::TimelineItemKind::AgentMessage,
                        "Turn 1 reply",
                    ),
                ],
                start_sequence: Some(1),
                end_sequence: Some(2),
                has_older: false,
                has_newer: true,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            },
        );
        let live_user = synthetic_timeline_item(
            &session_id,
            12,
            vibex_core::TimelineItemKind::UserMessage,
            "Running turn prompt",
        );
        let mut live_agent = synthetic_timeline_item(
            &session_id,
            13,
            vibex_core::TimelineItemKind::AgentMessage,
            "Streaming reply in progress",
        );
        if let vibex_core::TimelinePayload::AgentMessage(ref mut msg) = live_agent.payload {
            msg.is_final = false;
        }
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 12,
            item: live_user.clone(),
        }));
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 13,
            item: live_agent.clone(),
        }));

        // 2. An incremental reload fallback returns a stale newest window [10, 11]:
        //    it must preserve BOTH the live running turn [12, 13] AND the already-loaded
        //    older history [1, 2] (with `has_older` staying false).
        let stale_window = vibex_core::TimelinePage {
            session_id: session_id.clone(),
            items: vec![
                synthetic_timeline_item(
                    &session_id,
                    10,
                    vibex_core::TimelineItemKind::UserMessage,
                    "Turn 2 prompt",
                ),
                synthetic_timeline_item(
                    &session_id,
                    11,
                    vibex_core::TimelineItemKind::AgentMessage,
                    "Turn 2 reply",
                ),
            ],
            start_sequence: Some(10),
            end_sequence: Some(11),
            has_older: true,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        };
        service.apply_timeline_outcome(
            &session_id,
            super::TimelineFetchOutcome::Full(stale_window.clone()),
        );
        assert_eq!(
            service
                .model
                .borrow()
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 10, 11, 12, 13]
        );
        assert!(!service.has_older.get_untracked());
        assert!(service.timeline.with_untracked(|entries| {
            entries
                .iter()
                .any(|entry| entry.body.contains("Running turn prompt"))
                && entries
                    .iter()
                    .any(|entry| entry.body.contains("Streaming reply in progress"))
        }));

        // 3. Explicit `Full` reload (e.g. edit/rollback) replaces the window verbatim.
        service.apply_timeline_outcome_with_mode(
            &session_id,
            super::TimelineFetchOutcome::Full(stale_window.clone()),
            super::TimelineReloadMode::Full,
        );
        assert_eq!(
            service
                .model
                .borrow()
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![10, 11]
        );
        assert!(service.has_older.get_untracked());

        // 4. Cold open (`model.session_id == None`): a stale `apply_older_page`
        //    must be ignored, while live WS events arriving before the first page
        //    must be buffered and replayed once the initial page lands.
        service.clear_active_session_chrome();
        service.apply_older_page(
            &session_id,
            10,
            vibex_core::TimelinePage {
                session_id: session_id.clone(),
                items: vec![synthetic_timeline_item(
                    &session_id,
                    1,
                    vibex_core::TimelineItemKind::UserMessage,
                    "Stale older page",
                )],
                start_sequence: Some(1),
                end_sequence: Some(1),
                has_older: false,
                has_newer: true,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            },
        );
        assert!(service.model.borrow().items.is_empty());

        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 12,
            item: live_user,
        }));
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 13,
            item: live_agent,
        }));
        service
            .apply_timeline_outcome(&session_id, super::TimelineFetchOutcome::Full(stale_window));
        assert_eq!(
            service
                .model
                .borrow()
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![10, 11, 12, 13]
        );
        assert!(service.timeline.with_untracked(|entries| {
            entries
                .iter()
                .any(|entry| entry.body.contains("Running turn prompt"))
                && entries
                    .iter()
                    .any(|entry| entry.body.contains("Streaming reply in progress"))
        }));

        service.shutdown();
        view().child(text("running-turn-preserved-ok"))
    }

    #[test]
    fn running_turn_survives_incremental_reload_cold_open_and_stale_older_page() {
        let config = EngineConfig::new(Root::of::<RunningTurnPreservedAcrossLoadsView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("running-turn-preserved-ok").unwrap();
    }

    fn test_runtime_option(
        agent: &str,
        provider_id: &str,
        provider_label: &str,
        model_id: &str,
    ) -> vibex_core::SessionRuntimeOption {
        vibex_core::SessionRuntimeOption {
            selection: vibex_core::SessionRuntimeSelection {
                agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                auth_source: vibex_core::RuntimeAuthSource::ProviderProfile {
                    provider_profile_id: vibex_core::ProviderProfileId::parse(provider_id).unwrap(),
                },
                model: vibex_core::RuntimeModelSelection::Explicit {
                    model_id: model_id.to_owned(),
                },
                reasoning_effort: None,
                mode_id: None,
                config_values: std::collections::BTreeMap::new(),
            },
            agent_label: agent.to_owned(),
            auth_source_label: provider_label.to_owned(),
            model_label: model_id.to_owned(),
            availability: vibex_core::RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
            reasoning_efforts: vec![
                vibex_core::SessionConfigValue {
                    value: "low".to_owned(),
                    label: Some("Low".to_owned()),
                },
                vibex_core::SessionConfigValue {
                    value: "high".to_owned(),
                    label: Some("High".to_owned()),
                },
            ],
            modes: vec![
                vibex_core::SessionConfigValue {
                    value: "default".to_owned(),
                    label: Some("Default".to_owned()),
                },
                vibex_core::SessionConfigValue {
                    value: "plan".to_owned(),
                    label: Some("Plan".to_owned()),
                },
            ],
            features: vec![vibex_core::SessionRuntimeFeature {
                id: "fast_mode".to_owned(),
                label: "Fast mode".to_owned(),
                description: None,
                kind: vibex_core::SessionRuntimeFeatureKind::Toggle,
                current_value: None,
                default_value: None,
                values: Vec::new(),
            }],
        }
    }

    #[test]
    fn build_runtime_views_without_catalog_keeps_chip_available_and_preserves_raw_labels() {
        let mut selection =
            test_runtime_option("claude", "provider_openrouter", "OpenRouter", "claude-opus")
                .selection;
        selection.reasoning_effort = Some("high".to_owned());
        selection.mode_id = Some("plan".to_owned());

        let views = super::build_runtime_views(Some(&selection), &[], None);
        let summary = views
            .summary
            .expect("summary should be built without catalog");
        assert!(summary.available);
        assert_eq!(summary.agent_id, "claude");
        assert_eq!(summary.model, "claude-opus");
        assert_eq!(summary.reasoning, "high");
        assert_eq!(summary.mode, "plan");
    }

    #[test]
    fn build_runtime_views_marks_each_agents_remembered_option_preferred() {
        let _guard = super::tests::COPY_PREFERENCE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        let options = vec![
            test_runtime_option("codex", "provider_openai", "OpenAI", "gpt-5.4"),
            test_runtime_option("codex", "provider_azure", "Azure", "gpt-5.4-mini"),
            test_runtime_option("claude", "provider_anthropic", "Anthropic", "claude-sonnet"),
            test_runtime_option("claude", "provider_openrouter", "OpenRouter", "claude-opus"),
        ];
        let mut prefs = crate::runtime_prefs::RuntimePreferences::default();
        prefs.remember(&options[3].selection, &options);
        prefs.remember(&options[0].selection, &options);

        let views = super::build_runtime_views(Some(&options[0].selection), &options, Some(&prefs));
        assert!(views.options[0].selected && views.options[0].preferred);
        assert!(!views.options[1].selected && !views.options[1].preferred);
        assert!(!views.options[2].selected && !views.options[2].preferred);
        assert!(!views.options[3].selected && views.options[3].preferred);
        copy::set_preference(previous);
    }

    #[component]
    fn RuntimeSelectionFlowCheckView() -> impl IntoElement {
        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        *service.runtime_prefs.borrow_mut() = crate::runtime_prefs::RuntimePreferences::default();

        let options = vec![
            test_runtime_option("codex", "provider_openai", "OpenAI", "gpt-5.4"),
            test_runtime_option("codex", "provider_azure", "Azure", "gpt-5.4-mini"),
            test_runtime_option("claude", "provider_anthropic", "Anthropic", "claude-sonnet"),
            test_runtime_option("claude", "provider_openrouter", "OpenRouter", "claude-opus"),
        ];
        *service.new_runtime_options.borrow_mut() = options.clone();
        *service.new_runtime_selection.borrow_mut() = Some(options[0].selection.clone());
        service.rebuild_new_runtime_views();

        // Configure codex + azure + gpt-5.4-mini with low reasoning + fast_mode=true
        service.choose_new_runtime("1");
        service.choose_new_reasoning("low");
        service.choose_new_feature("fast_mode", Some("true"));

        // Switch Agent to claude -> pick openrouter + claude-opus + high + plan
        service.choose_new_agent("claude");
        assert_eq!(
            service
                .new_runtime_summary
                .get_untracked()
                .unwrap()
                .agent_id,
            "claude"
        );
        service.choose_new_runtime("3");
        service.choose_new_reasoning("high");
        service.choose_new_mode("plan");

        // Switch Agent back to codex -> restores azure + gpt-5.4-mini + low + fast_mode=true
        service.choose_new_agent("codex");
        let codex_sel = service.new_runtime_selection.borrow().clone().unwrap();
        assert_eq!(codex_sel.agent_id.as_str(), "codex");
        assert_eq!(codex_sel.auth_source, options[1].selection.auth_source);
        assert_eq!(codex_sel.model.model_id(), Some("gpt-5.4-mini"));
        assert_eq!(codex_sel.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(
            codex_sel.config_values.get("fast_mode").map(String::as_str),
            Some("true")
        );

        // Switch Agent back to claude -> restores openrouter + claude-opus + high + plan
        service.choose_new_agent("claude");
        let claude_sel = service.new_runtime_selection.borrow().clone().unwrap();
        assert_eq!(claude_sel.auth_source, options[3].selection.auth_source);
        assert_eq!(claude_sel.model.model_id(), Some("claude-opus"));
        assert_eq!(claude_sel.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(claude_sel.mode_id.as_deref(), Some("plan"));

        // Switch to another model (claude-sonnet) -> starts clean, then back to claude-opus -> restores high + plan
        service.choose_new_runtime("2");
        let sonnet_sel = service.new_runtime_selection.borrow().clone().unwrap();
        assert_eq!(sonnet_sel.model.model_id(), Some("claude-sonnet"));
        assert_eq!(sonnet_sel.reasoning_effort, None);
        assert_eq!(sonnet_sel.mode_id, None);
        service.choose_new_runtime("3");
        let opus_again = service.new_runtime_selection.borrow().clone().unwrap();
        assert_eq!(opus_again.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(opus_again.mode_id.as_deref(), Some("plan"));

        // Live RuntimeSelection event updates an open existing session's composer chip
        let session_id = vibex_core::VibexSessionId::new();
        service.active.set(Some(session_id.as_str().to_owned()));
        service.apply_event(vibex_backend::BackendEvent::RuntimeSelection(
            vibex_core::AgentSessionRuntimeSelectionEvent {
                session_id: session_id.clone(),
                state: vibex_core::AgentSessionRuntimeSelectionState {
                    desired: opus_again.clone(),
                    effective: opus_again.clone(),
                    status: vibex_core::SessionRuntimeSelectionStatus::Ready,
                    session_revision: 1,
                    selection_revision: 1,
                    current_binding_id: None,
                    activation_generation: 1,
                    pending_switch_id: None,
                    actionable_error: None,
                },
                event: None,
            },
        ));
        let live_summary = service
            .runtime_summary
            .get_untracked()
            .expect("live runtime summary should update on RuntimeSelection event");
        assert_eq!(live_summary.agent_id, "claude");
        assert_eq!(live_summary.model, "claude-opus");
        assert!(live_summary.available);

        // Detached runtime update started from a transient Owner survives disposal
        let detached_done = signal(false);
        {
            let transient = Owner::detached();
            transient.run(|| {
                super::detach(async move {
                    let _ = crate::runtime::handle()
                        .spawn(async move {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        })
                        .await;
                    detached_done.set(true);
                });
            });
            transient.dispose();
        }

        service.shutdown();
        view().child(text(move || {
            if detached_done.get() {
                "runtime-flow-ok"
            } else {
                "runtime-flow-waiting"
            }
        }))
    }

    #[test]
    fn runtime_selection_remembers_agent_model_options_and_detached_refresh_survives_owner() {
        let config = EngineConfig::new(Root::of::<RuntimeSelectionFlowCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("runtime-flow-ok").unwrap();
    }

    #[component]
    fn PaletteLifecycleCheckView() -> impl IntoElement {
        use super::PaletteStatus;

        let service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let ws_id = WorkspaceId::new();
        let proj_id = vibex_core::ProjectId::new();
        let options = vec![test_runtime_option(
            "claude",
            "provider_anthropic",
            "Anthropic",
            "claude-sonnet",
        )];

        // 1. Typing `/` or `@` in New Session while choices are still loading
        //    immediately enters `Loading` instead of silently dropping the trigger.
        service.new_session_open.set(true);
        service.new_choices_busy.set(true);
        service.new_prompt.set("/".to_owned());
        service.query_commands("");
        assert_eq!(
            service.commands_status.get_untracked(),
            PaletteStatus::Loading
        );
        assert!(service.commands_scope.borrow().is_none());

        service.new_prompt.set("帮我看看@".to_owned());
        service.query_mentions("");
        assert_eq!(
            service.mentions_status.get_untracked(),
            PaletteStatus::Loading
        );
        assert!(service.mentions_scope.borrow().is_none());

        // 2. `@` mention discovery in New Session resolves as soon as a
        //    workspace is available even without an Agent selection yet.
        service.new_choices_busy.set(false);
        service.new_workspace.set(Some(ws_id.as_str().to_owned()));
        let mention_scope = service
            .active_palette_scope(vibex_core::AgentCommandTrigger::Mention)
            .expect("mention scope only needs workspace_id");
        assert_eq!(mention_scope.workspace_id.as_ref(), Some(&ws_id));
        assert!(mention_scope.agent_id.is_none());
        assert!(
            service
                .active_palette_scope(vibex_core::AgentCommandTrigger::Slash)
                .is_none(),
            "slash discovery still waits for an Agent id"
        );

        // 3. Once new-session choices arrive, `apply_new_session_choices`
        //    automatically triggers discovery for any active trigger in `new_prompt`.
        service.new_prompt.set("帮我检查 /rev".to_owned());
        let workspace = test_workspace_summary(&proj_id, &ws_id);
        service.apply_new_session_choices(
            vec![workspace],
            vibex_core::SessionRuntimeOptionCatalog {
                revision: 1,
                agents: Vec::new(),
                auth_sources: Vec::new(),
                options,
            },
            Some(ws_id.as_str().to_owned()),
            None,
            true,
            service.new_runtime_edit_gen.get(),
        );
        let slash_scope = service
            .active_palette_scope(vibex_core::AgentCommandTrigger::Slash)
            .expect("slash scope ready once choices arrive");
        assert_eq!(
            service.commands_status.get_untracked(),
            PaletteStatus::Loading
        );
        assert_eq!(
            service.commands_in_flight.borrow().as_ref(),
            Some(&slash_scope)
        );
        assert!(
            service.commands_scope.borrow().is_none(),
            "in-flight query must not pre-populate loaded scope"
        );

        // 4. Closing New Session mid-fetch must clear in-flight state and status
        //    without poisoning `commands_scope`, so reopening retries cleanly.
        let gen_before_close = service.commands_generation.get();
        service.clear_visible_palettes();
        assert_eq!(service.commands_status.get_untracked(), PaletteStatus::Idle);
        assert!(service.commands_in_flight.borrow().is_none());
        assert!(service.commands_scope.borrow().is_none());
        assert_ne!(service.commands_generation.get(), gen_before_close);

        service.query_commands("rev");
        assert_eq!(
            service.commands_status.get_untracked(),
            PaletteStatus::Loading
        );
        assert_eq!(
            service.commands_in_flight.borrow().as_ref(),
            Some(&slash_scope)
        );

        // 5. An empty cached result does not lock out a fresh `/` trigger after
        //    returning to `Idle`, while avoiding redundant fetches while `Ready`.
        *service.commands_in_flight.borrow_mut() = None;
        *service.commands_scope.borrow_mut() = Some(slash_scope);
        service.commands_catalog.borrow_mut().clear();
        service.commands_status.set(PaletteStatus::Ready);
        let gen_while_ready = service.commands_generation.get();
        service.query_commands("rev");
        assert_eq!(
            service.commands_generation.get(),
            gen_while_ready,
            "continuing an active query while Ready reuses empty result"
        );

        service.commands_status.set(PaletteStatus::Idle);
        service.query_commands("");
        assert_eq!(
            service.commands_status.get_untracked(),
            PaletteStatus::Loading,
            "a fresh `/` from Idle retries instead of staying stuck on an empty cache"
        );
        assert_ne!(service.commands_generation.get(), gen_while_ready);

        service.shutdown();
        view().child(text("palette-lifecycle-ok"))
    }

    #[test]
    fn palette_loading_recovery_and_new_session_scope_readiness() {
        let config = EngineConfig::new(Root::of::<PaletteLifecycleCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("palette-lifecycle-ok").unwrap();
    }

    #[test]
    fn armed_mentions_match_after_trimming_trailing_space() {
        let agent_ref = vibex_core::VibexUseMention::agent(
            &vibex_core::AgentId::parse("codex").unwrap(),
            &vibex_core::VibexUseRef::runtime_option("codex"),
            Some("@Codex"),
        );
        let session_ref = vibex_core::VibexUseMention::session(
            &vibex_core::VibexSessionId::new(),
            Some("@Review"),
        );
        let armed = vec![
            ("@Codex ".to_owned(), agent_ref.clone()),
            ("@Review ".to_owned(), session_ref.clone()),
        ];

        // Trailing mention after `.trim()` still matches without the trailing space.
        let matched = super::armed_mentions_matching(&armed, "Please ask @Codex");
        assert_eq!(matched, vec![agent_ref.clone()]);

        // Both mentions match when present; deleted ones are dropped.
        let both = super::armed_mentions_matching(&armed, "@Codex check @Review");
        assert_eq!(both, vec![agent_ref, session_ref]);
        assert!(super::armed_mentions_matching(&armed, "plain prompt").is_empty());
    }

    #[test]
    fn command_entries_show_file_reference_paths_and_drop_legacy_delegate_now() {
        let file_entry = vibex_core::AgentCommandEntry {
            id: "reference:file:crates/vibex-mobile-ui/src/lib.rs".into(),
            trigger: vibex_core::AgentCommandTrigger::Mention,
            source_kind: vibex_core::AgentCommandSourceKind::Reference,
            label: "@lib.rs".into(),
            description: None,
            insertion_text: "@crates/vibex-mobile-ui/src/lib.rs ".into(),
            command_name: None,
            provider_kind: Some(vibex_core::ProviderKind::Acp),
            prompt_id: None,
            skill_id: None,
            reference_path: Some("crates/vibex-mobile-ui/src/lib.rs".into()),
            selection_behavior: vibex_core::AgentCommandSelectionBehavior::Insert,
            execution_behavior: vibex_core::AgentCommandExecutionBehavior::None,
            destructive: false,
            metadata: Vec::new(),
        };
        let legacy_delegate = vibex_core::AgentCommandEntry {
            id: "delegate:now:codex".into(),
            trigger: vibex_core::AgentCommandTrigger::Mention,
            source_kind: vibex_core::AgentCommandSourceKind::Reference,
            label: "Delegate to Codex".into(),
            description: Some("Legacy".into()),
            insertion_text: "@Codex ".into(),
            command_name: None,
            provider_kind: None,
            prompt_id: None,
            skill_id: None,
            reference_path: None,
            selection_behavior: vibex_core::AgentCommandSelectionBehavior::Insert,
            execution_behavior: vibex_core::AgentCommandExecutionBehavior::None,
            destructive: false,
            metadata: vec![vibex_core::ProviderBindingMetadata {
                key: super::COMPOSER_DELEGATE_NOW_KEY.into(),
                value: "true".into(),
            }],
        };
        let discovery = vibex_core::AgentCommandDiscovery {
            response: vibex_core::AgentCommandDiscoverResponse {
                entries: vec![file_entry],
                diagnostics: Vec::new(),
            },
            slash_commands: true,
            skills: true,
            quick_phrases: Vec::new(),
            delegation_entries: vec![legacy_delegate],
            session_entries: Vec::new(),
        };

        let entries = super::command_entries(discovery);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "@lib.rs");
        assert_eq!(entries[0].description, "crates/vibex-mobile-ui/src/lib.rs");
        assert_eq!(entries[0].insertion, "@crates/vibex-mobile-ui/src/lib.rs ");
    }

    #[test]
    fn parse_slash_command_invocation_ignores_filesystem_paths() {
        assert_eq!(
            super::parse_slash_command_invocation("/review"),
            Some(("review".into(), None))
        );
        assert_eq!(
            super::parse_slash_command_invocation("/review src/lib.rs"),
            Some(("review".into(), Some("src/lib.rs".into())))
        );
        assert_eq!(super::parse_slash_command_invocation("/usr/bin/env"), None);
        assert_eq!(super::parse_slash_command_invocation("hello /review"), None);
    }

    #[test]
    fn palette_scope_builds_workspace_and_query_scoped_discovery_requests() {
        let workspace_id = vibex_core::WorkspaceId::new();
        let agent_id = vibex_core::AgentId::parse("codex").unwrap();
        let scope = super::PaletteScope {
            new_session: true,
            session_id: None,
            workspace_id: Some(workspace_id.clone()),
            agent_id: Some(agent_id.clone()),
            provider_profile_id: None,
        };

        let mention_req = scope.discover_request(
            vibex_core::AgentCommandTrigger::Mention,
            Some("crates/vibex-mobile-ui/".to_owned()),
            80,
        );
        assert_eq!(mention_req.session_id, None);
        assert_eq!(mention_req.workspace_id, Some(workspace_id));
        assert_eq!(mention_req.agent_id, Some(agent_id));
        assert_eq!(
            mention_req.query.as_deref(),
            Some("crates/vibex-mobile-ui/")
        );
        assert_eq!(mention_req.limit, Some(80));

        let blank_req = scope.discover_request(vibex_core::AgentCommandTrigger::Dollar, None, 40);
        assert_eq!(blank_req.query, None);
        assert_eq!(blank_req.limit, Some(40));
    }

    #[test]
    fn build_human_message_request_preserves_mentions_and_matches_reasoning_effort() {
        let session_id = vibex_core::VibexSessionId::new();
        let selection = vibex_core::SessionRuntimeSelection {
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            auth_source: vibex_core::RuntimeAuthSource::ProviderProfile {
                provider_profile_id: vibex_core::ProviderProfileId::parse("provider_team").unwrap(),
            },
            model: vibex_core::RuntimeModelSelection::Explicit {
                model_id: "gpt-5".into(),
            },
            reasoning_effort: Some("high".into()),
            mode_id: None,
            config_values: Default::default(),
        };
        let mention = vibex_core::VibexUseMention::agent(
            &vibex_core::AgentId::parse("claude").unwrap(),
            &vibex_core::VibexUseRef::runtime_option("claude"),
            Some("@Claude"),
        );
        let request = super::build_human_message_request(
            session_id.clone(),
            selection,
            "Ask @Claude to review".into(),
            Vec::new(),
            vec![mention.clone()],
        );
        assert_eq!(request.mentions, vec![mention]);
        assert_eq!(request.message.session_id, session_id);
        assert_eq!(request.message.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            request.message.desired_runtime.reasoning_effort.as_deref(),
            Some("high")
        );

        let replaced = super::build_replace_user_message_payload(
            4,
            5,
            session_id.clone(),
            request.message.desired_runtime,
            "Edited prompt for @Claude".into(),
            request.mentions.clone(),
        );
        assert_eq!(replaced.user_sequence, 4);
        assert_eq!(replaced.expected_end_sequence, 5);
        assert_eq!(replaced.message.session_id, session_id);
        assert_eq!(replaced.message.mentions, request.mentions);
        assert_eq!(replaced.message.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            replaced.message.desired_runtime.reasoning_effort.as_deref(),
            Some("high")
        );
    }

    struct FakeFileTreeBackend {
        workspace_id: vibex_core::WorkspaceId,
        entries: Vec<(String, vibex_core::FileEntryKind)>,
    }

    impl FakeFileTreeBackend {
        fn list(&self, request: &vibex_core::FileTreeRequest) -> Vec<vibex_core::FileTreeEntry> {
            let base = request
                .path
                .as_deref()
                .unwrap_or("")
                .trim_matches('/')
                .to_owned();
            let max_depth = request.max_depth.unwrap_or(2) as usize;
            let prefix = if base.is_empty() {
                String::new()
            } else {
                format!("{base}/")
            };
            self.entries
                .iter()
                .filter_map(|(path, kind)| {
                    let rel = if prefix.is_empty() {
                        path.as_str()
                    } else {
                        path.strip_prefix(&prefix)?
                    };
                    if rel.is_empty() {
                        return None;
                    }
                    let depth = rel.matches('/').count();
                    if depth > max_depth {
                        return None;
                    }
                    if !request.include_hidden && rel.split('/').any(|seg| seg.starts_with('.')) {
                        return None;
                    }
                    let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                    let parent_path = path.rsplit_once('/').map(|(parent, _)| parent.to_owned());
                    Some(vibex_core::FileTreeEntry {
                        workspace_id: self.workspace_id.clone(),
                        path: path.clone(),
                        name: name.clone(),
                        kind: *kind,
                        parent_path,
                        size_bytes: None,
                        modified_at_ms: None,
                        ignored: false,
                        hidden: name.starts_with('.'),
                    })
                })
                .collect()
        }
    }

    impl vibex_backend::FileBackend for FakeFileTreeBackend {
        fn file_tree(
            &self,
            request: vibex_core::FileTreeRequest,
        ) -> vibex_backend::BackendFuture<'_, Vec<vibex_core::FileTreeEntry>> {
            let entries = self.list(&request);
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(10)).await;
                Ok(entries)
            })
        }

        fn search_files(
            &self,
            _request: vibex_core::FileSearchRequest,
        ) -> vibex_backend::BackendFuture<'_, Vec<vibex_core::FileSearchResult>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn read_file(
            &self,
            _request: vibex_core::FileReadRequest,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::FileReadResponse> {
            Box::pin(async {
                Err(vibex_backend::BackendError::failed(
                    "unsupported",
                    "not used in tree test",
                ))
            })
        }

        fn read_file_bytes(
            &self,
            _workspace_id: vibex_core::WorkspaceId,
            _path: String,
            _max_bytes: usize,
        ) -> vibex_backend::BackendFuture<'_, Vec<u8>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn write_file(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::FileWriteRequest>,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::FileReadResponse> {
            Box::pin(async {
                Err(vibex_backend::BackendError::failed(
                    "unsupported",
                    "not used in tree test",
                ))
            })
        }

        fn create_directory(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::FileMutationRequest>,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::FileTreeEntry> {
            Box::pin(async {
                Err(vibex_backend::BackendError::failed(
                    "unsupported",
                    "not used in tree test",
                ))
            })
        }

        fn copy_path(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::FileMutationRequest>,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::FileTreeEntry> {
            Box::pin(async {
                Err(vibex_backend::BackendError::failed(
                    "unsupported",
                    "not used in tree test",
                ))
            })
        }

        fn rename_path(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::FileMutationRequest>,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::FileTreeEntry> {
            Box::pin(async {
                Err(vibex_backend::BackendError::failed(
                    "unsupported",
                    "not used in tree test",
                ))
            })
        }

        fn delete_path(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::FileMutationRequest>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
    }

    #[component]
    fn FileTreeExpansionFlowView() -> impl IntoElement {
        use vibex_core::FileEntryKind::{Directory, File};

        let workspace_id = vibex_core::WorkspaceId::new();
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.file_backend = Arc::new(FakeFileTreeBackend {
            workspace_id: workspace_id.clone(),
            entries: vec![
                ("packaging".into(), Directory),
                ("packaging/aur".into(), Directory),
                ("packaging/aur/vibex-bin".into(), Directory),
                ("packaging/aur/vibex-bin/PKGBUILD".into(), File),
                ("packaging/aur/vibex-bin/.SRCINFO".into(), File),
                ("skills".into(), Directory),
                ("skills/system".into(), Directory),
                ("skills/system/run-workflow".into(), Directory),
                ("skills/system/run-workflow/SKILL.md".into(), File),
                ("apps".into(), Directory),
                ("apps/desktop".into(), Directory),
                ("apps/desktop/src".into(), Directory),
                ("apps/desktop/src/main.rs".into(), File),
                ("apps/mobile".into(), Directory),
                ("apps/mobile/Cargo.toml".into(), File),
                ("deep".into(), Directory),
                ("deep/l1".into(), Directory),
                ("deep/l1/l2".into(), Directory),
                ("deep/l1/l2/l3".into(), Directory),
                ("deep/l1/l2/l3/l4".into(), Directory),
                ("deep/l1/l2/l3/l4/l5".into(), Directory),
                ("deep/l1/l2/l3/l4/l5/leaf.rs".into(), File),
            ],
        });
        service
            .active
            .set(Some(vibex_core::VibexSessionId::new().as_str().to_owned()));
        *service.files_workspace.borrow_mut() = Some(workspace_id);
        let status = signal("loading".to_owned());
        let flow = service.clone();
        spawn(async move {
            flow.load_tree(String::new());
            for _ in 0..40 {
                timer(Duration::from_millis(20)).await;
                if flow
                    .files_entries
                    .with_untracked(|rows| rows.iter().any(|r| r.path == "packaging/aur"))
                {
                    break;
                }
            }
            // Compacted root chains show their full joined segment names instead of only the leaf.
            let initial_rows = flow.files_entries.get_untracked();
            assert_eq!(
                initial_rows
                    .iter()
                    .find(|r| r.path == "packaging/aur")
                    .map(|r| r.name.as_str()),
                Some("packaging / aur")
            );
            assert_eq!(
                initial_rows
                    .iter()
                    .find(|r| r.path == "skills/system")
                    .map(|r| r.name.as_str()),
                Some("skills / system")
            );

            // Expand compacted chains + nested 2nd-level folder + deep 6-level chain.
            flow.toggle_directory("packaging/aur");
            flow.toggle_directory("skills/system");
            flow.toggle_directory("apps");
            flow.toggle_directory("deep/l1");
            for _ in 0..60 {
                timer(Duration::from_millis(20)).await;
                let ready = flow.files_entries.with_untracked(|rows| {
                    rows.iter()
                        .any(|r| r.path == "packaging/aur/vibex-bin/PKGBUILD")
                        && rows
                            .iter()
                            .any(|r| r.path == "packaging/aur/vibex-bin/.SRCINFO")
                        && rows
                            .iter()
                            .any(|r| r.path == "skills/system/run-workflow/SKILL.md")
                        && rows.iter().any(|r| r.path == "apps/desktop/src")
                        && rows.iter().any(|r| r.path == "deep/l1/l2/l3/l4/l5/leaf.rs")
                });
                if ready {
                    break;
                }
            }

            // Now expand the 2nd-level nested folder `apps/desktop/src`.
            flow.toggle_directory("apps/desktop/src");
            for _ in 0..40 {
                timer(Duration::from_millis(20)).await;
                if flow.files_entries.with_untracked(|rows| {
                    rows.iter().any(|r| r.path == "apps/desktop/src/main.rs")
                }) {
                    break;
                }
            }

            let rows = flow.files_entries.get_untracked();
            assert!(
                rows.iter()
                    .any(|r| r.path == "packaging/aur/vibex-bin/PKGBUILD")
            );
            assert!(
                rows.iter()
                    .any(|r| r.path == "packaging/aur/vibex-bin/.SRCINFO")
            );
            assert!(
                rows.iter()
                    .any(|r| r.path == "skills/system/run-workflow/SKILL.md")
            );
            assert!(rows.iter().any(|r| r.path == "apps/desktop/src/main.rs"));
            assert!(rows.iter().any(|r| r.path == "deep/l1/l2/l3/l4/l5/leaf.rs"));
            assert!(
                rows.iter().all(|r| !r.loading),
                "no folder row stays stuck in loading state"
            );
            flow.shutdown();
            status.set("file-tree-flow-ok".to_owned());
        });

        view().child(text(move || status.get()))
    }

    #[test]
    fn file_tree_expands_compacted_nested_and_deep_folders_with_hidden_files() {
        let config = EngineConfig::new(Root::of::<FileTreeExpansionFlowView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("file-tree-flow-ok").unwrap();
    }

    #[component]
    fn FileTreeRealUiView() -> impl IntoElement {
        use vibex_core::FileEntryKind::{Directory, File};

        let workspace_id = vibex_core::WorkspaceId::new();
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.file_backend = Arc::new(FakeFileTreeBackend {
            workspace_id: workspace_id.clone(),
            entries: vec![
                ("packaging".into(), Directory),
                ("packaging/aur".into(), Directory),
                ("packaging/aur/vibex-bin".into(), Directory),
                ("packaging/aur/vibex-bin/PKGBUILD".into(), File),
                ("packaging/aur/vibex-bin/.SRCINFO".into(), File),
                ("skills".into(), Directory),
                ("skills/system".into(), Directory),
                ("skills/system/run-workflow".into(), Directory),
                ("skills/system/run-workflow/SKILL.md".into(), File),
                ("apps".into(), Directory),
                ("apps/desktop".into(), Directory),
                ("apps/desktop/Cargo.toml".into(), File),
                ("apps/desktop/src".into(), Directory),
                ("apps/desktop/src/main.rs".into(), File),
                ("apps/mobile".into(), Directory),
                ("apps/mobile/Cargo.toml".into(), File),
            ],
        });
        service
            .active
            .set(Some(vibex_core::VibexSessionId::new().as_str().to_owned()));
        *service.files_workspace.borrow_mut() = Some(workspace_id);
        service.load_tree(String::new());

        let host = vibex_mobile_ui::screens::files::FilesHost {
            entries: service.files_entries,
            search: service.files_search,
            searching: service.files_searching,
            path: service.files_path,
            file: service.files_preview,
            error: service.files_error,
            on_search: {
                let service = service.clone();
                Rc::new(move |query: &str, options| service.search_files(query, options))
            },
            on_refresh: {
                let service = service.clone();
                Rc::new(move || service.load_tree(String::new()))
            },
            on_collapse: {
                let service = service.clone();
                Rc::new(move || service.toggle_all_folders())
            },
            on_open_dir: {
                let service = service.clone();
                Rc::new(move |path: &str| service.toggle_directory(path))
            },
            on_open_file: {
                let service = service.clone();
                Rc::new(move |path: &str, line| service.open_file(path.to_owned(), line))
            },
            on_back: {
                let service = service.clone();
                Rc::new(move || service.files_back())
            },
        };
        vibex_mobile_ui::screens::files::files(host)
    }

    #[test]
    fn file_tree_ui_row_press_expands_compacted_and_second_level_folders() {
        let mut config = EngineConfig::new(Root::of::<FileTreeRealUiView>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1200.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("packaging / aur").unwrap();
        app.wait_for("skills / system").unwrap();
        app.wait_for("apps").unwrap();

        // Tapping compacted single-child folder rows inside virtual_list's dynamic rows
        // must survive the row rebuild and reveal their deeper children.
        app.press("packaging / aur").unwrap();
        app.wait_for("PKGBUILD").unwrap();
        app.wait_for(".SRCINFO").unwrap();

        app.press("skills / system").unwrap();
        app.wait_for("SKILL.md").unwrap();

        // Expanding a 1st-level folder and then its 2nd-level and 3rd-level children
        // must reveal nested folder contents instead of opening empty.
        app.press("apps").unwrap();
        app.wait_for("desktop").unwrap();
        app.press("desktop").unwrap();
        app.wait_for("src").unwrap();
        app.press("src").unwrap();
        app.wait_for("main.rs").unwrap();
    }

    #[test]
    fn mobile_timeline_resume_plan_handles_settled_in_progress_and_single_turn() {
        let session_id = vibex_core::VibexSessionId::new();
        let u1 = synthetic_timeline_item(
            &session_id,
            1,
            vibex_core::TimelineItemKind::UserMessage,
            "turn 1",
        );
        let a1 = synthetic_timeline_item(
            &session_id,
            2,
            vibex_core::TimelineItemKind::AgentMessage,
            "answer 1",
        );
        let u2 = synthetic_timeline_item(
            &session_id,
            3,
            vibex_core::TimelineItemKind::UserMessage,
            "turn 2",
        );
        let a2 = synthetic_timeline_item(
            &session_id,
            4,
            vibex_core::TimelineItemKind::AgentMessage,
            "answer 2",
        );

        let mut model = super::TimelineModel::default();
        model.replace_authoritative(
            session_id.clone(),
            vec![u1.clone(), a1.clone(), u2.clone(), a2.clone()],
        );

        // Settled session resumes strictly after its last sequence with no boundary verify.
        let plan = super::build_mobile_timeline_resume_plan(&model, &session_id, false)
            .expect("settled session builds incremental resume plan");
        assert_eq!(plan.after_sequence, 4);
        assert_eq!(plan.verify_first, None);

        // Running session re-reads from the trailing turn's UserMessage with verify_first,
        // preserving earlier settled turns.
        let live_plan = super::build_mobile_timeline_resume_plan(&model, &session_id, true)
            .expect("live multi-turn session builds boundary resume plan");
        assert_eq!(live_plan.after_sequence, 2);
        assert_eq!(live_plan.verify_first, Some((3, u2.id.clone())));

        // Marked lagged also uses the boundary plan.
        model.mark_lagged();
        let lagged_plan = super::build_mobile_timeline_resume_plan(&model, &session_id, false)
            .expect("lagged multi-turn session builds boundary resume plan");
        assert_eq!(lagged_plan.after_sequence, 2);
        assert_eq!(lagged_plan.verify_first, Some((3, u2.id.clone())));

        // Single-turn lagged model has no earlier settled prefix, so it falls back to full page.
        let mut single = super::TimelineModel::default();
        single.replace_authoritative(session_id.clone(), vec![u1, a1]);
        single.mark_lagged();
        assert_eq!(
            super::build_mobile_timeline_resume_plan(&single, &session_id, false),
            None
        );
    }

    fn test_file_entry(
        workspace_id: &WorkspaceId,
        path: &str,
        kind: vibex_core::FileEntryKind,
        size_bytes: Option<u64>,
    ) -> vibex_core::FileTreeEntry {
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        vibex_core::FileTreeEntry {
            workspace_id: workspace_id.clone(),
            path: path.to_owned(),
            name,
            parent_path: path.rsplit_once('/').map(|(parent, _)| parent.to_owned()),
            kind,
            size_bytes,
            modified_at_ms: None,
            hidden: false,
            ignored: false,
        }
    }

    fn test_workspace_summary(
        project_id: &vibex_core::ProjectId,
        workspace_id: &WorkspaceId,
    ) -> vibex_backend::WorkspaceSummary {
        vibex_backend::WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: project_id.clone(),
                name: "vibex".to_owned(),
                root_path: "/work".to_owned(),
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: workspace_id.clone(),
                project_id: project_id.clone(),
                root_path: "/work".to_owned(),
                mode: vibex_core::WorkspaceMode::CurrentCheckout,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            git_branch: Some("main".to_owned()),
        }
    }

    /// A `FileBackend` that counts the reads it answers, so tests can prove a
    /// cache hit performed no request.
    #[derive(Clone)]
    struct CountingFileBackend {
        tree_calls: Arc<std::sync::atomic::AtomicUsize>,
        read_calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl vibex_backend::FileBackend for CountingFileBackend {
        fn file_tree(
            &self,
            request: vibex_core::FileTreeRequest,
        ) -> BackendFuture<'_, Vec<vibex_core::FileTreeEntry>> {
            self.tree_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let workspace_id = request.workspace_id;
            Box::pin(async move {
                Ok(vec![test_file_entry(
                    &workspace_id,
                    "README.md",
                    vibex_core::FileEntryKind::File,
                    Some(12),
                )])
            })
        }

        fn search_files(
            &self,
            _request: vibex_core::FileSearchRequest,
        ) -> BackendFuture<'_, Vec<vibex_core::FileSearchResult>> {
            Box::pin(async move { Ok(Vec::new()) })
        }

        fn read_file(
            &self,
            request: vibex_core::FileReadRequest,
        ) -> BackendFuture<'_, vibex_core::FileReadResponse> {
            self.read_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async move {
                Ok(vibex_core::FileReadResponse {
                    workspace_id: request.workspace_id,
                    path: request.path.clone(),
                    name: "README.md".to_owned(),
                    preview_kind: vibex_core::FilePreviewKind::Markdown,
                    content: Some("# Hello".to_owned()),
                    size_bytes: 7,
                    modified_at_ms: None,
                    language: Some("markdown".to_owned()),
                    truncated: false,
                    encoding: Default::default(),
                    line_ending: Default::default(),
                    content_revision: String::new(),
                })
            })
        }

        fn read_file_bytes(
            &self,
            _workspace_id: WorkspaceId,
            _path: String,
            _max_bytes: usize,
        ) -> BackendFuture<'_, Vec<u8>> {
            Box::pin(async move { Ok(Vec::new()) })
        }

        fn write_file(
            &self,
            _request: MutationRequest<vibex_core::FileWriteRequest>,
        ) -> BackendFuture<'_, vibex_core::FileReadResponse> {
            Box::pin(async move { Err(BackendError::unsupported("noop", "noop")) })
        }

        fn create_directory(
            &self,
            request: MutationRequest<vibex_core::FileMutationRequest>,
        ) -> BackendFuture<'_, vibex_core::FileTreeEntry> {
            let entry = test_file_entry(
                &request.payload.workspace_id,
                &request.payload.path,
                vibex_core::FileEntryKind::Directory,
                None,
            );
            Box::pin(async move { Ok(entry) })
        }

        fn copy_path(
            &self,
            request: MutationRequest<vibex_core::FileMutationRequest>,
        ) -> BackendFuture<'_, vibex_core::FileTreeEntry> {
            let entry = test_file_entry(
                &request.payload.workspace_id,
                request
                    .payload
                    .new_path
                    .as_deref()
                    .unwrap_or(&request.payload.path),
                vibex_core::FileEntryKind::File,
                None,
            );
            Box::pin(async move { Ok(entry) })
        }

        fn rename_path(
            &self,
            request: MutationRequest<vibex_core::FileMutationRequest>,
        ) -> BackendFuture<'_, vibex_core::FileTreeEntry> {
            let entry = test_file_entry(
                &request.payload.workspace_id,
                request
                    .payload
                    .new_path
                    .as_deref()
                    .unwrap_or(&request.payload.path),
                vibex_core::FileEntryKind::File,
                None,
            );
            Box::pin(async move { Ok(entry) })
        }

        fn delete_path(
            &self,
            _request: MutationRequest<vibex_core::FileMutationRequest>,
        ) -> BackendFuture<'_, ()> {
            Box::pin(async move { Ok(()) })
        }
    }

    #[component]
    fn IncrementalSyncAndCacheCheckView() -> impl IntoElement {
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();

        let ws1 = WorkspaceId::new();
        let ws2 = WorkspaceId::new();
        let project_id = vibex_core::ProjectId::new();
        let session_a = vibex_core::VibexSessionId::new();
        let session_b = vibex_core::VibexSessionId::new();
        let session_c = vibex_core::VibexSessionId::new();

        let make_session = |id: &vibex_core::VibexSessionId, ws: &WorkspaceId, updated: i64| {
            vibex_core::AgentSession {
                id: id.clone(),
                project_id: project_id.clone(),
                workspace_id: ws.clone(),
                agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                title: "Session".to_owned(),
                state: vibex_core::AgentSessionState::Idle,
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                workspace_root: "/work".to_owned(),
                workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                created_at_ms: 1_000,
                updated_at_ms: updated,
                last_message_at_ms: updated,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: Default::default(),
                terminal: None,
            }
        };

        let rec_a = make_session(&session_a, &ws1, 10_000);
        let rec_b = make_session(&session_b, &ws1, 20_000);
        let rec_c = make_session(&session_c, &ws2, 30_000);
        service
            .session_records
            .set(vec![rec_a.clone(), rec_b.clone(), rec_c.clone()]);
        service
            .workspace_records
            .set(vec![test_workspace_summary(&project_id, &ws1)]);
        service.workspaces_stale.set(false);

        // Seed a cached runtime catalogue and selection, as a first open would.
        let option = test_runtime_option("codex", "provider_openai", "OpenAI", "gpt-5.4");
        let catalog = vibex_core::SessionRuntimeOptionCatalog {
            revision: 1,
            agents: Vec::new(),
            auth_sources: Vec::new(),
            options: vec![option.clone()],
        };
        service.runtime_catalog.set(Some(catalog));
        service.runtime_catalog_stale.set(false);
        let selection_state = vibex_core::AgentSessionRuntimeSelectionState {
            desired: option.selection.clone(),
            effective: option.selection.clone(),
            status: vibex_core::SessionRuntimeSelectionStatus::Ready,
            session_revision: 1,
            selection_revision: 1,
            current_binding_id: None,
            activation_generation: 1,
            pending_switch_id: None,
            actionable_error: None,
        };

        // A counting backend proves that a cache hit performs no file read.
        let tree_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let read_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        service.file_backend = Arc::new(CountingFileBackend {
            tree_calls: tree_calls.clone(),
            read_calls: read_calls.clone(),
        });

        // 1. Seed session A with a transcript, an expanded row, a runtime
        //    selection, a token usage view and a loaded file tree.
        service.active.set(Some(session_a.as_str().to_owned()));
        *service.files_workspace.borrow_mut() = Some(ws1.clone());
        let page_items = vec![
            synthetic_timeline_item(
                &session_a,
                1,
                vibex_core::TimelineItemKind::UserMessage,
                "hello",
            ),
            synthetic_timeline_item(
                &session_a,
                2,
                vibex_core::TimelineItemKind::AgentMessage,
                "world",
            ),
        ];
        let start_sequence = page_items.first().map(|item| item.sequence);
        let end_sequence = page_items.last().map(|item| item.sequence);
        service.apply_page(
            &session_a,
            vibex_core::TimelinePage {
                session_id: session_a.clone(),
                items: page_items,
                start_sequence,
                end_sequence,
                has_older: false,
                has_newer: false,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            },
        );
        service
            .row_details
            .borrow_mut()
            .insert("row-1".to_owned(), (2, Vec::new()));
        service.apply_runtime_selection(&session_a, selection_state.clone());
        service.token_usage.set(Some(super::TokenUsageView {
            percent: Some(1),
            used: 1_200,
            size: 200_000,
            input: 900,
            output: 300,
        }));
        {
            let mut tree = service.file_tree.borrow_mut();
            tree.reset_workspace(ws1.clone());
            let run = tree.begin_load("");
            assert!(tree.apply_entries(
                &ws1,
                run,
                "",
                vec![test_file_entry(
                    &ws1,
                    "README.md",
                    vibex_core::FileEntryKind::File,
                    Some(7),
                )],
            ));
        }
        service.files_tree_stale.set(false);
        service.publish_file_tree();

        // 2. Switch A -> B inside one workspace: the tree stays loaded and
        //    reopening Files does not re-read the root listing.
        service.stash_active_session();
        assert!(
            service
                .session_cache
                .borrow()
                .contains_key(session_a.as_str())
        );
        *service.reload_in_flight.borrow_mut() = Some(session_b.as_str().to_owned());
        service.open(session_b.as_str());
        assert_eq!(*service.files_workspace.borrow(), Some(ws1.clone()));
        assert_eq!(
            service.file_tree.borrow().load_state(""),
            vibex_desktop_model::FileTreeLoadState::Loaded
        );
        service.open_files();
        assert_eq!(
            tree_calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "reopening Files in the same workspace must not re-fetch a loaded root tree"
        );

        // 3. A live item for the background session lands in its cache even
        //    though another session is on screen.
        service.apply_event(BackendEvent::Timeline(vibex_core::TimelineLiveEvent {
            session_id: session_a.clone(),
            sequence: 3,
            item: synthetic_timeline_item(
                &session_a,
                3,
                vibex_core::TimelineItemKind::AgentMessage,
                "live in background",
            ),
        }));
        assert_eq!(
            service
                .session_cache
                .borrow()
                .get(session_a.as_str())
                .expect("background session stays cached")
                .items
                .len(),
            3
        );

        // 4. Switching back restores instantly, keeping the expanded row, the
        //    runtime selection, the usage view and planning a delta at 3.
        *service.reload_in_flight.borrow_mut() = Some(session_a.as_str().to_owned());
        service.open(session_a.as_str());
        assert_eq!(
            service.conversation.get_untracked(),
            super::ConversationState::Ready
        );
        assert_eq!(service.model.borrow().items.len(), 3);
        assert!(service.row_details.borrow().contains_key("row-1"));
        assert!(service.runtime_state.borrow().is_some());
        assert!(service.token_usage.get_untracked().is_some());
        let resume = service
            .timeline_resume_plan_for_active(&session_a)
            .expect("a cached session builds an incremental resume plan");
        assert_eq!(resume.after_sequence, 3);
        assert_eq!(resume.verify_first, None);

        // An empty delta is a no-op; a forward delta appends in place.
        let rev_before = service.model.borrow().revision;
        service.apply_delta(&session_a, 3, Vec::new());
        assert_eq!(service.model.borrow().revision, rev_before);
        service.apply_delta(
            &session_a,
            3,
            vec![synthetic_timeline_item(
                &session_a,
                4,
                vibex_core::TimelineItemKind::AgentMessage,
                "delta 4",
            )],
        );
        assert_eq!(service.model.borrow().items.len(), 4);
        assert_eq!(service.model.borrow().items.last().unwrap().sequence, 4);

        // 5. A workspace switch stashes ws1 and restores it on the way back.
        *service.reload_in_flight.borrow_mut() = Some(session_c.as_str().to_owned());
        service.open(session_c.as_str());
        assert!(service.workspace_cache.borrow().contains_key(ws1.as_str()));
        *service.reload_in_flight.borrow_mut() = Some(session_a.as_str().to_owned());
        service.open(session_a.as_str());
        assert_eq!(
            service.file_tree.borrow().load_state(""),
            vibex_desktop_model::FileTreeLoadState::Loaded
        );

        // 6. Invalidation routing: Usage refreshes nothing, Management only
        //    marks the catalogue stale, Sidebar only schedules the refresh.
        service.refresh_in_flight.set(true);
        service.refresh_dirty.set(false);
        service.refresh_workspaces_pending.set(false);
        service.apply_event(BackendEvent::ProjectionInvalidated(
            BackendProjection::Usage,
        ));
        assert!(!service.refresh_dirty.get());
        service.apply_event(BackendEvent::ProjectionInvalidated(
            BackendProjection::Management,
        ));
        assert!(!service.refresh_dirty.get());
        assert!(service.runtime_catalog_stale.get());
        service.apply_event(BackendEvent::ProjectionInvalidated(
            BackendProjection::Sidebar,
        ));
        assert!(service.refresh_dirty.get());
        assert!(!service.refresh_workspaces_pending.get());

        // 7. The new-session sheet reuses fresh workspaces and a fresh
        //    catalogue without a request.
        service.runtime_catalog_stale.set(false);
        service.open_new_session();
        assert!(service.new_session_open.get_untracked());
        assert!(!service.new_busy.get_untracked());
        assert_eq!(service.new_workspaces.get_untracked().len(), 1);
        service.new_runtime_open.set(false);
        service.new_session_open.set(false);
        service.clear_visible_palettes();

        // 8. A Files invalidation drops previews and marks the tree stale.
        service.file_preview_cache.borrow_mut().insert(
            (ws1.as_str().to_owned(), "README.md".to_owned()),
            super::CachedFilePreview {
                touched_at_ms: 1,
                preview: super::FilePreview {
                    title: "README.md".to_owned(),
                    body: "# Hello".to_owned(),
                    truncated: false,
                    language: "markdown".to_owned(),
                    kind: FilePreviewKindView::Markdown,
                    image_uri: None,
                    line: None,
                },
            },
        );
        service.apply_event(BackendEvent::ProjectionInvalidated(
            BackendProjection::Files,
        ));
        assert!(service.files_tree_stale.get());
        assert!(service.file_preview_cache.borrow().is_empty());

        service.shutdown();
        view().child(text("incremental-sync-cache-ok"))
    }

    #[test]
    fn incremental_sync_and_caches_avoid_redundant_reloads() {
        let config = EngineConfig::new(Root::of::<IncrementalSyncAndCacheCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("incremental-sync-cache-ok").unwrap();
    }

    /// A backend whose choice reads never answer, so the page is opened while
    /// the first read is still on its way — the state a phone sits in when the
    /// link is slow.
    struct SilentChoicesBackend;

    impl vibex_backend::WorkspaceBackend for SilentChoicesBackend {
        fn list_workspaces(
            &self,
        ) -> vibex_backend::BackendFuture<'_, Vec<vibex_backend::WorkspaceSummary>> {
            Box::pin(std::future::pending())
        }

        fn open_workspace(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::OpenWorkspaceRequest>,
        ) -> vibex_backend::BackendFuture<'_, vibex_backend::WorkspaceSummary> {
            Box::pin(std::future::pending())
        }

        fn get_workspace(
            &self,
            _workspace_id: WorkspaceId,
        ) -> vibex_backend::BackendFuture<'_, vibex_backend::WorkspaceSummary> {
            Box::pin(std::future::pending())
        }

        fn delete_workspace(
            &self,
            _request: vibex_backend::MutationRequest<WorkspaceId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(std::future::pending())
        }

        fn delete_project(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::ProjectId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[component]
    fn NewSessionReopensCheckView() -> impl IntoElement {
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.workspace_backend = Arc::new(SilentChoicesBackend);
        service.workspaces_stale.set(true);
        service.runtime_catalog_stale.set(true);

        // The first ask starts the read the page waits on.
        service.open_new_session();
        assert!(
            service.new_session_open.get_untracked(),
            "the page opens on the first ask"
        );
        assert!(
            service.new_busy.get_untracked(),
            "the choices are still being read"
        );

        // The reader closes it before the read answers...
        service.new_session_open.set(false);

        // ...and asks again. The page must open again, even though that first
        // read has not come back yet.
        service.open_new_session();
        assert!(
            service.new_session_open.get_untracked(),
            "the page opens again while the first read is still on its way"
        );

        service.shutdown();
        view().child(text("new-session-reopens-ok"))
    }

    #[test]
    fn the_new_session_page_reopens_before_its_choices_arrive() {
        let config = EngineConfig::new(Root::of::<NewSessionReopensCheckView>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("new-session-reopens-ok").unwrap();
    }

    struct FakeTerminalAgentState {
        session: AgentSession,
        open_calls: usize,
        second_open_session: Option<AgentSession>,
        restarted_terminal_id: TerminalId,
        restart_calls: usize,
        terminal_backend: FakeTerminalBackend,
    }

    #[derive(Clone)]
    struct FakeTerminalAgentBackend {
        state: Arc<Mutex<FakeTerminalAgentState>>,
    }

    struct PendingEventsSubscription;

    impl vibex_backend::BackendEventSubscription for PendingEventsSubscription {
        fn next(&mut self) -> BackendFuture<'_, Option<BackendEvent>> {
            Box::pin(std::future::pending())
        }
    }

    impl FakeTerminalAgentBackend {
        fn new(
            session: AgentSession,
            restarted_terminal_id: TerminalId,
            terminal_backend: FakeTerminalBackend,
        ) -> Self {
            Self {
                state: Arc::new(Mutex::new(FakeTerminalAgentState {
                    session,
                    open_calls: 0,
                    second_open_session: None,
                    restarted_terminal_id,
                    restart_calls: 0,
                    terminal_backend,
                })),
            }
        }

        fn set_second_open_session(&self, next: AgentSession) {
            self.state.lock().unwrap().second_open_session = Some(next);
        }
    }

    fn make_terminal_agent_session(
        workspace_id: WorkspaceId,
        state: AgentSessionState,
        terminal_id: Option<TerminalId>,
    ) -> AgentSession {
        AgentSession {
            id: VibexSessionId::new(),
            title: "Native Codex".to_owned(),
            project_id: vibex_core::ProjectId::new(),
            workspace_id,
            workspace_root: "/workspace".to_owned(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            last_message_at_ms: 1_000,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: vibex_core::SessionToolSettings::default(),
            transport: vibex_core::SessionTransport::Terminal,
            terminal: Some(Box::new(vibex_core::TerminalSessionFacts {
                terminal_id,
                ..Default::default()
            })),
        }
    }

    impl AgentBackend for FakeTerminalAgentBackend {
        fn subscribe(&self) -> BackendResult<Box<dyn vibex_backend::BackendEventSubscription>> {
            Ok(Box::new(PendingEventsSubscription))
        }

        fn list_sessions(&self, _include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
            let state = self.state.clone();
            Box::pin(async move { Ok(vec![state.lock().unwrap().session.clone()]) })
        }

        fn open_session(&self, _session_id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                guard.open_calls += 1;
                if guard.open_calls >= 2
                    && let Some(next) = guard.second_open_session.take()
                {
                    guard.session = next.clone();
                    return Ok(next);
                }
                Ok(guard.session.clone())
            })
        }

        fn create_session(
            &self,
            _request: MutationRequest<CreateAgentSessionRequest>,
        ) -> BackendFuture<'_, AgentSession> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn restart_terminal_session(
            &self,
            _session_id: VibexSessionId,
        ) -> BackendFuture<'_, AgentSession> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                guard.restart_calls += 1;
                let new_id = guard.restarted_terminal_id.clone();
                guard
                    .terminal_backend
                    .register_session_pty(&new_id, "restarted-agent-output\r\n");
                guard.session.state = AgentSessionState::Running;
                if let Some(facts) = guard.session.terminal.as_mut() {
                    facts.terminal_id = Some(new_id);
                }
                Ok(guard.session.clone())
            })
        }

        fn fetch_timeline(
            &self,
            _request: FetchTimelineRequest,
        ) -> BackendFuture<'_, TimelinePage> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn send_message(
            &self,
            _request: MutationRequest<SendAgentMessageRequest>,
        ) -> BackendFuture<'_, Vec<vibex_core::TimelineItem>> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn continue_turn(
            &self,
            _request: MutationRequest<ContinueAgentTurnRequest>,
        ) -> BackendFuture<'_, Vec<vibex_core::TimelineItem>> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn interrupt(&self, _request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool> {
            Box::pin(async { Ok(false) })
        }

        fn resolve_permission(
            &self,
            _request: MutationRequest<ResolvePermissionRequest>,
        ) -> BackendFuture<'_, vibex_core::TimelineItem> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn resolve_elicitation(
            &self,
            _request: MutationRequest<ResolveElicitationRequest>,
        ) -> BackendFuture<'_, vibex_core::TimelineItem> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn replace_user_message(
            &self,
            _request: MutationRequest<vibex_core::ReplaceUserMessagePayload>,
        ) -> BackendFuture<'_, Vec<vibex_core::TimelineItem>> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn rename_session(
            &self,
            _request: MutationRequest<RenameAgentSessionRequest>,
        ) -> BackendFuture<'_, AgentSession> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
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
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn delete_session(
            &self,
            _request: MutationRequest<VibexSessionId>,
        ) -> BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn probe_agent_runtime_options(
            &self,
            _request: MutationRequest<vibex_core::AgentRuntimeOptionProbeRequest>,
        ) -> BackendFuture<'_, vibex_core::AgentRuntimeOptionProbeResult> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn runtime_selection(
            &self,
            _session_id: VibexSessionId,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn set_desired_runtime(
            &self,
            _request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn cancel_runtime_switch(
            &self,
            _request: MutationRequest<vibex_core::CancelAgentSessionRuntimeSwitchRequest>,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn ensure_default_agent_auth_context(
            &self,
            _request: MutationRequest<AgentId>,
        ) -> BackendFuture<'_, vibex_core::AgentAuthContext> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn refresh_agent_auth_methods(
            &self,
            _request: MutationRequest<AgentId>,
        ) -> BackendFuture<'_, vibex_core::AgentAuthCatalog> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }
    }

    fn build_native_terminal_session_service(
        initial_state: AgentSessionState,
        missing_initial_pty: bool,
        swap_to_fresh_pty_on_refetch: bool,
    ) -> (
        SessionService,
        FakeTerminalBackend,
        FakeTerminalAgentBackend,
    ) {
        let (fake_terminal, workspace_id, _) = FakeTerminalBackend::new(1);
        let session_pty = TerminalId::new();
        let restarted_pty = TerminalId::new();
        if missing_initial_pty {
            fake_terminal.mark_missing(&session_pty);
        } else {
            fake_terminal.register_session_pty(&session_pty, "agent-live-banner\r\n");
        }
        let session =
            make_terminal_agent_session(workspace_id.clone(), initial_state, Some(session_pty));
        let fake_agent =
            FakeTerminalAgentBackend::new(session.clone(), restarted_pty, fake_terminal.clone());
        if swap_to_fresh_pty_on_refetch {
            let fresh_pty = TerminalId::new();
            fake_terminal.register_session_pty(&fresh_pty, "recovered-agent-banner\r\n");
            let mut next_session = session.clone();
            next_session.state = AgentSessionState::Running;
            if let Some(facts) = next_session.terminal.as_mut() {
                facts.terminal_id = Some(fresh_pty);
            }
            fake_agent.set_second_open_session(next_session);
        }
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.backend = Arc::new(fake_agent.clone());
        service.terminal_backend = Arc::new(fake_terminal.clone());
        service.connection.set(ConnectionState::Online);
        service.session_records.set(vec![session.clone()]);
        service.sessions.set(vec![summary(&session, &[])]);
        service.open(session.id.as_str());
        (service, fake_terminal, fake_agent)
    }

    #[component]
    fn LiveNativeTerminalSessionView() -> impl IntoElement {
        let (service, _, _) =
            build_native_terminal_session_service(AgentSessionState::Running, false, false);
        let screen_text = computed(move || {
            service.session_terminal_output_revision.get();
            service
                .session_terminal_ref
                .api::<TerminalApi>()
                .map(|api| api.text())
                .unwrap_or_default()
        });
        let wb_text = computed(move || {
            service.terminal_output_revision.get();
            service
                .terminal_ref
                .api::<TerminalApi>()
                .map(|api| api.text())
                .unwrap_or_default()
        });
        view()
            .size_full()
            .child(vibex_mobile_ui::screens::session::session(service.host()))
            .child(text(move || {
                if screen_text.get().contains("agent-live-banner") {
                    "session-pty-ready"
                } else {
                    "session-pty-waiting"
                }
            }))
            .child(text(move || {
                if wb_text.get().contains("hello from shell 1") {
                    "workbench-pty-ready"
                } else {
                    "workbench-pty-waiting"
                }
            }))
    }

    #[test]
    fn live_native_terminal_session_renders_on_main_view_independently_of_workbench_terminal() {
        let mut app = Headless::start(EngineConfig::new(
            Root::of::<LiveNativeTerminalSessionView>(),
        ))
        .unwrap();
        app.wait_for("id:session-terminal-panel").unwrap();
        app.wait_for("session-pty-ready").unwrap();
        assert!(
            !app.screen().matches("role:button[Changes]").unwrap(),
            "native terminal session must not auto-open the workbench"
        );
        // Open the right-screen workbench and switch to its independent Terminal tab.
        app.press("role:button[Files, Git, and terminal]").unwrap();
        app.wait_for("role:button[Files]").unwrap();
        app.wait_for("role:button[Changes]").unwrap();
        app.wait_for("role:button[Terminal]").unwrap();
        app.press("role:button[Terminal]").unwrap();
        app.wait_for("id:terminal-panel").unwrap();
        app.wait_for("workbench-pty-ready").unwrap();
        app.wait_for("Shell 1").unwrap();
        // Returning to the main view still shows the live Agent session terminal.
        app.press("role:button[Close]").unwrap();
        app.wait_for("id:session-terminal-panel").unwrap();
        app.wait_for("session-pty-ready").unwrap();
    }

    #[component]
    fn ClosedNativeTerminalSessionView() -> impl IntoElement {
        let (service, fake_terminal, _) =
            build_native_terminal_session_service(AgentSessionState::Closed, true, false);
        let screen_text = computed(move || {
            service.session_terminal_output_revision.get();
            service
                .session_terminal_ref
                .api::<TerminalApi>()
                .map(|api| api.text())
                .unwrap_or_default()
        });
        view()
            .size_full()
            .child(vibex_mobile_ui::screens::session::session(service.host()))
            .child(text(move || {
                if service.session_terminal_stopped.get() == Some(TerminalSessionStopped::Exited)
                    && fake_terminal.subscribe_calls().is_empty()
                {
                    "closed-without-stale-subscribe"
                } else if screen_text.get().contains("restarted-agent-output") {
                    "restarted-pty-ready"
                } else {
                    "transitioning"
                }
            }))
    }

    #[test]
    fn closed_native_terminal_session_avoids_not_found_and_can_restart() {
        let mut app = Headless::start(EngineConfig::new(
            Root::of::<ClosedNativeTerminalSessionView>(),
        ))
        .unwrap();
        app.wait_for("The Agent has exited.").unwrap();
        app.wait_for("closed-without-stale-subscribe").unwrap();
        assert!(!app.screen().shows("terminal session was not found"));
        app.press("role:button[Restart Agent]").unwrap();
        app.wait_for("restarted-pty-ready").unwrap();
    }

    #[component]
    fn MissingPtyFallbackView() -> impl IntoElement {
        let (service, _, _) =
            build_native_terminal_session_service(AgentSessionState::Running, true, false);
        view()
            .size_full()
            .child(vibex_mobile_ui::screens::session::session(service.host()))
    }

    #[test]
    fn missing_session_pty_falls_back_to_not_running_placeholder() {
        let mut app =
            Headless::start(EngineConfig::new(Root::of::<MissingPtyFallbackView>())).unwrap();
        app.wait_for("This session's terminal is not running.")
            .unwrap();
        app.wait_for("role:button[Restart Agent]").unwrap();
        assert!(!app.screen().shows("terminal session was not found"));
    }

    #[component]
    fn StalePtyAutoRecoveryView() -> impl IntoElement {
        let (service, _, _) =
            build_native_terminal_session_service(AgentSessionState::Running, true, true);
        let screen_text = computed(move || {
            service.session_terminal_output_revision.get();
            service
                .session_terminal_ref
                .api::<TerminalApi>()
                .map(|api| api.text())
                .unwrap_or_default()
        });
        view()
            .size_full()
            .child(vibex_mobile_ui::screens::session::session(service.host()))
            .child(text(move || {
                if screen_text.get().contains("recovered-agent-banner") {
                    "recovered-pty-ready"
                } else {
                    "recovering"
                }
            }))
    }

    #[test]
    fn stale_session_pty_auto_recovers_when_open_session_returns_fresh_terminal_id() {
        let mut app =
            Headless::start(EngineConfig::new(Root::of::<StalePtyAutoRecoveryView>())).unwrap();
        app.wait_for("recovered-pty-ready").unwrap();
        assert!(!app.screen().shows("terminal session was not found"));
    }

    #[component]
    fn ResumeAndRetryWakeView() -> impl IntoElement {
        let (service, _, _) =
            build_native_terminal_session_service(AgentSessionState::Running, false, false);

        // When online, resume() triggers an immediate liveness probe while keeping the
        // healthy connection open.
        service.connection.set(ConnectionState::Online);
        service.resume();
        let online_resume_ok = service.connection.get_untracked() == ConnectionState::Online
            && service.probe_now.get()
            && !service.retry_now.get();

        // Explicit retry() requests a forced disconnect/reconnect and clears probe_now
        // and any stale connection error.
        service.connection_error.set(Some("proxy switched".into()));
        service.retry();
        let retry_ok = service.connection.get_untracked() == ConnectionState::Connecting
            && service.connection_error.get_untracked().is_none()
            && service.retry_now.get()
            && !service.probe_now.get();

        // When offline, resume() falls through to retry().
        service.retry_now.set(false);
        service.probe_now.set(true);
        service.connection.set(ConnectionState::Offline);
        service.resume();
        let offline_resume_ok = service.connection.get_untracked() == ConnectionState::Connecting
            && service.retry_now.get()
            && !service.probe_now.get();

        // A host network-change event forces a clean reconnect and clears any
        // stale connection error banner.
        service.retry_now.set(false);
        service.probe_now.set(true);
        service.connection.set(ConnectionState::Offline);
        service
            .connection_error
            .set(Some("The runtime could not be reached.".into()));
        service.network_changed();
        let network_changed_ok = service.connection.get_untracked() == ConnectionState::Connecting
            && service.connection_error.get_untracked().is_none()
            && service.retry_now.get()
            && !service.probe_now.get();

        // A non-transient offline error during reload_sessions() immediately
        // schedules a liveness probe so the connection loop wakes right away.
        service.retry_now.set(false);
        service.probe_now.set(false);
        service.connection.set(ConnectionState::Online);
        let offline =
            BackendError::offline("remote_socket_down", "remote WebSocket is not connected");
        service.handle_reload_sessions_error(&offline);
        let offline_reload_wakes_probe = service.connection.get_untracked()
            == ConnectionState::Offline
            && service.probe_now.get();

        // Host network-change flags coalesce repeated callbacks and clear on take.
        crate::host::note_network_changed();
        crate::host::note_network_changed();
        let host_flag_ok =
            crate::host::take_network_changed() && !crate::host::take_network_changed();

        // After shutdown, network_changed() must be a no-op.
        service.retry_now.set(false);
        service.shutdown();
        service.network_changed();
        let shutdown_ignores_network_change = !service.retry_now.get();

        let status = if online_resume_ok
            && retry_ok
            && offline_resume_ok
            && network_changed_ok
            && offline_reload_wakes_probe
            && host_flag_ok
            && shutdown_ignores_network_change
        {
            "resume-retry-wake-ok"
        } else {
            "resume-retry-wake-failed"
        };
        view().size_full().child(text(status))
    }

    #[test]
    fn resume_probes_online_connection_and_retry_forces_reconnect_flags() {
        let mut app =
            Headless::start(EngineConfig::new(Root::of::<ResumeAndRetryWakeView>())).unwrap();
        app.wait_for("resume-retry-wake-ok").unwrap();
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[component]
    fn CapsuleOpenSessionView() -> impl IntoElement {
        let (service, _, _) =
            build_native_terminal_session_service(AgentSessionState::Idle, false, false);
        let idle_id = VibexSessionId::new().as_str().to_owned();
        let running_id = VibexSessionId::new().as_str().to_owned();
        service.sessions.set(vec![
            super::SessionSummary {
                id: idle_id.clone(),
                title: "Idle Session".to_owned(),
                agent: "Claude".to_owned(),
                meta: "1m".to_owned(),
                state: super::SessionState::Idle,
                terminal: false,
                project_id: "proj_1".to_owned(),
                project_name: "Vibex".to_owned(),
                workspace_id: "ws_1".to_owned(),
                workspace_label: "main".to_owned(),
            },
            super::SessionSummary {
                id: running_id.clone(),
                title: "Running Session".to_owned(),
                agent: "Codex".to_owned(),
                meta: "now".to_owned(),
                state: super::SessionState::Running,
                terminal: false,
                project_id: "proj_1".to_owned(),
                project_name: "Vibex".to_owned(),
                workspace_id: "ws_1".to_owned(),
                workspace_label: "main".to_owned(),
            },
        ]);
        service.active.set(Some(idle_id.clone()));

        let snap = service.capsule_status();
        let status_ok = snap
            == super::CapsuleStatusSnapshot {
                state: "running",
                summary: "Running Session".to_owned(),
                session_id: Some(running_id.clone()),
            };

        service.new_session_open.set(true);
        service.team_open.set(true);
        service.open_capsule_session(snap.session_id.as_deref());
        let explicit_open_ok = service.active.get_untracked().as_deref()
            == Some(running_id.as_str())
            && !service.new_session_open.get_untracked()
            && !service.team_open.get_untracked();

        // Falling back to capsule_status() when no explicit id is passed opens
        // the running session instead of staying on an idle one.
        service.active.set(Some(idle_id));
        service.new_session_open.set(true);
        service.open_capsule_session(None);
        let fallback_open_ok = service.active.get_untracked().as_deref()
            == Some(running_id.as_str())
            && !service.new_session_open.get_untracked();

        service.shutdown();
        let status = if status_ok && explicit_open_ok && fallback_open_ok {
            "capsule-open-session-ok"
        } else {
            "capsule-open-session-failed"
        };
        view().size_full().child(text(status))
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[test]
    fn capsule_status_and_open_capsule_session_target_running_session() {
        let mut app =
            Headless::start(EngineConfig::new(Root::of::<CapsuleOpenSessionView>())).unwrap();
        app.wait_for("capsule-open-session-ok").unwrap();
    }
}

#[cfg(test)]
mod background_send_reconciliation_tests {
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use nsh_core::prelude::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;
    use vibex_backend::{
        AgentBackend, BackendError, BackendEvent, BackendFuture, BackendResult, MutationRequest,
        SidebarBackend, WorkspaceBackend, WorkspaceSummary,
    };
    use vibex_core::{
        AgentCommandEntry, AgentCommandExecuteRequest, AgentCommandExecuteResult,
        AgentCommandExecutionBehavior, AgentCommandSelectionBehavior, AgentCommandSourceKind,
        AgentCommandTrigger, AgentId, AgentSession, AgentSessionRuntimeSelectionState,
        AgentSessionState, ContinueAgentTurnRequest, CreateAgentSessionRequest, DeviceId,
        FetchTimelineRequest, GetMessageSubmissionRequest, MessageSubmissionId,
        MessageSubmissionState, MessageSubmissionStatus, OpenWorkspaceRequest, ProjectId,
        ProjectRecord, RemoteAuthProof, RemoteClientType, RemoteQueuedSend,
        RemoteSidebarOrganizationMutation, RemoteSidebarOrganizationSnapshot,
        RenameAgentSessionRequest, ResolveElicitationRequest, ResolvePermissionRequest,
        SendAgentMessageRequest, SessionRuntimeOptionCatalog, SessionRuntimeSelection,
        SetDesiredAgentSessionRuntimeRequest, TimelineItem, TimelineItemId, TimelinePage,
        TimelinePayload, TimelineSource, UserMessagePayload, VibexSessionId, WorkspaceId,
        WorkspaceMode, WorkspaceRecord,
    };
    use vibex_mobile_pairing::{
        MOBILE_CREDENTIAL_SCHEMA_VERSION, MobileCredentialBundle, MobileRemoteRouteBundle,
    };
    use vibex_remote_client::{ClientDeviceIdentity, RemoteCredentialRecord};

    use super::{
        ConnectionState, PendingSidebarSendKind, PendingUnknownSend, PendingUnknownSidebarSend,
        SessionService, SessionState, SessionSummary, SubmissionReconcileDecision,
        UnknownSendReconcileMode, WorkspaceReloadPolicy, classify_submission_reconcile,
        is_retryable_reconcile_error, is_unknown_mutation_error, sidebar_snapshot_confirms_send,
    };

    struct PendingEventsSubscription;

    impl vibex_backend::BackendEventSubscription for PendingEventsSubscription {
        fn next(&mut self) -> BackendFuture<'_, Option<BackendEvent>> {
            Box::pin(std::future::pending())
        }
    }

    fn test_bundle() -> MobileCredentialBundle {
        let device_id = DeviceId::new();
        let identity = ClientDeviceIdentity::generate(device_id.clone()).unwrap();
        let server = ClientDeviceIdentity::generate(DeviceId::new()).unwrap();
        MobileCredentialBundle {
            schema_version: MOBILE_CREDENTIAL_SCHEMA_VERSION.to_owned(),
            record: RemoteCredentialRecord {
                server_url: "https://desktop.example".to_owned(),
                auth: RemoteAuthProof {
                    device_id,
                    auth_token: "grant".to_owned(),
                },
                device_identity_public_key: identity.public_key_base64(),
                server_identity_public_key: Some(server.public_key_base64()),
            },
            identity_private_key: identity.private_key_base64(),
            expected_server_id: "server-test".to_owned(),
            client_type: RemoteClientType::Mobile,
            allow_insecure_local_dev: false,
            display_name: Some("Test Studio".to_owned()),
            route: Some(MobileRemoteRouteBundle {
                local_network: None,
                direct_candidates: vec!["https://desktop.example".to_owned()],
                relay: None,
            }),
        }
    }

    fn test_selection() -> SessionRuntimeSelection {
        SessionRuntimeSelection {
            agent_id: AgentId::parse("codex").unwrap(),
            auth_source: vibex_core::RuntimeAuthSource::ProviderProfile {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
            },
            model: vibex_core::RuntimeModelSelection::Explicit {
                model_id: "gpt-5.4".to_owned(),
            },
            reasoning_effort: None,
            mode_id: None,
            config_values: std::collections::BTreeMap::new(),
        }
    }

    fn empty_timeline_page(session_id: VibexSessionId) -> TimelinePage {
        TimelinePage {
            session_id,
            items: Vec::new(),
            start_sequence: None,
            end_sequence: None,
            has_older: false,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        }
    }

    fn make_user_timeline_item(
        session_id: &VibexSessionId,
        sequence: i64,
        text: &str,
    ) -> TimelineItem {
        let payload = TimelinePayload::UserMessage(UserMessagePayload {
            text: text.to_owned(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            delivery: Default::default(),
            provenance: Default::default(),
        });
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms: 2_000,
            source: TimelineSource::User,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: Default::default(),
            payload,
        }
    }

    fn make_session(
        id: VibexSessionId,
        workspace_id: WorkspaceId,
        project_id: ProjectId,
    ) -> AgentSession {
        AgentSession {
            id,
            project_id,
            workspace_id,
            agent_id: AgentId::parse("codex").unwrap(),
            title: "Test Session".to_owned(),
            state: AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            workspace_root: "/work".to_owned(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
            last_message_at_ms: 2_000,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        }
    }

    fn make_submission(
        session_id: &VibexSessionId,
        status: MessageSubmissionStatus,
        timeline_item_id: Option<TimelineItemId>,
    ) -> MessageSubmissionState {
        MessageSubmissionState {
            submission_id: MessageSubmissionId::new(),
            session_id: session_id.clone(),
            message_idempotency_key: "key-1".to_owned(),
            submission_sequence: 1,
            desired_runtime: test_selection(),
            required_switch_id: None,
            status,
            user_message_timeline_item_id: timeline_item_id,
            error_code: None,
            error_detail_redacted: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            dispatched_at_ms: None,
        }
    }

    #[derive(Default)]
    struct FakeReconcileAgentState {
        list_sessions_results: Vec<BackendResult<Vec<AgentSession>>>,
        send_results: Vec<BackendResult<Vec<TimelineItem>>>,
        execute_command_results: Vec<BackendResult<AgentCommandExecuteResult>>,
        sent_texts: Vec<String>,
        fetch_results: Vec<BackendResult<TimelinePage>>,
        submission_results: Vec<BackendResult<MessageSubmissionState>>,
        submission_gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
        create_results: Vec<BackendResult<AgentSession>>,
        create_keys: Vec<Option<String>>,
        open_results: Vec<BackendResult<AgentSession>>,
    }

    #[derive(Clone)]
    struct FakeReconcileAgentBackend {
        state: Arc<Mutex<FakeReconcileAgentState>>,
    }

    impl FakeReconcileAgentBackend {
        fn new(state: FakeReconcileAgentState) -> Self {
            Self {
                state: Arc::new(Mutex::new(state)),
            }
        }
    }

    impl AgentBackend for FakeReconcileAgentBackend {
        fn subscribe(&self) -> BackendResult<Box<dyn vibex_backend::BackendEventSubscription>> {
            Ok(Box::new(PendingEventsSubscription))
        }

        fn list_sessions(&self, _include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                if !guard.list_sessions_results.is_empty() {
                    guard.list_sessions_results.remove(0)
                } else {
                    Ok(Vec::new())
                }
            })
        }

        fn open_session(&self, session_id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                if !guard.open_results.is_empty() {
                    match guard.open_results.remove(0) {
                        Ok(mut session) => {
                            session.id = session_id;
                            Ok(session)
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Err(BackendError::failed("session_not_found", "not found"))
                }
            })
        }

        fn create_session(
            &self,
            request: MutationRequest<CreateAgentSessionRequest>,
        ) -> BackendFuture<'_, AgentSession> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                guard.create_keys.push(request.idempotency_key.clone());
                if !guard.create_results.is_empty() {
                    let result = guard.create_results.remove(0);
                    match result {
                        Ok(mut session) => {
                            if let Some(id) = request.payload.session_id {
                                session.id = id;
                            }
                            Ok(session)
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Err(BackendError::failed(
                        "unexpected_create",
                        "no scripted create",
                    ))
                }
            })
        }

        fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                if !guard.fetch_results.is_empty() {
                    guard.fetch_results.remove(0)
                } else {
                    Ok(empty_timeline_page(request.session_id))
                }
            })
        }

        fn send_message(
            &self,
            request: MutationRequest<SendAgentMessageRequest>,
        ) -> BackendFuture<'_, Vec<TimelineItem>> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                guard.sent_texts.push(request.payload.text.clone());
                if !guard.send_results.is_empty() {
                    guard.send_results.remove(0)
                } else {
                    Ok(Vec::new())
                }
            })
        }

        fn execute_agent_command(
            &self,
            _request: MutationRequest<AgentCommandExecuteRequest>,
        ) -> BackendFuture<'_, AgentCommandExecuteResult> {
            let state = self.state.clone();
            Box::pin(async move {
                let mut guard = state.lock().unwrap();
                if !guard.execute_command_results.is_empty() {
                    guard.execute_command_results.remove(0)
                } else {
                    Err(BackendError::unsupported("unsupported", "unused"))
                }
            })
        }

        fn agent_message_submission(
            &self,
            _request: GetMessageSubmissionRequest,
        ) -> BackendFuture<'_, MessageSubmissionState> {
            let state = self.state.clone();
            Box::pin(async move {
                let gate = state.lock().unwrap().submission_gate.take();
                if let Some((entered, release)) = gate {
                    entered.notify_one();
                    release.notified().await;
                }
                let mut guard = state.lock().unwrap();
                if !guard.submission_results.is_empty() {
                    guard.submission_results.remove(0)
                } else {
                    Err(BackendError::failed(
                        "message_submission_not_found",
                        "not found",
                    ))
                }
            })
        }

        fn continue_turn(
            &self,
            _request: MutationRequest<ContinueAgentTurnRequest>,
        ) -> BackendFuture<'_, Vec<TimelineItem>> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn interrupt(&self, _request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool> {
            Box::pin(async { Ok(false) })
        }

        fn resolve_permission(
            &self,
            _request: MutationRequest<ResolvePermissionRequest>,
        ) -> BackendFuture<'_, TimelineItem> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn resolve_elicitation(
            &self,
            _request: MutationRequest<ResolveElicitationRequest>,
        ) -> BackendFuture<'_, TimelineItem> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn replace_user_message(
            &self,
            _request: MutationRequest<vibex_core::ReplaceUserMessagePayload>,
        ) -> BackendFuture<'_, Vec<TimelineItem>> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn rename_session(
            &self,
            _request: MutationRequest<RenameAgentSessionRequest>,
        ) -> BackendFuture<'_, AgentSession> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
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
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn delete_session(
            &self,
            _request: MutationRequest<VibexSessionId>,
        ) -> BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn probe_agent_runtime_options(
            &self,
            _request: MutationRequest<vibex_core::AgentRuntimeOptionProbeRequest>,
        ) -> BackendFuture<'_, vibex_core::AgentRuntimeOptionProbeResult> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn runtime_selection(
            &self,
            _session_id: VibexSessionId,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn set_desired_runtime(
            &self,
            _request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn cancel_runtime_switch(
            &self,
            _request: MutationRequest<vibex_core::CancelAgentSessionRuntimeSwitchRequest>,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn ensure_default_agent_auth_context(
            &self,
            _request: MutationRequest<AgentId>,
        ) -> BackendFuture<'_, vibex_core::AgentAuthContext> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn refresh_agent_auth_methods(
            &self,
            _request: MutationRequest<AgentId>,
        ) -> BackendFuture<'_, vibex_core::AgentAuthCatalog> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }
    }

    struct FakeReconcileSidebarBackend {
        snapshot: Arc<Mutex<RemoteSidebarOrganizationSnapshot>>,
        snapshot_error: Option<BackendError>,
        mutate_error: Option<BackendError>,
    }

    impl SidebarBackend for FakeReconcileSidebarBackend {
        fn sidebar_organization(&self) -> BackendFuture<'_, RemoteSidebarOrganizationSnapshot> {
            let err = self.snapshot_error.clone();
            let snapshot = self.snapshot.clone();
            Box::pin(async move {
                if let Some(error) = err {
                    Err(error)
                } else {
                    Ok(snapshot.lock().unwrap().clone())
                }
            })
        }

        fn mutate_sidebar_organization(
            &self,
            _mutation: RemoteSidebarOrganizationMutation,
            _expected_revision: Option<u64>,
        ) -> BackendFuture<'_, RemoteSidebarOrganizationSnapshot> {
            let err = self.mutate_error.clone();
            let snapshot = self.snapshot.clone();
            Box::pin(async move {
                if let Some(error) = err {
                    Err(error)
                } else {
                    Ok(snapshot.lock().unwrap().clone())
                }
            })
        }
    }

    struct FakeReconcileWorkspaceBackend {
        workspaces: Arc<Mutex<Vec<WorkspaceSummary>>>,
        list_calls: Arc<AtomicUsize>,
        temp_root: String,
    }

    impl WorkspaceBackend for FakeReconcileWorkspaceBackend {
        fn list_workspaces(&self) -> BackendFuture<'_, Vec<WorkspaceSummary>> {
            let workspaces = self.workspaces.clone();
            let list_calls = self.list_calls.clone();
            Box::pin(async move {
                list_calls.fetch_add(1, Ordering::SeqCst);
                Ok(workspaces.lock().unwrap().clone())
            })
        }

        fn open_workspace(
            &self,
            _request: MutationRequest<OpenWorkspaceRequest>,
        ) -> BackendFuture<'_, WorkspaceSummary> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn get_workspace(&self, _workspace_id: WorkspaceId) -> BackendFuture<'_, WorkspaceSummary> {
            Box::pin(async { Err(BackendError::unsupported("unsupported", "unused")) })
        }

        fn delete_workspace(
            &self,
            _request: MutationRequest<WorkspaceId>,
        ) -> BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn delete_project(&self, _request: MutationRequest<ProjectId>) -> BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn ensure_temporary_session_root(&self) -> BackendFuture<'_, String> {
            let root = self.temp_root.clone();
            Box::pin(async move { Ok(root) })
        }
    }

    fn build_service_with_session(
        backend: Arc<dyn AgentBackend>,
    ) -> (SessionService, VibexSessionId, WorkspaceSummary) {
        let mut service = SessionService::build_unstarted(
            &test_bundle(),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        )
        .unwrap();
        service.backend = backend;
        let project_id = ProjectId::new();
        let workspace_id = WorkspaceId::new();
        let session_id = VibexSessionId::new();
        let session = make_session(session_id.clone(), workspace_id.clone(), project_id.clone());
        let workspace = WorkspaceSummary {
            project: ProjectRecord {
                id: project_id.clone(),
                name: "Vibex".to_owned(),
                root_path: "/work".to_owned(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            workspace: WorkspaceRecord {
                id: workspace_id.clone(),
                project_id: project_id.clone(),
                root_path: "/work".to_owned(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            git_branch: Some("main".to_owned()),
        };
        service.workspace_records.set(vec![workspace.clone()]);
        service.active.set(Some(session_id.as_str().to_owned()));
        service.session_records.set(vec![session.clone()]);
        service
            .session_states
            .borrow_mut()
            .insert(session_id.as_str().to_owned(), AgentSessionState::Idle);
        service.sessions.set(vec![SessionSummary {
            id: session_id.as_str().to_owned(),
            title: session.title.clone(),
            agent: "codex".to_owned(),
            meta: String::new(),
            state: SessionState::Idle,
            terminal: false,
            project_id: project_id.as_str().to_owned(),
            project_name: "Vibex".to_owned(),
            workspace_id: workspace_id.as_str().to_owned(),
            workspace_label: "main".to_owned(),
        }]);
        (service, session_id, workspace)
    }

    #[test]
    fn classify_submission_reconcile_covers_accepted_absent_and_retry_cases() {
        let session_id = VibexSessionId::new();
        for accepted_status in [
            MessageSubmissionStatus::AwaitingRuntime,
            MessageSubmissionStatus::ReadyToDispatch,
            MessageSubmissionStatus::AboutToPrompt,
            MessageSubmissionStatus::Dispatched,
            MessageSubmissionStatus::Completed,
            MessageSubmissionStatus::AmbiguousPromptDispatch,
        ] {
            let state = make_submission(&session_id, accepted_status, None);
            assert_eq!(
                classify_submission_reconcile(&Ok(state)),
                SubmissionReconcileDecision::ConfirmedAccepted
            );
        }
        // Failed with an already-materialized timeline item must NOT restore composer.
        let failed_with_item = make_submission(
            &session_id,
            MessageSubmissionStatus::Failed,
            Some(TimelineItemId::new()),
        );
        assert_eq!(
            classify_submission_reconcile(&Ok(failed_with_item)),
            SubmissionReconcileDecision::ConfirmedAccepted
        );
        // Failed/Cancelled without a timeline item confirms absence.
        for absent_status in [
            MessageSubmissionStatus::Failed,
            MessageSubmissionStatus::Cancelled,
        ] {
            let state = make_submission(&session_id, absent_status, None);
            assert_eq!(
                classify_submission_reconcile(&Ok(state)),
                SubmissionReconcileDecision::ConfirmedAbsent
            );
        }
        assert_eq!(
            classify_submission_reconcile(&Err(BackendError::failed(
                "message_submission_not_found",
                "missing",
            ))),
            SubmissionReconcileDecision::ConfirmedAbsent
        );
        assert_eq!(
            classify_submission_reconcile(&Err(BackendError::offline(
                "remote_rpc_result_unknown",
                "disconnected",
            ))),
            SubmissionReconcileDecision::RetryLater
        );
        assert_eq!(
            classify_submission_reconcile(&Err(BackendError::unsupported(
                "agent_message_submission_unavailable",
                "unsupported",
            ))),
            SubmissionReconcileDecision::FallbackTimelineCheck
        );
    }

    #[test]
    fn sidebar_snapshot_confirms_send_matches_queued_and_scheduled_entries() {
        let mut snapshot = RemoteSidebarOrganizationSnapshot::default();
        snapshot.queued_sends.push(RemoteQueuedSend {
            message_id: 1,
            session_id: "sess_1".to_owned(),
            text: "queued follow-up".to_owned(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            scheduled_at_ms: None,
            desired_runtime: None,
        });
        snapshot.queued_sends.push(RemoteQueuedSend {
            message_id: 2,
            session_id: "sess_1".to_owned(),
            text: "scheduled follow-up".to_owned(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            scheduled_at_ms: Some(9_999),
            desired_runtime: None,
        });
        let queued_entry = PendingUnknownSidebarSend {
            session_id: "sess_1".to_owned(),
            text: "queued follow-up".to_owned(),
            raw_draft: "queued follow-up".to_owned(),
            raw_attachments: Vec::new(),
            baseline_sequence: None,
            kind: PendingSidebarSendKind::Queued,
        };
        let scheduled_entry = PendingUnknownSidebarSend {
            session_id: "sess_1".to_owned(),
            text: "scheduled follow-up".to_owned(),
            raw_draft: "scheduled follow-up".to_owned(),
            raw_attachments: Vec::new(),
            baseline_sequence: None,
            kind: PendingSidebarSendKind::Scheduled,
        };
        let mismatched_scheduled = PendingUnknownSidebarSend {
            kind: PendingSidebarSendKind::Scheduled,
            ..queued_entry.clone()
        };
        assert!(sidebar_snapshot_confirms_send(&snapshot, &queued_entry));
        assert!(sidebar_snapshot_confirms_send(&snapshot, &scheduled_entry));
        assert!(!sidebar_snapshot_confirms_send(
            &snapshot,
            &mismatched_scheduled
        ));
    }

    #[component]
    fn ConfirmedSendRefetchFailureView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            send_results: vec![Ok(Vec::new())],
            fetch_results: vec![Err(BackendError::offline(
                "remote_rpc_timeout",
                "socket suspended during post-send refetch",
            ))],
            ..Default::default()
        });
        let (service, _session_id, _) = build_service_with_session(Arc::new(backend));
        service.connection.set(ConnectionState::Online);
        service.draft.set("Already delivered message".to_owned());
        service.deliver_with_selection(
            "Already delivered message".to_owned(),
            Vec::new(),
            Vec::new(),
            true,
            Some(test_selection()),
        );
        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service.sending.get_untracked() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let ok = !check_service.sending.get_untracked()
                && check_service.draft.get_untracked().is_empty()
                && check_service.error.get_untracked().is_none()
                && check_service.pending_unknown_sends.borrow().is_empty();
            check_service.shutdown();
            status.set(if ok {
                "confirmed-send-refetch-ok".to_owned()
            } else {
                "confirmed-send-refetch-failed".to_owned()
            });
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn confirmed_send_with_refetch_failure_keeps_composer_empty() {
        let mut app = Headless::start(EngineConfig::new(
            Root::of::<ConfirmedSendRefetchFailureView>(),
        ))
        .unwrap();
        app.wait_for("confirmed-send-refetch-ok").unwrap();
    }

    #[component]
    fn UnknownSendReconcileView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            send_results: vec![
                Err(BackendError::offline(
                    "remote_rpc_result_unknown",
                    "app suspended mid-flight",
                )),
                Err(BackendError::offline(
                    "remote_rpc_result_unknown",
                    "app suspended mid-flight",
                )),
            ],
            ..Default::default()
        });
        let backend_state = backend.state.clone();
        let (service, session_id, _) = build_service_with_session(Arc::new(backend));
        {
            let mut guard = backend_state.lock().unwrap();
            guard.submission_results.push(Ok(make_submission(
                &session_id,
                MessageSubmissionStatus::Dispatched,
                None,
            )));
            guard.submission_results.push(Err(BackendError::failed(
                "message_submission_not_found",
                "not found",
            )));
        }
        // Keep connection Offline during the send so unknown reconciliation waits
        // for the simulated reconnect pass.
        service.connection.set(ConnectionState::Offline);
        service.draft.set("Delivered before suspend".to_owned());
        service.deliver_with_selection(
            "Delivered before suspend".to_owned(),
            Vec::new(),
            Vec::new(),
            true,
            Some(test_selection()),
        );
        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service.pending_unknown_sends.borrow().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let queued_while_offline = check_service.draft.get_untracked().is_empty()
                && check_service.pending_unknown_sends.borrow().len() == 1;

            // Simulate reconnect: authority confirms Dispatched -> draft MUST stay empty.
            check_service.connection.set(ConnectionState::Online);
            let hit_offline = check_service.run_unknown_mutation_reconciliation().await;
            let accepted_stays_empty = !hit_offline
                && check_service.draft.get_untracked().is_empty()
                && check_service.pending_unknown_sends.borrow().is_empty();

            // Second send: authority confirms message_submission_not_found -> draft MUST restore.
            check_service.connection.set(ConnectionState::Offline);
            check_service.draft.set("Never reached desktop".to_owned());
            check_service.deliver_with_selection(
                "Never reached desktop".to_owned(),
                Vec::new(),
                Vec::new(),
                true,
                Some(test_selection()),
            );
            for _ in 0..50 {
                if !check_service.pending_unknown_sends.borrow().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            check_service.connection.set(ConnectionState::Online);
            let hit_offline_2 = check_service.run_unknown_mutation_reconciliation().await;
            let absent_restores = !hit_offline_2
                && check_service.draft.get_untracked() == "Never reached desktop"
                && check_service.pending_unknown_sends.borrow().is_empty();

            check_service.shutdown();
            status.set(
                if queued_while_offline && accepted_stays_empty && absent_restores {
                    "unknown-send-reconcile-ok".to_owned()
                } else {
                    "unknown-send-reconcile-failed".to_owned()
                },
            );
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn unknown_send_reconciles_submission_state_without_false_restore() {
        let mut app =
            Headless::start(EngineConfig::new(Root::of::<UnknownSendReconcileView>())).unwrap();
        app.wait_for("unknown-send-reconcile-ok").unwrap();
    }

    #[component]
    fn UnknownSidebarEnqueueReconcileView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState::default());
        let (mut service, session_id, _) = build_service_with_session(Arc::new(backend));
        let snapshot = Arc::new(Mutex::new(RemoteSidebarOrganizationSnapshot {
            queued_sends: vec![RemoteQueuedSend {
                message_id: 7,
                session_id: session_id.as_str().to_owned(),
                text: "Queued before background".to_owned(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                scheduled_at_ms: None,
                desired_runtime: None,
            }],
            ..Default::default()
        }));
        service.sidebar_backend = Arc::new(FakeReconcileSidebarBackend {
            snapshot: snapshot.clone(),
            snapshot_error: None,
            mutate_error: Some(BackendError::offline(
                "remote_rpc_result_unknown",
                "socket dropped during enqueue",
            )),
        });
        service.connection.set(ConnectionState::Offline);
        service.draft.set("Queued before background".to_owned());
        service.enqueue(
            session_id.as_str().to_owned(),
            "Queued before background".to_owned(),
            Vec::new(),
            Vec::new(),
        );
        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service
                    .pending_unknown_sidebar_sends
                    .borrow()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            check_service.connection.set(ConnectionState::Online);
            let _ = check_service.run_unknown_mutation_reconciliation().await;
            let confirmed_no_restore = check_service.draft.get_untracked().is_empty()
                && check_service
                    .pending_unknown_sidebar_sends
                    .borrow()
                    .is_empty();

            // Clear server snapshot so a second unknown enqueue is confirmed absent.
            snapshot.lock().unwrap().queued_sends.clear();
            check_service.connection.set(ConnectionState::Offline);
            check_service.draft.set("Dropped enqueue".to_owned());
            check_service.enqueue(
                session_id.as_str().to_owned(),
                "Dropped enqueue".to_owned(),
                Vec::new(),
                Vec::new(),
            );
            for _ in 0..50 {
                if !check_service
                    .pending_unknown_sidebar_sends
                    .borrow()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            check_service.connection.set(ConnectionState::Online);
            let _ = check_service.run_unknown_mutation_reconciliation().await;
            let absent_restored = check_service.draft.get_untracked() == "Dropped enqueue"
                && check_service
                    .pending_unknown_sidebar_sends
                    .borrow()
                    .is_empty();

            check_service.shutdown();
            status.set(if confirmed_no_restore && absent_restored {
                "unknown-sidebar-reconcile-ok".to_owned()
            } else {
                "unknown-sidebar-reconcile-failed".to_owned()
            });
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn unknown_sidebar_enqueue_reconciles_against_refreshed_snapshot() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            UnknownSidebarEnqueueReconcileView,
        >()))
        .unwrap();
        app.wait_for("unknown-sidebar-reconcile-ok").unwrap();
    }

    #[component]
    fn UnknownCreateSessionReconcileView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let project_id = ProjectId::new();
        let workspace_id = WorkspaceId::new();
        let retried_session = make_session(
            VibexSessionId::new(),
            workspace_id.clone(),
            project_id.clone(),
        );
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            create_results: vec![
                Err(BackendError::offline(
                    "remote_rpc_result_unknown",
                    "backgrounded right after create",
                )),
                Ok(retried_session),
            ],
            open_results: vec![Err(BackendError::failed(
                "session_not_found",
                "not created yet",
            ))],
            send_results: vec![Ok(Vec::new())],
            ..Default::default()
        });
        let backend_state = backend.state.clone();
        let (service, _, workspace) = build_service_with_session(Arc::new(backend));
        service.connection.set(ConnectionState::Offline);
        service
            .new_workspace
            .set(Some(workspace.workspace.id.as_str().to_owned()));
        *service.new_runtime_selection.borrow_mut() = Some(test_selection());
        service
            .new_prompt
            .set("Start task and survive background".to_owned());
        service.create_new_session();

        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service
                    .pending_unknown_session_creates
                    .borrow()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let pending_preserved = check_service.pending_turn.get_untracked().is_some()
                && check_service.pending_unknown_session_creates.borrow().len() == 1;

            check_service.connection.set(ConnectionState::Online);
            let hit_offline = check_service.run_unknown_mutation_reconciliation().await;
            for _ in 0..50 {
                if !backend_state.lock().unwrap().sent_texts.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let guard = backend_state.lock().unwrap();
            let same_key_retried = guard.create_keys.len() == 2
                && guard.create_keys[0].is_some()
                && guard.create_keys[0] == guard.create_keys[1];
            let initial_prompt_sent =
                guard.sent_texts == vec!["Start task and survive background".to_owned()];
            drop(guard);

            check_service.shutdown();
            status.set(
                if !hit_offline && pending_preserved && same_key_retried && initial_prompt_sent {
                    "unknown-create-reconcile-ok".to_owned()
                } else {
                    "unknown-create-reconcile-failed".to_owned()
                },
            );
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn unknown_create_session_reconciles_and_sends_initial_prompt() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            UnknownCreateSessionReconcileView,
        >()))
        .unwrap();
        app.wait_for("unknown-create-reconcile-ok").unwrap();
    }

    #[component]
    fn UnknownCreateSessionExistingDesktopView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let project_id = ProjectId::new();
        let workspace_id = WorkspaceId::new();
        let existing_desktop_session = make_session(
            VibexSessionId::new(),
            workspace_id.clone(),
            project_id.clone(),
        );
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            create_results: vec![Err(BackendError::offline(
                "remote_rpc_result_unknown",
                "backgrounded right after create reached desktop",
            ))],
            open_results: vec![Ok(existing_desktop_session)],
            send_results: vec![Ok(Vec::new())],
            ..Default::default()
        });
        let backend_state = backend.state.clone();
        let (service, _, workspace) = build_service_with_session(Arc::new(backend));
        service.connection.set(ConnectionState::Offline);
        service
            .new_workspace
            .set(Some(workspace.workspace.id.as_str().to_owned()));
        *service.new_runtime_selection.borrow_mut() = Some(test_selection());
        service
            .new_prompt
            .set("Deliver first prompt to existing session".to_owned());
        service.create_new_session();

        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service
                    .pending_unknown_session_creates
                    .borrow()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            check_service.connection.set(ConnectionState::Online);
            let hit_offline = check_service.run_unknown_mutation_reconciliation().await;
            for _ in 0..50 {
                if !backend_state.lock().unwrap().sent_texts.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let guard = backend_state.lock().unwrap();
            let no_duplicate_create = guard.create_keys.len() == 1;
            let initial_prompt_sent =
                guard.sent_texts == vec!["Deliver first prompt to existing session".to_owned()];
            drop(guard);

            check_service.shutdown();
            status.set(
                if !hit_offline && no_duplicate_create && initial_prompt_sent {
                    "unknown-create-existing-ok".to_owned()
                } else {
                    "unknown-create-existing-failed".to_owned()
                },
            );
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn unknown_create_session_reuses_existing_desktop_session_without_duplicate_create() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            UnknownCreateSessionExistingDesktopView,
        >()))
        .unwrap();
        app.wait_for("unknown-create-existing-ok").unwrap();
    }

    #[test]
    fn unknown_mutation_and_retryable_classification_covers_write_timeout_and_transient() {
        for code in [
            "remote_rpc_timeout",
            "remote_rpc_result_unknown",
            "remote_socket_write_failed",
            "remote_socket_write_timeout",
        ] {
            let err = BackendError::offline(code, "uncertain");
            assert!(
                is_unknown_mutation_error(&err),
                "{code} must be classified as an unknown mutation error"
            );
            assert!(
                is_retryable_reconcile_error(&err),
                "{code} must be retryable during reconciliation"
            );
            assert_eq!(
                classify_submission_reconcile(&Err(err)),
                SubmissionReconcileDecision::RetryLater
            );
        }
        let concurrency_err = BackendError::failed("remote_rpc_concurrency_limit", "busy");
        assert!(!is_unknown_mutation_error(&concurrency_err));
        assert!(is_retryable_reconcile_error(&concurrency_err));
        assert_eq!(
            classify_submission_reconcile(&Err(concurrency_err)),
            SubmissionReconcileDecision::RetryLater
        );
        let permanent_err = BackendError::failed("session_not_found", "deleted");
        assert!(!is_unknown_mutation_error(&permanent_err));
        assert!(!is_retryable_reconcile_error(&permanent_err));
    }

    #[component]
    fn ReconcileDirtyFlagRaceView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            submission_gate: Some((entered.clone(), release.clone())),
            ..Default::default()
        });
        let backend_state = backend.state.clone();
        let (service, session_id, _) = build_service_with_session(Arc::new(backend));
        {
            let mut guard = backend_state.lock().unwrap();
            // Pass 1 hits a stale-socket unknown error; Pass 2 (triggered by a
            // reconnect arriving while Pass 1 was awaiting) confirms Dispatched.
            guard.submission_results.push(Err(BackendError::offline(
                "remote_rpc_result_unknown",
                "stale socket",
            )));
            guard.submission_results.push(Ok(make_submission(
                &session_id,
                MessageSubmissionStatus::Dispatched,
                None,
            )));
        }
        service.connection.set(ConnectionState::Online);
        service
            .pending_unknown_sends
            .borrow_mut()
            .push(PendingUnknownSend {
                reconcile_mode: UnknownSendReconcileMode::Submission {
                    request_id: vibex_core::RequestId::new(),
                    message_idempotency_key: "msg-race-1".to_owned(),
                },
                session_id: session_id.as_str().to_owned(),
                composer_snapshot: Some(("Race message".to_owned(), Vec::new())),
                baseline_sequence: None,
                pending_token: 1,
            });
        // Start Pass 1.
        service.reconcile_unknown_mutations();

        let check_service = service.clone();
        spawn(async move {
            entered.notified().await;
            // At this point Pass 1 has `take`n the queue and is in flight.
            let mid_flight_empty = check_service.reconciling_unknown.get()
                && check_service.pending_unknown_sends.borrow().is_empty();
            // Simulate a fresh reconnect arriving while Pass 1 is still awaiting.
            check_service.reconcile_unknown_mutations();
            let dirty_set = check_service.reconcile_unknown_dirty.get();
            release.notify_one();

            for _ in 0..80 {
                if !check_service.reconciling_unknown.get()
                    && check_service.pending_unknown_sends.borrow().is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let both_passes_ran = backend_state.lock().unwrap().submission_results.is_empty();
            let settled = !check_service.reconciling_unknown.get()
                && check_service.pending_unknown_sends.borrow().is_empty()
                && check_service.draft.get_untracked().is_empty();
            check_service.shutdown();
            status.set(
                if mid_flight_empty && dirty_set && both_passes_ran && settled {
                    "reconcile-dirty-race-ok".to_owned()
                } else {
                    "reconcile-dirty-race-failed".to_owned()
                },
            );
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn reconcile_unknown_mutations_reruns_when_triggered_while_in_flight() {
        let mut app =
            Headless::start(EngineConfig::new(Root::of::<ReconcileDirtyFlagRaceView>())).unwrap();
        app.wait_for("reconcile-dirty-race-ok").unwrap();
    }

    #[component]
    fn PermanentReconcileErrorsNonBlockingView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let deleted_session_id = VibexSessionId::new();
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState::default());
        let backend_state = backend.state.clone();
        let (mut service, active_session_id, _) = build_service_with_session(Arc::new(backend));
        {
            let mut guard = backend_state.lock().unwrap();
            // Entry 1 (deleted session) returns a permanent error on timeline check.
            guard.fetch_results.push(Err(BackendError::failed(
                "session_not_found",
                "session deleted",
            )));
            // Entry 2 (active session) returns an empty timeline -> should restore draft.
            guard
                .fetch_results
                .push(Ok(empty_timeline_page(active_session_id.clone())));
        }
        service.sidebar_backend = Arc::new(FakeReconcileSidebarBackend {
            snapshot: Arc::new(Mutex::new(RemoteSidebarOrganizationSnapshot::default())),
            snapshot_error: Some(BackendError::failed("permission_denied", "forbidden")),
            mutate_error: None,
        });
        service.connection.set(ConnectionState::Online);
        service
            .pending_unknown_sends
            .borrow_mut()
            .push(PendingUnknownSend {
                reconcile_mode: UnknownSendReconcileMode::TimelineOnly,
                session_id: deleted_session_id.as_str().to_owned(),
                composer_snapshot: Some(("Deleted draft".to_owned(), Vec::new())),
                baseline_sequence: None,
                pending_token: 1,
            });
        service
            .pending_unknown_sends
            .borrow_mut()
            .push(PendingUnknownSend {
                reconcile_mode: UnknownSendReconcileMode::TimelineOnly,
                session_id: active_session_id.as_str().to_owned(),
                composer_snapshot: Some(("Restore active draft".to_owned(), Vec::new())),
                baseline_sequence: None,
                pending_token: 2,
            });
        service
            .pending_unknown_sidebar_sends
            .borrow_mut()
            .push(PendingUnknownSidebarSend {
                session_id: active_session_id.as_str().to_owned(),
                text: "Queued draft".to_owned(),
                raw_draft: "Queued draft".to_owned(),
                raw_attachments: Vec::new(),
                baseline_sequence: None,
                kind: PendingSidebarSendKind::Queued,
            });

        let check_service = service.clone();
        spawn(async move {
            let hit_offline = check_service.run_unknown_mutation_reconciliation().await;
            let ok = !hit_offline
                && check_service.pending_unknown_sends.borrow().is_empty()
                && check_service
                    .pending_unknown_sidebar_sends
                    .borrow()
                    .is_empty()
                && check_service.draft.get_untracked() == "Restore active draft";
            check_service.shutdown();
            status.set(if ok {
                "permanent-errors-non-blocking-ok".to_owned()
            } else {
                "permanent-errors-non-blocking-failed".to_owned()
            });
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn permanent_reconcile_errors_do_not_block_subsequent_entries() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            PermanentReconcileErrorsNonBlockingView,
        >()))
        .unwrap();
        app.wait_for("permanent-errors-non-blocking-ok").unwrap();
    }

    #[component]
    fn WorkspaceReloadPolicyOnUnknownOnlyView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState::default());
        let backend_state = backend.state.clone();
        let (mut service, session_id, workspace) = build_service_with_session(Arc::new(backend));
        let unknown_workspace_id = WorkspaceId::new();
        let unknown_workspace = WorkspaceSummary {
            project: workspace.project.clone(),
            workspace: WorkspaceRecord {
                id: unknown_workspace_id.clone(),
                project_id: workspace.project.id.clone(),
                root_path: "/work-2".to_owned(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            },
            git_branch: Some("feat".to_owned()),
        };
        let list_calls = Arc::new(AtomicUsize::new(0));
        service.workspace_backend = Arc::new(FakeReconcileWorkspaceBackend {
            workspaces: Arc::new(Mutex::new(vec![
                workspace.clone(),
                unknown_workspace.clone(),
            ])),
            list_calls: list_calls.clone(),
            temp_root: "/tmp/vibex-temp".to_owned(),
        });
        service.sidebar_backend = Arc::new(FakeReconcileSidebarBackend {
            snapshot: Arc::new(Mutex::new(RemoteSidebarOrganizationSnapshot::default())),
            snapshot_error: None,
            mutate_error: None,
        });
        let known_session = make_session(
            session_id,
            workspace.workspace.id.clone(),
            workspace.project.id.clone(),
        );
        let unknown_ws_session = make_session(
            VibexSessionId::new(),
            unknown_workspace_id,
            workspace.project.id.clone(),
        );
        {
            let mut guard = backend_state.lock().unwrap();
            guard.list_sessions_results.push(Ok(vec![known_session]));
            guard
                .list_sessions_results
                .push(Ok(vec![unknown_ws_session]));
        }
        // Mark caches stale exactly as reconnect does.
        service.mark_caches_stale_after_reconnect();

        let check_service = service.clone();
        spawn(async move {
            // 1. All returned sessions use known workspaces -> skip `list_workspaces`
            //    even though `workspaces_stale` is true.
            let listed_known = check_service
                .reload_sessions_with_policy(WorkspaceReloadPolicy::OnUnknownOnly)
                .await;
            let skipped_when_known = listed_known
                && list_calls.load(Ordering::SeqCst) == 0
                && check_service.workspaces_stale.get();

            // 2. A session references an unknown workspace -> fallback fetches workspaces.
            let listed_unknown = check_service
                .reload_sessions_with_policy(WorkspaceReloadPolicy::OnUnknownOnly)
                .await;
            let fetched_when_unknown = listed_unknown
                && list_calls.load(Ordering::SeqCst) == 1
                && !check_service.workspaces_stale.get()
                && check_service.workspace_records.get_untracked().len() == 2;

            check_service.shutdown();
            status.set(if skipped_when_known && fetched_when_unknown {
                "workspace-policy-ok".to_owned()
            } else {
                "workspace-policy-failed".to_owned()
            });
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn reload_sessions_on_unknown_only_skips_stale_workspaces_until_unknown_session() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            WorkspaceReloadPolicyOnUnknownOnlyView,
        >()))
        .unwrap();
        app.wait_for("workspace-policy-ok").unwrap();
    }

    #[component]
    fn UnknownSlashCommandReconcileView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            execute_command_results: vec![
                Err(BackendError::offline(
                    "remote_socket_write_timeout",
                    "socket stalled during slash command",
                )),
                Err(BackendError::offline(
                    "remote_socket_write_timeout",
                    "socket stalled during second slash command",
                )),
            ],
            ..Default::default()
        });
        let backend_state = backend.state.clone();
        let (service, session_id, _) = build_service_with_session(Arc::new(backend));
        let mut accepted_page = empty_timeline_page(session_id.clone());
        accepted_page
            .items
            .push(make_user_timeline_item(&session_id, 1, "/review"));
        accepted_page.start_sequence = Some(1);
        accepted_page.end_sequence = Some(1);
        {
            let mut guard = backend_state.lock().unwrap();
            guard.fetch_results.push(Ok(accepted_page));
            guard
                .fetch_results
                .push(Ok(empty_timeline_page(session_id.clone())));
        }
        let command = AgentCommandEntry {
            id: "cmd-review".to_owned(),
            trigger: AgentCommandTrigger::Slash,
            source_kind: AgentCommandSourceKind::Provider,
            label: "/review".to_owned(),
            description: None,
            insertion_text: "/review".to_owned(),
            command_name: Some("review".to_owned()),
            provider_kind: None,
            prompt_id: None,
            skill_id: None,
            reference_path: None,
            selection_behavior: AgentCommandSelectionBehavior::ExecuteImmediately,
            execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
            destructive: false,
            metadata: Vec::new(),
        };
        service.connection.set(ConnectionState::Offline);
        service.draft.set("/review".to_owned());
        service.execute_command(command.clone(), "/review".to_owned(), Vec::new(), true);

        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service.pending_unknown_sends.borrow().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let queued_not_restored = check_service.draft.get_untracked().is_empty()
                && check_service.pending_unknown_sends.borrow().len() == 1;

            // 1. Reconcile finds the turn on the timeline -> draft stays empty.
            check_service.connection.set(ConnectionState::Online);
            let hit_offline_1 = check_service.run_unknown_mutation_reconciliation().await;
            let accepted_stays_empty = !hit_offline_1
                && check_service.draft.get_untracked().is_empty()
                && check_service.pending_unknown_sends.borrow().is_empty();

            // 2. Second slash command: timeline has no new turn after seq 1 -> draft restores.
            check_service.connection.set(ConnectionState::Offline);
            check_service.draft.set("/review second".to_owned());
            check_service.execute_command(command, "/review second".to_owned(), Vec::new(), true);
            for _ in 0..50 {
                if !check_service.pending_unknown_sends.borrow().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            check_service.connection.set(ConnectionState::Online);
            let hit_offline_2 = check_service.run_unknown_mutation_reconciliation().await;
            let absent_restores = !hit_offline_2
                && check_service.draft.get_untracked() == "/review second"
                && check_service.pending_unknown_sends.borrow().is_empty();

            check_service.shutdown();
            status.set(
                if queued_not_restored && accepted_stays_empty && absent_restores {
                    "unknown-slash-command-ok".to_owned()
                } else {
                    "unknown-slash-command-failed".to_owned()
                },
            );
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn unknown_slash_command_reconciles_against_timeline() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            UnknownSlashCommandReconcileView,
        >()))
        .unwrap();
        app.wait_for("unknown-slash-command-ok").unwrap();
    }

    #[component]
    fn UnknownTemporarySessionCreateReconcileView() -> impl IntoElement {
        let status = signal("running".to_owned());
        let project_id = ProjectId::new();
        let workspace_id = WorkspaceId::new();
        let retried_session = make_session(
            VibexSessionId::new(),
            workspace_id.clone(),
            project_id.clone(),
        );
        let backend = FakeReconcileAgentBackend::new(FakeReconcileAgentState {
            create_results: vec![
                Err(BackendError::offline(
                    "remote_socket_write_timeout",
                    "backgrounded during temporary session create",
                )),
                Ok(retried_session),
            ],
            open_results: vec![Err(BackendError::failed(
                "session_not_found",
                "not created yet",
            ))],
            send_results: vec![Ok(Vec::new())],
            ..Default::default()
        });
        let backend_state = backend.state.clone();
        let (mut service, _, workspace) = build_service_with_session(Arc::new(backend));
        service.workspace_backend = Arc::new(FakeReconcileWorkspaceBackend {
            workspaces: Arc::new(Mutex::new(vec![workspace])),
            list_calls: Arc::new(AtomicUsize::new(0)),
            temp_root: "/tmp/vibex-temp".to_owned(),
        });
        service.connection.set(ConnectionState::Offline);
        *service.new_runtime_selection.borrow_mut() = Some(test_selection());
        service
            .new_prompt
            .set("Temp session prompt survives background".to_owned());
        service.create_temporary_session();

        let check_service = service.clone();
        spawn(async move {
            for _ in 0..50 {
                if !check_service
                    .pending_unknown_session_creates
                    .borrow()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let queued = check_service.pending_unknown_session_creates.borrow().len() == 1;

            check_service.connection.set(ConnectionState::Online);
            let hit_offline = check_service.run_unknown_mutation_reconciliation().await;
            for _ in 0..50 {
                if !backend_state.lock().unwrap().sent_texts.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let guard = backend_state.lock().unwrap();
            let same_key_retried = guard.create_keys.len() == 2
                && guard.create_keys[0].is_some()
                && guard.create_keys[0] == guard.create_keys[1];
            let initial_prompt_sent =
                guard.sent_texts == vec!["Temp session prompt survives background".to_owned()];
            drop(guard);

            check_service.shutdown();
            status.set(
                if !hit_offline && queued && same_key_retried && initial_prompt_sent {
                    "unknown-temp-create-ok".to_owned()
                } else {
                    "unknown-temp-create-failed".to_owned()
                },
            );
        });
        view()
            .size_full()
            .child(dynamic(move || text(status.get())))
    }

    #[test]
    fn unknown_temporary_session_create_reconciles_with_same_idempotency_key() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<
            UnknownTemporarySessionCreateReconcileView,
        >()))
        .unwrap();
        app.wait_for("unknown-temp-create-ok").unwrap();
    }

    #[test]
    fn filing_choices_from_organization_preserves_tree_order_and_depths() {
        use crate::session::{
            NewSessionFilingChoice, NewSessionFilingTarget, filing_choices_from_organization,
        };

        let mut org = vibex_desktop_model::SidebarOrganizationState::default();
        // Root-level folder (no project) must be excluded.
        assert!(org.create_folder("root-only", "RootOnly", None, None));
        assert!(org.create_folder("f-parent", "Parent", Some("p1".to_owned()), None));
        assert!(org.create_folder(
            "f-child",
            "Child",
            Some("p1".to_owned()),
            Some("f-parent".to_owned()),
        ));
        assert!(org.create_folder_with_workspace(
            "f-ws",
            "WorktreeFolder",
            Some("p1".to_owned()),
            Some("w1".to_owned()),
            None,
        ));
        org.groups.insert(
            "g-root".to_owned(),
            vibex_desktop_model::SessionGroupUiState::new(
                "TopGroup",
                "p1",
                "w1",
                vec!["s1".to_owned()],
            ),
        );
        org.groups.insert(
            "g-nested".to_owned(),
            vibex_desktop_model::SessionGroupUiState::new(
                "NestedGroup",
                "p1",
                "w1",
                vec!["s2".to_owned()],
            ),
        );
        org.placements
            .push(vibex_desktop_model::SidebarOrganizationPlacement {
                item: vibex_desktop_model::SidebarOrganizationItem::Group("g-root".to_owned()),
                parent_folder_id: None,
            });
        org.placements
            .push(vibex_desktop_model::SidebarOrganizationPlacement {
                item: vibex_desktop_model::SidebarOrganizationItem::Group("g-nested".to_owned()),
                parent_folder_id: Some("f-parent".to_owned()),
            });

        let choices = filing_choices_from_organization(&org);
        assert_eq!(
            choices,
            vec![
                NewSessionFilingChoice {
                    target: NewSessionFilingTarget::Folder("f-ws".to_owned()),
                    label: "WorktreeFolder".to_owned(),
                    depth: 0,
                    project_id: "p1".to_owned(),
                    workspace_id: Some("w1".to_owned()),
                },
                NewSessionFilingChoice {
                    target: NewSessionFilingTarget::Folder("f-parent".to_owned()),
                    label: "Parent".to_owned(),
                    depth: 0,
                    project_id: "p1".to_owned(),
                    workspace_id: None,
                },
                NewSessionFilingChoice {
                    target: NewSessionFilingTarget::Folder("f-child".to_owned()),
                    label: "Child".to_owned(),
                    depth: 1,
                    project_id: "p1".to_owned(),
                    workspace_id: None,
                },
                NewSessionFilingChoice {
                    target: NewSessionFilingTarget::Group("g-root".to_owned()),
                    label: "TopGroup".to_owned(),
                    depth: 0,
                    project_id: "p1".to_owned(),
                    workspace_id: Some("w1".to_owned()),
                },
                NewSessionFilingChoice {
                    target: NewSessionFilingTarget::Group("g-nested".to_owned()),
                    label: "NestedGroup".to_owned(),
                    depth: 1,
                    project_id: "p1".to_owned(),
                    workspace_id: Some("w1".to_owned()),
                },
            ]
        );
    }
}
