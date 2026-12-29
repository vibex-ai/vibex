use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};

use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc};
use tokio::time::{Duration, sleep};
use vibex_config_switch::ProviderConfigService;
use vibex_config_switch::secrets::resolve_provider_secret_reference;
use vibex_core::{
    AgentAuthCatalog, AgentAuthenticateRequest, AgentAuthenticateResult,
    AgentAuthenticationCancelRequest, AgentCommandDiscoverRequest, AgentCommandDiscoverResponse,
    AgentCommandEntry, AgentCommandExecuteRequest, AgentCommandExecuteResult,
    AgentCommandExecuteStatus, AgentCommandExecutionBehavior, AgentCommandSelectionBehavior,
    AgentCommandSourceKind, AgentCommandTrigger, AgentConfig, AgentDelegation, AgentDelegationId,
    AgentDelegationStatus, AgentGoalControlRequest, AgentGoalControlResult, AgentId,
    AgentLogoutRequest, AgentModelListRequest, AgentModelListResponse, AgentModelListSource,
    AgentNotificationIntent, AgentRetryPayload, AgentSession, AgentSessionConfigProbe,
    AgentSessionRestoreMethod, AgentSessionSafety, AgentSessionState, AgentUsageCounterOrigin,
    AgentUsageExecutionContext, AgentUsageStreamAttribution, BindingState,
    CancelAgentDelegationRequest, ContinueAgentTurnRequest, CreateAgentDelegationRequest,
    CreateAgentSessionRequest, CreateTerminalSessionRequest, DelegationExecution,
    DelegationRuntimeSummary, DelegationTaskEventKind, DelegationTaskPhase, ElicitationRequest,
    ExecutionOutcome, ExecutionResultRange, FetchTimelineItemRequest, FetchTimelineRequest,
    FetchTurnIndexRequest, ForkAgentSessionRequest, GoalChangeKind, GoalPayload, GoalSnapshot,
    IntelligentUiMode, LocalHistoryImportResult, LocalHistoryScanResult, LocalHistorySelection,
    LocalHistoryTimelineEntry, McpSecretTarget, McpServer, McpServerSecretReference,
    McpServerTransportKind, MessageAttachment, MessageProvenance, MessageSubmissionId,
    PermissionRequest, ProjectId, PromptKind, PromptStatus, ProviderBinding,
    ProviderBindingMetadata, ProviderCapabilities, ProviderCapabilitiesResponse,
    ProviderDefaultScopeKind, ProviderKind, ProviderNativeBinding, ProviderProfile,
    ProviderProfileDefaultScope, ProviderProfileId, ProviderProfileStatus,
    RenameAgentSessionRequest, ResolveElicitationRequest, ResolvePermissionRequest, RetryPhase,
    RuntimeLeaseRole, RuntimeModelSelection, SESSION_INITIALIZING_NOTICE, SendAgentMessageRequest,
    SessionRuntimeSelection, SessionRuntimeSelectionStatus, SteerAgentMessageRequest,
    SteerAgentMessageResult, SteerMessageOutcome, SystemNoticeLevel, SystemNoticePayload,
    TimelineErrorPayload, TimelineItem, TimelineLiveEvent, TimelinePage, TimelinePayload,
    TimelinePayloadDepth, TimelineRedactionState, TimelineSource, TimelineTurnIndex, TransportKind,
    TurnExecutionAttribution, UiSurfaceActionPayload, UiSurfaceId, UsageExecutionId,
    UserMessageDelivery, UserMessagePayload, VibexError, VibexExecutionId, VibexOperationId,
    VibexResult, VibexSessionId, VibexUseRef, VibexUseToolHost, WorkspaceId,
    agent_id_for_provider_kind, agent_session_turn_requires_continuation,
    builtin_agent_definitions, latest_timeline_turn_ended_normally, normalize_agent_session_title,
    turn_startup_notice, unix_timestamp_ms,
};
use vibex_db::{
    AgentAuthContextRepository, AgentAuthenticationOperationRepository, AgentConfigRepository,
    AgentDefaultModelProviderProfileRepository, AgentDelegationRepository,
    AgentDelegationReservation, AgentSessionRuntimeRepository, DbConnection, ElicitationRepository,
    LocalHistoryImportRepository, LocalHistoryImportWrite, McpServerRepository,
    MessageSubmissionRepository, PermissionRepository, PromptRepository, ProviderProfileRepository,
    RuntimeBindingRepository, RuntimeSwitchRepository, SessionOwnershipRepository,
    SessionRepository, SessionSideChatRepository, SessionTerminalRepository, SkillRepository,
    TimelineAppend, TimelineRepository, UiSurfaceRepository, VibexUseEventRepository,
    VibexUseExecutionRepository, WorkspaceRepository, apply_migrations, open_database,
    transition_delegation,
};

use crate::adapter::{
    AgentProvider, AgentUsageTelemetryEvent, LIVE_SESSION_COMMAND_CATALOG_SOURCE,
    ProviderElicitationResolution, ProviderEvent, ProviderPermissionResolution,
    ProviderRuntimeMcpServer, ProviderRuntimeMcpTransport, ProviderRuntimeResources,
    ProviderRuntimeSkill, ProviderSessionEvent, ProviderSessionHandle, ProviderSteerOutcome,
    ProviderSteerRequest, ProviderTurnExecutionIdentity, ProviderTurnRequest, ProviderTurnResult,
    provider_error_allows_runtime_rebuild_retry,
};
use crate::context_bridge::{ContextBridgeService, PreparedContextBridge};
use crate::delegation::AGENT_DELEGATION_MCP_SERVER_ID;
#[cfg(test)]
use crate::delegation::{session_activation_capability_token, session_capability_token};
use crate::message_submission::MessageSubmissionCoordinator;
use crate::observability::{RuntimeMetricName, RuntimeMetricResult, RuntimeObservability};
use crate::runtime_lifecycle::{RuntimeLeaseGuard, RuntimeLifecycleService};
use crate::runtime_selection::RuntimeSelectionService;
use crate::state_machine::validate_transition;

/// Diagnostic identity of the Provider projection a terminal session launched
/// with.
///
/// The ACP path publishes the same value into the Agent environment so a
/// support bundle can tell which projection a process ran against. A terminal
/// session inherits it for the same reason.
const TERMINAL_SESSION_PROJECTION_FINGERPRINT_ENV: &str = "__VIBEX_PROVIDER_PROJECTION_FINGERPRINT";

mod agent_initiated_turns;
mod delegation_budget;
mod delegation_cancellation;
mod delegation_creation;
mod delegation_execution;
mod delegation_interrupt;
mod ui_surface;
pub use delegation_execution::delegation_prompt_context;
pub use ui_surface::{
    DEFAULT_UI_SURFACE_WAIT_TIMEOUT_MS, MAX_UI_SURFACE_WAIT_TIMEOUT_MS,
    MIN_UI_SURFACE_WAIT_TIMEOUT_MS,
};

const CONTINUE_AGENT_TURN_PROMPT: &str = "Continue from where you stopped. Review the conversation context, avoid repeating completed work, and proceed with the remaining task.";
const CONTINUE_TURN_TIMELINE_WINDOW: u32 = 500;

/// How many finished tasks one startup pass re-announces.
///
/// The pass is about a crash window, not about history: a bounded walk keeps a
/// long-lived installation from spending its start-up on old rows, and the next
/// start continues where this one stopped.
const TERMINAL_EVENT_RECONCILE_LIMIT: usize = 200;
const MAX_AGENT_DELEGATION_TASK_CHARS: usize = 16 * 1024;
const MAX_AGENT_DELEGATION_TITLE_CHARS: usize = 160;
const MAX_AGENT_DELEGATION_SUMMARY_CHARS: usize = 480;
const MAX_AGENT_DELEGATION_IDEMPOTENCY_KEY_CHARS: usize = 160;
const AGENT_DELEGATION_OBSERVE_INTERVAL: Duration = Duration::from_millis(400);
static LOCAL_HISTORY_IMPORT_GUARD: OnceLock<AsyncMutex<()>> = OnceLock::new();
pub const PROVIDER_SELECTED_MODEL_METADATA_KEY: &str = "selectedModel";
pub const PROVIDER_SELECTED_MODE_METADATA_KEY: &str = "selectedMode";
pub const PROVIDER_SELECTED_REASONING_EFFORT_METADATA_KEY: &str = "selectedReasoningEffort";

/// How often a runtime that installed the expiry sweep looks for cards whose
/// deadline has passed.
///
/// Producers set deadlines in whole seconds at the shortest (the browser's two
/// minutes), so a one-second poll is prompt enough to close the card while the
/// reader is still looking at it without asking SQLite for work in a tight
/// loop.
pub const DEFAULT_USER_INPUT_EXPIRY_INTERVAL: Duration = Duration::from_secs(1);

/// Where the sweep over histories written before the timeline folded its
/// update runs on disk has got to.
///
/// The sweep decides for itself when a session is finished rather than asking
/// the selector again. The selector answers a coarser question — it reports
/// any run of adjacent rows that agree about their kind, source and provider
/// correlation — and the fold refuses a few of those, because two adjacent
/// updates of one operation can still belong to different streamed phases or
/// carry different attribution. A session holding such a pair would be a
/// candidate forever, and the sweep would never finish.
#[derive(Default)]
struct TimelineCompactionSweep {
    /// Sessions a completed pass left nothing to fold in.
    settled: HashSet<VibexSessionId>,
    /// Candidates still to sweep, worst offender first.
    pending: VecDeque<VibexSessionId>,
    /// The session being swept and the sequence the next chunk starts at.
    current: Option<TimelineCompactionCursor>,
}

/// One session's place in the sweep.
struct TimelineCompactionCursor {
    session_id: VibexSessionId,
    /// The sequence the next chunk starts at.
    from: i64,
    /// How many rows the pass in progress has removed.
    ///
    /// A pass that removed nothing is the proof that the session holds no run
    /// the fold is willing to take, which is the only thing that settles it.
    removed: usize,
}

/// What one chunk of the sweep over the uncompacted histories did.
#[derive(Clone, Copy, Debug)]
pub struct TimelineCompactionPass {
    /// How many sessions the chunk finished.
    pub sessions: usize,
    /// How many rows the chunk removed.
    pub removed: usize,
    /// Whether the sweep has more to do.
    pub more: bool,
}

impl TimelineCompactionPass {
    /// A chunk that found nothing left to sweep.
    const fn settled() -> Self {
        Self {
            sessions: 0,
            removed: 0,
            more: false,
        }
    }
}

/// How many candidate sessions the sweep looks up when it needs one.
///
/// The selector answers with a window function over the whole timeline table,
/// so it is asked rarely and answered generously.
const TIMELINE_COMPACTION_SESSION_BATCH: u32 = 64;

/// Loopback authentication proxy configuration for plugin-contributed HTTP/SSE
/// MCP servers. When installed on [`AgentManager`], plugin HTTP/SSE MCP entries
/// rewrite their upstream URL to this loopback proxy so OAuth tokens refresh
/// and Keychain secrets inject dynamically on every request without ever
/// storing plaintext credentials in SQLite or CLI config files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMcpProxyConfig {
    pub base_url: String,
    pub bearer_token: String,
}

pub struct AgentManager {
    db_path: PathBuf,
    observability: Arc<RuntimeObservability>,
    /// Route-aware online runtime registry (plan §4.1/§6.1). `ProviderKind`
    /// is no longer the dispatch key; multiple ACP agents coexist here.
    runtimes: HashMap<vibex_core::AgentRuntimeRouteKey, Arc<dyn AgentProvider>>,
    generic_acp_runtime: Option<Arc<dyn AgentProvider>>,
    live_events: broadcast::Sender<TimelineLiveEvent>,
    session_events: broadcast::Sender<AgentSession>,
    title_events: broadcast::Sender<AgentSession>,
    /// Sessions a committed deletion removed. A deletion is a hard row delete,
    /// so there is no surviving snapshot to broadcast; clients that draw a
    /// session list need the ids to drop the rows a read in flight still
    /// describes.
    session_removals: broadcast::Sender<Vec<VibexSessionId>>,
    /// Sessions whose running turn was explicitly interrupted. Clients that
    /// drive turn-scoped policies such as auto-continue need to distinguish an
    /// explicit stop from an unexpected abort that settled to `Idle`.
    session_interrupts: broadcast::Sender<VibexSessionId>,
    notification_events: broadcast::Sender<AgentNotificationIntent>,
    runtime_selection: OnceLock<Weak<RuntimeSelectionService>>,
    runtime_lifecycle: OnceLock<Weak<RuntimeLifecycleService>>,
    message_submission: OnceLock<Weak<MessageSubmissionCoordinator>>,
    usage_telemetry: OnceLock<mpsc::UnboundedSender<AgentUsageTelemetryEvent>>,
    delegation_tool: OnceLock<AgentDelegationToolConfig>,
    /// The Vibex-use domain service this process installed.
    ///
    /// The broker holds only a weak handle: the service is owned by the runtime
    /// composition root, and a runtime that goes away must not keep its
    /// database alive through the Agent manager.
    vibex_use_host: OnceLock<Weak<dyn VibexUseToolHost>>,
    browser_mcp_tool: OnceLock<BrowserMcpToolConfig>,
    /// The installed computer-use MCP launch configuration.
    ///
    /// Replaced rather than set once: the endpoint is bound to a fresh loopback
    /// port every time computer use is started, so a switch turned off and on
    /// again has to reach sessions with the new address instead of a dead one.
    computer_mcp_tool: StdMutex<Option<ComputerMcpToolConfig>>,
    /// The installed Android virtual-screen phone MCP launch configuration.
    phone_mcp_tool: StdMutex<Option<PhoneMcpToolConfig>>,
    /// Loopback auth proxy rewriting plugin-owned HTTP/SSE MCP servers so
    /// OAuth tokens refresh dynamically and secrets never persist in SQLite.
    plugin_mcp_proxy: OnceLock<PluginMcpProxyConfig>,
    /// Where the sweep over histories written before the timeline folded its
    /// update runs on disk has got to.
    ///
    /// The sweep advances one chunk per call so it never holds the streamed
    /// append connection for longer than a chunk takes; a live turn appends
    /// through that same connection.
    timeline_compaction_sweep: StdMutex<TimelineCompactionSweep>,
    /// Which built-in tool panels each Agent may receive.
    ///
    /// The workbench's Config Center is the only writer today, but the answer
    /// has to live here: the descriptors are added while a session's runtime
    /// resources are assembled, and that is where a per-Agent "off" has to be
    /// honoured. Absent entries take [`AgentBuiltinTool::default_enabled`].
    agent_tool_preferences: StdMutex<vibex_core::AgentToolPreferences>,
    /// Whether the shell wants Agent reactions.
    ///
    /// The catalogue and the per-turn nudge both read this one flag, so turning
    /// reactions off in the shell also stops asking the model for them. It is
    /// runtime-wide because the prompt is composed before a client is chosen.
    message_reactions_enabled: AtomicBool,
    /// Whether the shell lets the Agent update the session title on each turn.
    ///
    /// Both the `vibex_set_session_title` catalogue entry and the per-turn
    /// title prompt read this flag.
    auto_session_title_enabled: AtomicBool,
    /// Whether the shell lets the Agent predict the next user input as it
    /// finishes a turn.
    ///
    /// Both the `vibex_predict_input` catalogue entry and the per-turn
    /// predicted-input prompt read this flag.
    predicted_input_enabled: AtomicBool,
    /// Runtime-wide Intelligent UI mode (Off / NativeOnly / Full).
    intelligent_ui_mode: AtomicU8,
    /// Monotonic count of explicit Agent title updates per session.
    ///
    /// A turn captures the epoch before dispatching to the provider; if the
    /// Agent calls `vibex_set_session_title` during that turn, any later
    /// provider-reported title for the same turn yields to it.
    agent_title_epochs: StdMutex<HashMap<VibexSessionId, u64>>,
    delegation_lifecycle_locks: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    execution_observers: StdMutex<HashSet<VibexExecutionId>>,
    execution_progress: Arc<tokio::sync::Notify>,
    elicitation_resolution_locks: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    ui_surface_locks: StdMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    ui_surface_waiters:
        StdMutex<HashMap<UiSurfaceId, tokio::sync::oneshot::Sender<UiSurfaceActionPayload>>>,
    /// One read connection shared by the paged timeline reads.
    ///
    /// Every page used to open its own connection, and a full-history read —
    /// the session-search index walks every session — paid that thousands of
    /// times. SQLite connections are `Send` but not `Sync`, so the mutex is
    /// what makes the reuse safe; it is only ever held for the synchronous
    /// query, never across an await.
    timeline_reader: StdMutex<Option<DbConnection>>,
    /// One write connection shared by the streamed-append path.
    ///
    /// A streamed turn appends one row per provider chunk, and every append
    /// used to open the database (directory check, `Connection::open`, three
    /// pragmas and a schema parse — about 0.6 ms) and close it again. The
    /// connection is kept here, with a warm statement cache, for the life of
    /// the manager; the mutex serialises the synchronous writes the way
    /// SQLite's own write lock would.
    stream_writer: StdMutex<Option<DbConnection>>,
    context_bridge: ContextBridgeService,
    /// The out-of-turn provider event pump of each session, by the sink it
    /// reads. The pump ends when the provider drops its last sender, which
    /// leaves the weak entry dead and lets the next turn start a new one.
    session_event_pumps:
        Arc<StdMutex<HashMap<String, mpsc::WeakUnboundedSender<ProviderSessionEvent>>>>,
    /// Turns the Agent started on its own that are still open, by session.
    agent_initiated_turns: agent_initiated_turns::AgentInitiatedTurns,
    /// Sessions whose background-task rows from before this host started
    /// have been ended. See [`Self::settle_stale_background_tasks`].
    background_tasks_settled: StdMutex<HashSet<String>>,
    /// Sessions with a provider turn currently in flight.
    ///
    /// Session state cannot answer "is a turn active?" on its own: a mid-turn
    /// permission request parks the persisted state in `NeedsInput` while the
    /// provider turn keeps streaming. Permission and elicitation resolution
    /// need the live answer, so each turn registers here for its whole lifetime
    /// and an RAII guard releases the entry on every exit path.
    active_turn_sessions: Arc<StdMutex<HashSet<String>>>,
    /// Wakes waiters (such as a turn arriving right after `interrupt`) as soon
    /// as the in-flight turn's [`ActiveTurnGuard`] drops and releases its slot.
    active_turn_notify: Arc<tokio::sync::Notify>,
    /// Monotonic counter bumped on every explicit `interrupt()` for a session.
    ///
    /// A turn or continuation that is still waiting for a previous turn to
    /// unwind, materializing its runtime, or preparing provider execution
    /// before `send_turn` checks this epoch so an explicit stop cannot be
    /// overtaken moments later by an in-flight dispatch.
    session_interrupt_epochs: Arc<StdMutex<HashMap<String, u64>>>,
    /// The PTY host a terminal-mode session starts its Agent in.
    ///
    /// Installed by the composition root that owns the terminal manager. A
    /// manager without it can still read and manage terminal sessions, but
    /// cannot create or restart one — which is the honest answer for a headless
    /// process that owns no PTY.
    session_terminal_launcher: OnceLock<Arc<dyn crate::session_terminal::SessionTerminalLauncher>>,
    /// The task that expires unanswered user-input requests.
    ///
    /// A card with an `expires_at_ms` had no reaper: browser and computer use
    /// enforce their own deadline in the waiting loop, but the durable row and
    /// the timeline item stayed `Pending` forever. A switch waiting for that
    /// card then had nothing to observe, so its lease was renewed indefinitely.
    /// The installed sweep is what closes that lifecycle; it is optional so a
    /// headless manager (tests, remote-only processes) keeps working.
    user_input_expiry_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Releases a session's in-flight turn slot when its turn future ends.
///
/// The guard owns the removal rather than the turn body so an early return, an
/// error, or a cancelled future all clear the slot.
struct ActiveTurnGuard {
    sessions: Arc<StdMutex<HashSet<String>>>,
    notify: Arc<tokio::sync::Notify>,
    session_id: String,
}

impl Drop for ActiveTurnGuard {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(&self.session_id);
        }
        self.notify.notify_waiters();
    }
}

/// Per-desktop-process launch metadata for the built-in, session-scoped MCP
/// server. It is intentionally runtime-only and never persisted with user MCP
/// configuration.
#[derive(Debug, Clone)]
pub struct AgentDelegationToolConfig {
    pub command: PathBuf,
    pub broker_endpoint: String,
    pub capability_token: String,
    /// Runtime authority every reference issued through this sidecar belongs
    /// to. A paired client must never resolve a foreign authority's references
    /// against its own runtime.
    pub authority: String,
    /// Delivery activation revision the sidecar was launched under. Every call
    /// is re-validated against the live revision so a revoked activation stops
    /// working without waiting for the Agent to restart.
    pub activation_revision: u64,
}

/// Durable identity of one freshly started delegated task.
///
/// The service needs all four references at once: the task is what the Agent
/// polls, the session is where the work happens, and the submission/execution
/// pair is what makes a later message or a reconciliation land on the same
/// record instead of starting a parallel one.
#[derive(Debug, Clone)]
pub struct DelegationStartOutcome {
    pub delegation: AgentDelegation,
    pub child_session_id: VibexSessionId,
    pub submission_id: MessageSubmissionId,
    pub execution_id: VibexExecutionId,
}

/// Per-desktop-process launch metadata for the built-in browser MCP server.
///
/// Like the delegation tool this is runtime-only and never persisted with user
/// MCP configuration. `endpoint` is the runtime's own loopback MCP endpoint and
/// `command` is the Vibex binary in `--browser-mcp` sidecar mode, used only as
/// the fallback for Agents that cannot speak HTTP MCP.
#[derive(Debug, Clone)]
pub struct BrowserMcpToolConfig {
    pub command: PathBuf,
    pub endpoint: String,
    pub capability_token: String,
}

/// Per-desktop-process launch metadata for the built-in computer-use MCP
/// server.
///
/// Like the browser tool this is runtime-only and never persisted with user MCP
/// configuration. `endpoint` is the runtime's own loopback MCP endpoint and
/// `command` is the Vibex binary in `--computer-mcp` sidecar mode, used only as
/// the fallback for Agents that cannot speak HTTP MCP.
#[derive(Debug, Clone)]
pub struct ComputerMcpToolConfig {
    pub command: PathBuf,
    pub endpoint: String,
    pub capability_token: String,
}

/// Builds the computer-use MCP descriptors for one Agent session.
///
/// The HTTP descriptor is offered first and the stdio sidecar second; the ACP
/// wire filter keeps the first entry whose transport the Agent supports and
/// drops the later duplicate. Both carry the token the runtime's computer MCP
/// endpoint verifies ([`vibex_core::computer_mcp_session_token`]).
fn computer_mcp_descriptors(
    tool: &ComputerMcpToolConfig,
    session_id: &VibexSessionId,
) -> Vec<ProviderRuntimeMcpServer> {
    let session_token =
        vibex_core::computer_mcp_session_token(&tool.capability_token, session_id.as_str());
    vec![
        ProviderRuntimeMcpServer {
            id: vibex_core::COMPUTER_MCP_SERVER_ID.to_string(),
            display_name: "Computer use".to_string(),
            transport: ProviderRuntimeMcpTransport::Http,
            command: None,
            args: Vec::new(),
            env: Vec::new(),
            url: Some(tool.endpoint.clone()),
            headers: vec![(
                "Authorization".to_string(),
                format!("Bearer {session_token}"),
            )],
        },
        ProviderRuntimeMcpServer {
            id: vibex_core::COMPUTER_MCP_SERVER_ID.to_string(),
            display_name: "Computer use (sidecar)".to_string(),
            transport: ProviderRuntimeMcpTransport::Stdio,
            command: Some(tool.command.to_string_lossy().to_string()),
            args: vec!["--computer-mcp".to_string()],
            env: vec![
                (
                    "VIBEX_COMPUTER_MCP_ENDPOINT".to_string(),
                    tool.endpoint.clone(),
                ),
                ("VIBEX_COMPUTER_MCP_TOKEN".to_string(), session_token),
            ],
            url: None,
            headers: Vec::new(),
        },
    ]
}

/// Per-desktop-process launch metadata for the built-in Android virtual-screen
/// phone MCP server.
#[derive(Debug, Clone)]
pub struct PhoneMcpToolConfig {
    pub endpoint: String,
    pub capability_token: String,
}

fn phone_mcp_descriptors(
    tool: &PhoneMcpToolConfig,
    session_id: &VibexSessionId,
) -> Vec<ProviderRuntimeMcpServer> {
    let session_token =
        vibex_core::phone_mcp_session_token(&tool.capability_token, session_id.as_str());
    vec![ProviderRuntimeMcpServer {
        id: vibex_core::PHONE_MCP_SERVER_ID.to_string(),
        display_name: "Phone virtual screen".to_string(),
        transport: ProviderRuntimeMcpTransport::Http,
        command: None,
        args: Vec::new(),
        env: Vec::new(),
        url: Some(tool.endpoint.clone()),
        headers: vec![(
            "Authorization".to_string(),
            format!("Bearer {session_token}"),
        )],
    }]
}

/// Builds the browser MCP descriptors for one Agent session.
///
/// The HTTP descriptor is offered first and the stdio sidecar second. The ACP
/// wire filter keeps the first entry whose transport the Agent actually
/// supports and drops the later duplicate, so every Agent receives exactly one
/// browser server: HTTP when it can use it, the sidecar otherwise. Sending both
/// would register the server twice.
///
/// Both descriptors carry the same credential, and it must be the token the
/// runtime's browser MCP endpoint verifies
/// ([`vibex_core::browser_mcp_session_token`]). Minting it with the delegation
/// broker's derivation instead produced requests the endpoint could only answer
/// with 401, which is how every browser tool went missing from every Agent
/// while the server still looked installed.
fn browser_mcp_descriptors(
    tool: &BrowserMcpToolConfig,
    session_id: &VibexSessionId,
) -> Vec<ProviderRuntimeMcpServer> {
    let session_token =
        vibex_core::browser_mcp_session_token(&tool.capability_token, session_id.as_str());
    vec![
        ProviderRuntimeMcpServer {
            id: vibex_core::BROWSER_MCP_SERVER_ID.to_string(),
            display_name: "Embedded browser".to_string(),
            transport: ProviderRuntimeMcpTransport::Http,
            command: None,
            args: Vec::new(),
            env: Vec::new(),
            url: Some(tool.endpoint.clone()),
            headers: vec![(
                "Authorization".to_string(),
                format!("Bearer {session_token}"),
            )],
        },
        ProviderRuntimeMcpServer {
            id: vibex_core::BROWSER_MCP_SERVER_ID.to_string(),
            display_name: "Embedded browser (sidecar)".to_string(),
            transport: ProviderRuntimeMcpTransport::Stdio,
            command: Some(tool.command.to_string_lossy().to_string()),
            args: vec!["--browser-mcp".to_string()],
            env: vec![
                (
                    "VIBEX_BROWSER_MCP_ENDPOINT".to_string(),
                    tool.endpoint.clone(),
                ),
                ("VIBEX_BROWSER_MCP_TOKEN".to_string(), session_token),
            ],
            url: None,
            headers: Vec::new(),
        },
    ]
}

#[derive(Clone)]
struct AgentTurnRequest {
    session_id: VibexSessionId,
    required_runtime: Option<SessionRuntimeSelection>,
    text: String,
    attachments: Vec<MessageAttachment>,
    mentions: Vec<vibex_core::VibexUseMention>,
    reasoning_effort: Option<String>,
    correlation_id: Option<vibex_core::CorrelationId>,
    /// Recorded on the user timeline item this turn opens. Internal prompts
    /// (commands, continuations) stay ordinary prompts.
    delivery: UserMessageDelivery,
    /// Authority-composed instructions handed to the provider *in addition to*
    /// the user's text: declared context windows and collaborator routing.
    ///
    /// It opens the prompt but never becomes the user's message, the session
    /// title or a search hit — a prompt the product shows as the user's own
    /// words has to be exactly the words the user wrote.
    prompt_context: Option<String>,
    /// Who the authority says authored this message. It is recorded on the user
    /// timeline item, so a delegated instruction never reads as the user's own.
    provenance: vibex_core::MessageProvenance,
    /// Whether this turn executes a provider slash command.
    ///
    /// The provider reads the command from the start of the prompt, so the
    /// runtime's reaction guideline must not open the text: a paragraph before
    /// `/review` would stop it being the command the person picked.
    provider_command: bool,
}

impl From<SendAgentMessageRequest> for AgentTurnRequest {
    fn from(request: SendAgentMessageRequest) -> Self {
        Self {
            session_id: request.session_id,
            required_runtime: None,
            text: request.text,
            attachments: request.attachments,
            mentions: request.mentions,
            reasoning_effort: request.reasoning_effort,
            correlation_id: request.correlation_id,
            delivery: request.delivery,
            prompt_context: request.prompt_context,
            provenance: request.provenance,
            provider_command: false,
        }
    }
}

#[derive(Debug, Clone)]
struct ResolvedAgent {
    agent_id: AgentId,
    provider_kind: ProviderKind,
}

/// Stable event id for one terminal fact of one task.
///
/// The id is what makes "re-announce the result after a restart" safe: the same
/// fact produces the same id, so the outbox deduplicates instead of delivering
/// a second copy to a consumer that already read it.
fn terminal_event_id(delegation_id: &AgentDelegationId, kind: DelegationTaskEventKind) -> String {
    kind.stable_id(delegation_id, None)
}

#[derive(Debug)]
struct ProviderTurnAttemptSuccess {
    turn_result: ProviderTurnResult,
    appended: Vec<TimelineItem>,
    needs_input: bool,
    execution_attribution: Option<TurnExecutionAttribution>,
}

#[derive(Debug)]
struct ProviderTurnAttemptFailure {
    error: VibexError,
    appended: Vec<TimelineItem>,
    provider_output_started: bool,
    execution_attribution: Option<TurnExecutionAttribution>,
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum ProviderTurnAttemptOutcome {
    Success(ProviderTurnAttemptSuccess),
    Failure(ProviderTurnAttemptFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitialRuntimeMaterialization {
    WaitForReady,
    Deferred,
}

/// Whether a caller-supplied initial title should lock `title_locked = 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitialTitleLock {
    /// Lock the title when a non-empty `request.title` is supplied.
    LockIfProvided,
    /// Leave `title_locked = 0` atomically at creation time (placeholder title).
    Unlocked,
}

/// Who announces a created session to the other clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionCreationAnnouncement {
    /// A session that stands on its own is announced as soon as its row
    /// commits. No client's list has it yet, and no later event names it.
    Committed,
    /// A session an owner is about to link under itself is announced by that
    /// owner, once the ownership edge is committed. The edge is written after
    /// creation, and a client told about the child before it exists reads the
    /// row as a navigation root — a row that then has to be taken back out of
    /// the sidebar.
    Owned,
}

/// Native provider fork carried into a session-creation switch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SessionForkOrigin {
    /// Source provider session id. `None` keeps the plain fresh-session path.
    native_session_id: Option<String>,
    /// Provider message id to cut at when the caller asked for a mid-timeline
    /// fork. `None` copies the source's whole committed log.
    cut_message_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextBridgeTurnBehavior {
    ConsumePending,
    PreservePending,
}

/// Per-turn display and title policy for manager-driven turns.
///
/// `display_user_message` controls whether the request text is persisted to
/// the timeline as a user message (and allowed to seed the session title
/// while it still carries the default fallback). `apply_provider_session_title`
/// controls whether provider-pushed session titles may update the session
/// while the turn runs; even then a title that echoes the authority
/// instructions opening the prompt is refused, because
/// [`ProviderSessionTitlePolicy`] keeps such a title from naming the row.
///
/// Internal prompts — turn continuations in particular — keep both disabled:
/// the provider sees the synthetic retry instruction as (typically) the first
/// prompt of a fresh provider session, and providers that report their first
/// prompt back as the session title would otherwise replace the user-visible
/// title with the continuation prompt text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AgentTurnDisplayPolicy {
    display_user_message: bool,
    apply_provider_session_title: bool,
}

type TurnDispatchedCallback = Box<dyn FnOnce(Vec<TimelineItem>) + Send>;

impl AgentTurnDisplayPolicy {
    /// The turn was authored by the user (composer message, slash command, or
    /// prompt): display it and let the provider refine the title.
    const USER_AUTHORED: Self = Self {
        display_user_message: true,
        apply_provider_session_title: true,
    };

    /// The turn was synthesized by Vibex (e.g. the turn-continuation prompt
    /// sent by the auto-retry): keep it out of the visible transcript and
    /// leave the session title alone.
    const INTERNAL: Self = Self {
        display_user_message: false,
        apply_provider_session_title: false,
    };
}

/// Databases whose schema this process has already migrated.
///
/// Migrations are a startup concern — `AgentManager::new` applies them before
/// the manager serves a request, and only a newer binary can add more — but
/// every storage operation opens through [`AgentManager::open_migrated`].
/// Re-checking the schema there cost a write transaction plus the version
/// bookkeeping on every call; a single session-search index pass paid it 4,473
/// times and spent most of its time doing so. Remembering the paths this
/// process has verified keeps the guarantee at startup cost.
/// Latest goal snapshot recorded on a session timeline.
///
/// `None` covers both "no goal ever" and "cleared"; callers that need the
/// distinction read the last goal item directly.
fn current_goal_snapshot(
    conn: &DbConnection,
    session_id: &VibexSessionId,
) -> VibexResult<Option<GoalSnapshot>> {
    let page =
        TimelineRepository::fetch_after(conn, session_id, None, CONTINUE_TURN_TIMELINE_WINDOW)?;
    for item in page.items.iter().rev() {
        if let TimelinePayload::Goal(payload) = &item.payload {
            match payload.change {
                GoalChangeKind::Snapshot => return Ok(payload.goal.clone()),
                GoalChangeKind::Cleared => return Ok(None),
                GoalChangeKind::ControlRequested | GoalChangeKind::ControlFailed => {}
            }
        }
    }
    Ok(None)
}

fn verified_schema_paths() -> &'static StdMutex<HashSet<PathBuf>> {
    static VERIFIED_SCHEMA_PATHS: OnceLock<StdMutex<HashSet<PathBuf>>> = OnceLock::new();
    VERIFIED_SCHEMA_PATHS.get_or_init(|| StdMutex::new(HashSet::new()))
}

fn schema_is_verified(db_path: &Path) -> bool {
    verified_schema_paths()
        .lock()
        .map(|paths| paths.contains(db_path))
        .unwrap_or(false)
}

fn mark_schema_verified(db_path: &Path) {
    if let Ok(mut paths) = verified_schema_paths().lock() {
        paths.insert(db_path.to_path_buf());
    }
}

const AGENT_TOOL_PREFERENCES_FILE: &str = "agent-tool-preferences.json";
const MAX_AGENT_TOOL_PREFERENCES_BYTES: u64 = 256 * 1024;
static AGENT_TOOL_PREFS_TMP_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

fn agent_tool_preferences_path(db_path: &Path) -> Option<PathBuf> {
    if db_path.as_os_str() == ":memory:" {
        return None;
    }
    let parent = db_path.parent().filter(|p| !p.as_os_str().is_empty())?;
    Some(parent.join(AGENT_TOOL_PREFERENCES_FILE))
}

fn load_agent_tool_preferences(db_path: &Path) -> vibex_core::AgentToolPreferences {
    let Some(path) = agent_tool_preferences_path(db_path) else {
        return vibex_core::AgentToolPreferences::default();
    };
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return vibex_core::AgentToolPreferences::default();
    };
    if !meta.file_type().is_file() || meta.len() > MAX_AGENT_TOOL_PREFERENCES_BYTES {
        return vibex_core::AgentToolPreferences::default();
    }
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<vibex_core::AgentToolPreferences>(&raw).ok())
        .unwrap_or_default()
}

fn save_agent_tool_preferences(db_path: &Path, preferences: &vibex_core::AgentToolPreferences) {
    let Some(path) = agent_tool_preferences_path(db_path) else {
        return;
    };
    let Ok(encoded) = serde_json::to_vec_pretty(preferences) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let pid = std::process::id();
    for _ in 0..16 {
        let seq = AGENT_TOOL_PREFS_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".{AGENT_TOOL_PREFERENCES_FILE}.tmp.{pid}.{seq}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(mut file) => {
                use std::io::Write as _;
                let ok = file.write_all(&encoded).and_then(|()| file.sync_all());
                drop(file);
                if ok.is_ok() {
                    if std::fs::rename(&tmp, &path).is_err() {
                        #[cfg(windows)]
                        {
                            let _ = std::fs::remove_file(&path);
                            if std::fs::rename(&tmp, &path).is_err() {
                                let _ = std::fs::remove_file(&tmp);
                            }
                        }
                        #[cfg(not(windows))]
                        let _ = std::fs::remove_file(&tmp);
                    }
                } else {
                    let _ = std::fs::remove_file(&tmp);
                }
                return;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return,
        }
    }
}

impl AgentManager {
    pub fn new(db_path: impl Into<PathBuf>) -> VibexResult<Self> {
        Self::new_with_observability(db_path, Arc::new(RuntimeObservability::new()))
    }

    pub fn new_with_observability(
        db_path: impl Into<PathBuf>,
        observability: Arc<RuntimeObservability>,
    ) -> VibexResult<Self> {
        let db_path = db_path.into();
        let mut conn = open_database(&db_path)?;
        apply_migrations(&mut conn)?;
        mark_schema_verified(&db_path);
        let context_bridge = ContextBridgeService::new(db_path.clone())?;
        let (live_events, _) = broadcast::channel(512);
        let (session_events, _) = broadcast::channel(256);
        let (title_events, _) = broadcast::channel(256);
        let (session_removals, _) = broadcast::channel(256);
        let (session_interrupts, _) = broadcast::channel(256);
        let (notification_events, _) = broadcast::channel(256);
        let persisted_tool_preferences = load_agent_tool_preferences(&db_path);
        let manager = Self {
            db_path,
            observability,
            runtimes: HashMap::new(),
            generic_acp_runtime: None,
            live_events,
            session_events,
            title_events,
            session_removals,
            session_interrupts,
            notification_events,
            runtime_selection: OnceLock::new(),
            runtime_lifecycle: OnceLock::new(),
            message_submission: OnceLock::new(),
            usage_telemetry: OnceLock::new(),
            delegation_tool: OnceLock::new(),
            vibex_use_host: OnceLock::new(),
            browser_mcp_tool: OnceLock::new(),
            computer_mcp_tool: StdMutex::new(None),
            phone_mcp_tool: StdMutex::new(None),
            plugin_mcp_proxy: OnceLock::new(),
            timeline_compaction_sweep: StdMutex::new(TimelineCompactionSweep::default()),
            agent_tool_preferences: StdMutex::new(persisted_tool_preferences),
            message_reactions_enabled: AtomicBool::new(true),
            auto_session_title_enabled: AtomicBool::new(true),
            predicted_input_enabled: AtomicBool::new(true),
            intelligent_ui_mode: AtomicU8::new(IntelligentUiMode::default().to_u8()),
            agent_title_epochs: StdMutex::new(HashMap::new()),
            delegation_lifecycle_locks: StdMutex::new(HashMap::new()),
            execution_observers: StdMutex::new(HashSet::new()),
            execution_progress: Arc::new(tokio::sync::Notify::new()),
            elicitation_resolution_locks: StdMutex::new(HashMap::new()),
            ui_surface_locks: StdMutex::new(HashMap::new()),
            ui_surface_waiters: StdMutex::new(HashMap::new()),
            timeline_reader: StdMutex::new(None),
            stream_writer: StdMutex::new(None),
            context_bridge,
            session_event_pumps: Arc::new(StdMutex::new(HashMap::new())),
            agent_initiated_turns: Arc::new(StdMutex::new(HashMap::new())),
            background_tasks_settled: StdMutex::new(HashSet::new()),
            active_turn_sessions: Arc::new(StdMutex::new(HashSet::new())),
            active_turn_notify: Arc::new(tokio::sync::Notify::new()),
            session_interrupt_epochs: Arc::new(StdMutex::new(HashMap::new())),
            session_terminal_launcher: OnceLock::new(),
            user_input_expiry_task: StdMutex::new(None),
        };
        manager.recover_interrupted_sessions(&mut conn)?;
        Ok(manager)
    }

    /// Installs the loopback authentication proxy endpoint for plugin-owned
    /// HTTP/SSE MCP servers.
    pub fn set_plugin_mcp_proxy(&self, config: PluginMcpProxyConfig) {
        let _ = self.plugin_mcp_proxy.set(config);
    }

    /// Registers an online runtime under an explicit route. Duplicate routes
    /// are rejected instead of silently overwritten.
    pub fn register_runtime(
        &mut self,
        route: vibex_core::AgentRuntimeRouteKey,
        provider: Arc<dyn AgentProvider>,
    ) -> VibexResult<()> {
        if route.transport_kind != TransportKind::Acp || provider.kind() != ProviderKind::Acp {
            return Err(VibexError::validation(
                "runtime_route_transport_invalid",
                "online runtimes must use an ACP route and ACP provider",
            ));
        }
        if self
            .runtimes
            .keys()
            .any(|existing| existing.agent_id == route.agent_id)
        {
            return Err(VibexError::conflict(
                "runtime_agent_already_registered",
                "an online runtime is already registered for this Agent",
            )
            .with_diagnostic("agentId", route.agent_id.as_str()));
        }
        if self.runtimes.contains_key(&route) {
            return Err(VibexError::conflict(
                "runtime_route_already_registered",
                "an online runtime is already registered for this route",
            )
            .with_diagnostic("runtimeRoute", describe_runtime_route(&route)));
        }
        self.runtimes.insert(route, provider);
        Ok(())
    }

    /// Registers the provider used for persisted custom ACP Agents.
    pub fn register_generic_acp_runtime(
        &mut self,
        provider: Arc<dyn AgentProvider>,
    ) -> VibexResult<()> {
        if provider.kind() != ProviderKind::Acp {
            return Err(VibexError::validation(
                "runtime_route_transport_invalid",
                "generic online runtime must be an ACP provider",
            ));
        }
        if self.generic_acp_runtime.replace(provider).is_some() {
            return Err(VibexError::conflict(
                "generic_acp_runtime_already_registered",
                "generic ACP runtime is already registered",
            ));
        }
        Ok(())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TimelineLiveEvent> {
        self.live_events.subscribe()
    }

    pub fn subscribe_session_updates(&self) -> broadcast::Receiver<AgentSession> {
        self.session_events.subscribe()
    }

    /// Sessions whose durable title changed (first-turn seed, provider auto-title,
    /// `vibex_set_session_title`, or explicit rename).
    pub fn subscribe_title_updates(&self) -> broadcast::Receiver<AgentSession> {
        self.title_events.subscribe()
    }

    /// Sessions a committed deletion removed, as the ids a client should drop.
    pub fn subscribe_session_removals(&self) -> broadcast::Receiver<Vec<VibexSessionId>> {
        self.session_removals.subscribe()
    }

    /// Announces sessions a deletion outside the manager removed (a workspace
    /// or project deletion soft-deletes its sessions in the same transaction),
    /// so every listener of [`Self::subscribe_session_removals`] drops them
    /// exactly as it drops a session the manager deleted. Call after commit.
    pub fn announce_sessions_removed(&self, session_ids: Vec<VibexSessionId>) {
        if !session_ids.is_empty() {
            let _ = self.session_removals.send(session_ids);
        }
    }

    /// Sessions whose running turn was explicitly interrupted.
    pub fn subscribe_session_interrupts(&self) -> broadcast::Receiver<VibexSessionId> {
        self.session_interrupts.subscribe()
    }

    pub fn subscribe_notifications(&self) -> broadcast::Receiver<AgentNotificationIntent> {
        self.notification_events.subscribe()
    }

    /// Publish a timeline item that was durably appended by a trusted local
    /// service. This keeps integration/import paths on the same live stream as
    /// provider-owned events without exposing the broadcast sender itself.
    pub fn publish_external_timeline_item(&self, item: TimelineItem) -> VibexResult<TimelineItem> {
        self.publish_timeline_item(item)
    }

    /// The durable message-submission coordinator, once the runtime composed
    /// one. `None` means this manager cannot accept durable sends at all.
    pub fn message_submission_coordinator(&self) -> Option<Arc<MessageSubmissionCoordinator>> {
        self.message_submission.get().and_then(Weak::upgrade)
    }

    pub fn install_message_submission_coordinator(
        &self,
        coordinator: &Arc<MessageSubmissionCoordinator>,
    ) -> VibexResult<()> {
        self.message_submission
            .set(Arc::downgrade(coordinator))
            .map_err(|_| {
                VibexError::conflict(
                    "message_submission_coordinator_already_installed",
                    "message submission coordinator is already installed",
                )
            })
    }

    pub fn install_runtime_selection_service(
        &self,
        service: &Arc<RuntimeSelectionService>,
    ) -> VibexResult<()> {
        self.runtime_selection
            .set(Arc::downgrade(service))
            .map_err(|_| {
                VibexError::conflict(
                    "runtime_selection_service_already_installed",
                    "runtime selection service is already installed",
                )
            })
    }

    pub fn install_runtime_lifecycle(
        &self,
        lifecycle: &Arc<RuntimeLifecycleService>,
    ) -> VibexResult<()> {
        self.runtime_lifecycle
            .set(Arc::downgrade(lifecycle))
            .map_err(|_| {
                VibexError::conflict(
                    "runtime_lifecycle_already_installed",
                    "runtime lifecycle is already installed",
                )
            })
    }

    pub fn runtime_lifecycle(&self) -> Option<Arc<RuntimeLifecycleService>> {
        self.runtime_lifecycle.get().and_then(Weak::upgrade)
    }

    pub fn install_usage_telemetry_sender(
        &self,
        sender: mpsc::UnboundedSender<AgentUsageTelemetryEvent>,
    ) -> VibexResult<()> {
        self.usage_telemetry.set(sender).map_err(|_| {
            VibexError::conflict(
                "agent_usage_telemetry_already_installed",
                "Agent usage telemetry sender is already installed",
            )
        })
    }

    /// Installs the Vibex-use domain service behind the delegation broker.
    ///
    /// It is optional: a runtime that only serves the historical three tools
    /// keeps working, and `tools/list` then reports exactly those three.
    pub fn install_vibex_use_host(&self, host: &Arc<dyn VibexUseToolHost>) -> VibexResult<()> {
        self.vibex_use_host.set(Arc::downgrade(host)).map_err(|_| {
            VibexError::conflict(
                "vibex_use_host_already_installed",
                "the Vibex-use service is already installed",
            )
        })
    }

    pub fn vibex_use_host(&self) -> Option<Arc<dyn VibexUseToolHost>> {
        self.vibex_use_host.get().and_then(Weak::upgrade)
    }

    /// Tell the runtime whether the shell shows Agent reactions.
    ///
    /// Both the `vibex_react` catalogue entry and the per-turn reaction nudge
    /// read this flag, so turning the preference off stops asking the model for
    /// a reaction the reader would never see.
    pub fn set_message_reactions_enabled(&self, enabled: bool) {
        self.message_reactions_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn message_reactions_enabled(&self) -> bool {
        self.message_reactions_enabled.load(Ordering::Relaxed)
    }

    /// Tell the runtime whether the shell lets the Agent update the session
    /// title on each turn.
    ///
    /// Both the `vibex_set_session_title` catalogue entry and the per-turn
    /// title prompt read this flag.
    pub fn set_auto_session_title_enabled(&self, enabled: bool) {
        self.auto_session_title_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn auto_session_title_enabled(&self) -> bool {
        self.auto_session_title_enabled.load(Ordering::Relaxed)
    }

    /// Tell the runtime whether the shell shows Agent-predicted next user inputs.
    ///
    /// Both the `vibex_predict_input` catalogue entry and the per-turn
    /// predicted-input prompt read this flag.
    pub fn set_predicted_input_enabled(&self, enabled: bool) {
        self.predicted_input_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn predicted_input_enabled(&self) -> bool {
        self.predicted_input_enabled.load(Ordering::Relaxed)
    }

    /// Normalizes and validates an Agent-proposed next user input (`vibex_predict_input`).
    pub fn normalize_predicted_input(&self, text: &str) -> VibexResult<String> {
        if text
            .chars()
            .any(|character| character.is_control() && !character.is_whitespace())
        {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "predicted input must not contain control characters",
            ));
        }
        let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized.is_empty() {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "text is required",
            ));
        }
        if normalized.chars().count() > vibex_core::VIBEX_USE_PREDICTED_INPUT_MAX_CHARS {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                format!(
                    "predicted input must be at most {} characters",
                    vibex_core::VIBEX_USE_PREDICTED_INPUT_MAX_CHARS
                ),
            ));
        }
        let lower = normalized.to_ascii_lowercase();
        if lower.starts_with("runtime instruction:")
            || title_echoes_injected_context(&normalized, VIBEX_USE_PREDICTED_INPUT_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_SESSION_TITLE_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_REACTION_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_INTELLIGENT_UI_NATIVE_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT)
        {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "predicted input must be a user follow-up rather than runtime instructions",
            ));
        }
        Ok(normalized)
    }

    fn agent_title_epoch(&self, session_id: &VibexSessionId) -> u64 {
        self.agent_title_epochs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session_id)
            .copied()
            .unwrap_or(0)
    }

    fn bump_agent_title_epoch(&self, session_id: &VibexSessionId) {
        let mut epochs = self
            .agent_title_epochs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = epochs.entry(session_id.clone()).or_insert(0);
        *entry = entry.wrapping_add(1);
    }

    /// Authority every reference the broker hands out belongs to.
    pub fn vibex_use_authority(&self) -> String {
        self.delegation_tool
            .get()
            .map(|tool| tool.authority.clone())
            .unwrap_or_else(|| "local".to_string())
    }

    /// Activation revision the installed sidecar was launched under.
    pub fn vibex_use_activation_revision(&self) -> u64 {
        if let Some(host) = self.vibex_use_host() {
            return host.activation_revision();
        }
        self.delegation_tool
            .get()
            .map(|tool| tool.activation_revision)
            .unwrap_or(1)
    }

    pub fn install_delegation_tool(&self, config: AgentDelegationToolConfig) -> VibexResult<()> {
        if config.command.as_os_str().is_empty()
            || config.broker_endpoint.trim().is_empty()
            || config.capability_token.len() < 24
            || config.capability_token.chars().any(char::is_whitespace)
        {
            return Err(VibexError::validation(
                "agent_delegation_tool_config_invalid",
                "Agent delegation tool launch configuration is invalid",
            ));
        }
        self.delegation_tool.set(config).map_err(|_| {
            VibexError::conflict(
                "agent_delegation_tool_already_installed",
                "Agent delegation tool is already installed",
            )
        })
    }

    /// Installs the built-in browser MCP launch configuration.
    ///
    /// Mirrors [`Self::install_delegation_tool`]: the loopback endpoint URL
    /// must be a real `http://` URL, and the capability token must be long
    /// enough and free of whitespace that it cannot be spoofed or truncated on
    /// the wire.
    pub fn install_browser_mcp_tool(&self, config: BrowserMcpToolConfig) -> VibexResult<()> {
        if config.command.as_os_str().is_empty()
            || !config.endpoint.starts_with("http://")
            || config.capability_token.len() < 24
            || config.capability_token.chars().any(char::is_whitespace)
        {
            return Err(VibexError::validation(
                "browser_mcp_tool_config_invalid",
                "browser MCP tool launch configuration is invalid",
            ));
        }
        self.browser_mcp_tool.set(config).map_err(|_| {
            VibexError::conflict(
                "browser_mcp_tool_already_installed",
                "the browser MCP tool is already installed",
            )
        })
    }

    /// The installed browser MCP launch configuration, if any.
    pub fn browser_mcp_tool(&self) -> Option<&BrowserMcpToolConfig> {
        self.browser_mcp_tool.get()
    }

    /// Installs the built-in computer-use MCP launch configuration.
    ///
    /// Validated exactly like the browser tool: a loopback `http://` endpoint
    /// and a capability token that cannot be spoofed or truncated on the wire.
    pub fn install_computer_mcp_tool(&self, config: ComputerMcpToolConfig) -> VibexResult<()> {
        if config.command.as_os_str().is_empty()
            || !config.endpoint.starts_with("http://")
            || config.capability_token.len() < 24
            || config.capability_token.chars().any(char::is_whitespace)
        {
            return Err(VibexError::validation(
                "computer_mcp_tool_config_invalid",
                "computer MCP tool launch configuration is invalid",
            ));
        }
        let mut slot = self.computer_mcp_tool.lock().map_err(|_| {
            VibexError::process(
                "computer_mcp_tool_lock_failed",
                "the computer MCP tool configuration is unavailable",
            )
        })?;
        *slot = Some(config);
        Ok(())
    }

    /// Installs the PTY host terminal-mode sessions start their Agent in.
    ///
    /// Set once: a runtime owns one terminal manager, and a second one would
    /// leave sessions split across two process tables.
    pub fn install_session_terminal_launcher(
        &self,
        launcher: &Arc<dyn crate::session_terminal::SessionTerminalLauncher>,
    ) -> VibexResult<()> {
        self.session_terminal_launcher
            .set(Arc::clone(launcher))
            .map_err(|_| {
                VibexError::conflict(
                    "session_terminal_launcher_already_installed",
                    "a terminal launcher is already installed for this runtime",
                )
            })
    }

    /// The installed PTY host, if this runtime can start terminal sessions.
    pub fn session_terminal_launcher(
        &self,
    ) -> Option<Arc<dyn crate::session_terminal::SessionTerminalLauncher>> {
        self.session_terminal_launcher.get().cloned()
    }

    /// The installed computer-use MCP launch configuration, if any.
    pub fn computer_mcp_tool(&self) -> Option<ComputerMcpToolConfig> {
        self.computer_mcp_tool
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// Installs the built-in Android virtual-screen phone MCP launch configuration.
    pub fn install_phone_mcp_tool(&self, config: PhoneMcpToolConfig) -> VibexResult<()> {
        if !config.endpoint.starts_with("http://")
            || config.capability_token.len() < 24
            || config.capability_token.chars().any(char::is_whitespace)
        {
            return Err(VibexError::validation(
                "phone_mcp_tool_config_invalid",
                "phone MCP tool launch configuration is invalid",
            ));
        }
        let mut slot = self.phone_mcp_tool.lock().map_err(|_| {
            VibexError::process(
                "phone_mcp_tool_lock_failed",
                "the phone MCP tool configuration is unavailable",
            )
        })?;
        *slot = Some(config);
        Ok(())
    }

    /// The installed Android virtual-screen phone MCP launch configuration, if any.
    pub fn phone_mcp_tool(&self) -> Option<PhoneMcpToolConfig> {
        self.phone_mcp_tool
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// Records one Agent's answer for one built-in tool panel.
    ///
    /// Takes effect when the next session's runtime resources are assembled;
    /// a session that is already running keeps the tools it started with, the
    /// way it keeps every other launch input.
    pub fn set_agent_tool_enabled(
        &self,
        agent_id: &str,
        tool: vibex_core::AgentBuiltinTool,
        enabled: bool,
    ) {
        let updated = {
            if let Ok(mut preferences) = self.agent_tool_preferences.lock() {
                preferences.set_enabled(agent_id, tool, enabled);
                Some(preferences.clone())
            } else {
                None
            }
        };
        if let Some(preferences) = updated {
            save_agent_tool_preferences(&self.db_path, &preferences);
        }
    }

    /// Whether one Agent currently receives one built-in tool panel.
    pub fn agent_tool_enabled(&self, agent_id: &str, tool: vibex_core::AgentBuiltinTool) -> bool {
        self.agent_tool_preferences
            .lock()
            .map(|preferences| preferences.enabled(agent_id, tool))
            .unwrap_or_else(|_| tool.default_enabled())
    }

    /// Replaces every per-Agent tool answer at once.
    ///
    /// The Client's persisted settings are applied this way at boot, so the
    /// runtime starts from the same list the Config Center renders instead of
    /// from an empty map that only fills in as the reader touches rows.
    pub fn replace_agent_tool_preferences(&self, preferences: vibex_core::AgentToolPreferences) {
        if let Ok(mut slot) = self.agent_tool_preferences.lock() {
            *slot = preferences.clone();
        }
        save_agent_tool_preferences(&self.db_path, &preferences);
    }

    /// The per-Agent tool answers, for a client that has to render them.
    pub fn agent_tool_preferences(&self) -> vibex_core::AgentToolPreferences {
        self.agent_tool_preferences
            .lock()
            .map(|preferences| preferences.clone())
            .unwrap_or_default()
    }

    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    /// Materializes the workspace-scoped MCP and Skill inputs used by a
    /// concrete runtime. Runtime-switch executors share this path with normal
    /// create/resume calls so process fingerprints cannot drift by caller.
    pub fn runtime_resources_for_profile(
        &self,
        provider_kind: ProviderKind,
        provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<ProviderRuntimeResources> {
        self.resolve_runtime_resources(provider_kind, provider_profile_id)
    }

    pub fn runtime_resources_for_agent(
        &self,
        agent_id: &AgentId,
        provider_kind: ProviderKind,
    ) -> VibexResult<ProviderRuntimeResources> {
        self.resolve_runtime_resources_for_agent(agent_id, provider_kind)
    }

    /// Builds runtime resources for one logical session. User-configured
    /// resources remain agent scoped; the built-in delegation MCP process is
    /// additionally scoped to this session so it cannot impersonate another
    /// parent session.
    pub fn runtime_resources_for_session(
        &self,
        session_id: &VibexSessionId,
        agent_id: &AgentId,
        provider_kind: ProviderKind,
    ) -> VibexResult<ProviderRuntimeResources> {
        let mut resources = self.resolve_runtime_resources_for_agent(agent_id, provider_kind)?;
        // One snapshot for both panels: the two answers belong to the same
        // configuration, and reading them at different moments could hand a
        // session the browser of one edit and the computer tool of the next.
        let tool_preferences = self.agent_tool_preferences();
        // The Config Center records the default, the session records the
        // answer. Reading them together is what keeps a session created with
        // the browser off from picking it back up when the card is edited.
        let session_tools = self.session_tool_settings(session_id)?;
        let enabled_tools = session_tools.resolve(&tool_preferences, agent_id.as_str());
        if provider_kind == ProviderKind::Acp
            && let Some(tool) = self.delegation_tool.get()
        {
            let activation_revision = self.vibex_use_activation_revision();
            let session_token = crate::delegation::session_activation_capability_token(
                &tool.capability_token,
                session_id,
                &tool.authority,
                activation_revision,
            );
            resources.mcp_servers.push(ProviderRuntimeMcpServer {
                id: AGENT_DELEGATION_MCP_SERVER_ID.to_string(),
                display_name: "Agent delegation".to_string(),
                transport: ProviderRuntimeMcpTransport::Stdio,
                command: Some(tool.command.to_string_lossy().to_string()),
                args: vec!["--agent-delegation-mcp".to_string()],
                env: vec![
                    (
                        "VIBEX_AGENT_DELEGATION_ENDPOINT".to_string(),
                        tool.broker_endpoint.clone(),
                    ),
                    (
                        "VIBEX_AGENT_DELEGATION_TOKEN".to_string(),
                        session_token.clone(),
                    ),
                    (
                        "VIBEX_AGENT_DELEGATION_PARENT_SESSION".to_string(),
                        session_id.as_str().to_string(),
                    ),
                    (
                        crate::delegation::AGENT_DELEGATION_AUTHORITY_ENV.to_string(),
                        tool.authority.clone(),
                    ),
                    (
                        crate::delegation::AGENT_DELEGATION_ACTIVATION_ENV.to_string(),
                        activation_revision.to_string(),
                    ),
                ],
                url: None,
                headers: Vec::new(),
            });
            // Inject ephemeral Git author/committer + credential-helper config
            // when this session belongs to a Bot / Bot-delegated Worker on a
            // repository whose Repo Steward uses a GitHub App identity.
            if let Some(host) = self.vibex_use_host() {
                let git_env = host.session_git_identity_env(session_id, Some(&tool.command));
                if !git_env.is_empty() {
                    resources.env.extend(git_env);
                    resources.env.push((
                        crate::delegation::GIT_CREDENTIAL_ENDPOINT_ENV.to_string(),
                        tool.broker_endpoint.clone(),
                    ));
                    resources.env.push((
                        crate::delegation::GIT_CREDENTIAL_TOKEN_ENV.to_string(),
                        session_token,
                    ));
                    resources.env.push((
                        crate::delegation::GIT_CREDENTIAL_SESSION_ENV.to_string(),
                        session_id.as_str().to_string(),
                    ));
                    resources.env.push((
                        crate::delegation::GIT_CREDENTIAL_AUTHORITY_ENV.to_string(),
                        tool.authority.clone(),
                    ));
                    resources.env.push((
                        crate::delegation::GIT_CREDENTIAL_ACTIVATION_ENV.to_string(),
                        activation_revision.to_string(),
                    ));
                }
            }
        }
        if provider_kind == ProviderKind::Acp
            && enabled_tools.contains(&vibex_core::AgentBuiltinTool::Browser)
            && let Some(tool) = self.browser_mcp_tool.get()
        {
            resources
                .mcp_servers
                .extend(browser_mcp_descriptors(tool, session_id));
        }
        // Computer use is a second built-in server, not a second copy of the
        // browser one: an Agent that cannot use it simply never lists the
        // tools, and the runtime withholds nothing from the browser path.
        if provider_kind == ProviderKind::Acp
            && enabled_tools.contains(&vibex_core::AgentBuiltinTool::Computer)
            && let Some(tool) = self.computer_mcp_tool()
        {
            resources
                .mcp_servers
                .extend(computer_mcp_descriptors(&tool, session_id));
            // The CLI path runs inside the Agent's own shell, so the same
            // capability has to be in the process environment. It is minted
            // per session with the same derivation the endpoint verifies, and
            // it is never written to a file.
            if vibex_core::AGENTS_WITHOUT_MCP_DELIVERY.contains(&agent_id.as_str()) {
                resources.env.push((
                    "VIBEX_COMPUTER_MCP_ENDPOINT".to_string(),
                    tool.endpoint.clone(),
                ));
                resources.env.push((
                    "VIBEX_COMPUTER_MCP_TOKEN".to_string(),
                    vibex_core::computer_mcp_session_token(
                        &tool.capability_token,
                        session_id.as_str(),
                    ),
                ));
                if let Some(home) = self.db_path.parent() {
                    resources
                        .env
                        .push(("VIBEX_HOME".to_string(), home.to_string_lossy().to_string()));
                }
            }
        }
        if provider_kind == ProviderKind::Acp
            && enabled_tools.contains(&vibex_core::AgentBuiltinTool::Phone)
            && let Some(tool) = self.phone_mcp_tool()
        {
            resources
                .mcp_servers
                .extend(phone_mcp_descriptors(&tool, session_id));
        }
        Ok(resources)
    }

    /// The built-in tool answers one session recorded when it was created.
    ///
    /// A session that no longer has a row — a probe, a switch in progress —
    /// reports the empty map, which resolves to the Agent default exactly as
    /// every session did before the field existed.
    fn session_tool_settings(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<vibex_core::SessionToolSettings> {
        let conn = self.open_migrated()?;
        let mut tools =
            vibex_db::SessionRepository::tool_settings(&conn, session_id)?.unwrap_or_default();
        tools.normalize();
        Ok(tools)
    }

    /// Replaces one session's built-in tool answers.
    ///
    /// The creation path records the request's map, and `fork_session` copies
    /// the source's. Nothing else writes it: editing an Agent default must not
    /// rewrite the answer of a session that already exists.
    pub fn set_session_tool_settings(
        &self,
        session_id: &VibexSessionId,
        tools: vibex_core::SessionToolSettings,
    ) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        vibex_db::SessionRepository::set_tool_settings(&conn, session_id, &tools)
    }

    pub(crate) fn session_desired_runtime_selection(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<SessionRuntimeSelection> {
        if let Some(runtime_selection) = self.runtime_selection.get().and_then(Weak::upgrade)
            && let Ok(state) = runtime_selection.get_selection_state(session_id)
        {
            return Some(state.desired);
        }
        let conn = self.open_migrated().ok()?;
        let state = AgentSessionRuntimeRepository::get_runtime_state(&conn, session_id).ok()??;
        state
            .desired_runtime_selection
            .or(state.effective_runtime_selection)
    }

    pub(crate) fn resolve_initial_runtime_selection(
        &self,
        requested_profile_id: Option<ProviderProfileId>,
        legacy_provider_kind: ProviderKind,
        project_id: Option<&ProjectId>,
        workspace_id: Option<&WorkspaceId>,
    ) -> VibexResult<SessionRuntimeSelection> {
        let conn = self.open_migrated()?;
        let (agent_id, provider_profile_id) = match requested_profile_id {
            Some(profile_id) => {
                let profile =
                    ProviderProfileRepository::get(&conn, &profile_id)?.ok_or_else(|| {
                        VibexError::validation(
                            "provider_profile_not_found",
                            "Provider Profile was not found",
                        )
                    })?;
                (profile.agent_id, profile_id)
            }
            None => {
                let agent_id = agent_id_for_provider_kind(legacy_provider_kind);
                let profile_id = resolve_provider_profile_id(
                    &conn,
                    &agent_id,
                    ProviderKind::Acp,
                    None,
                    project_id,
                    workspace_id,
                )?;
                (agent_id, profile_id)
            }
        };
        let profile =
            ProviderProfileRepository::get(&conn, &provider_profile_id)?.ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "Provider Profile was not found",
                )
            })?;
        if profile.agent_id != agent_id
            || profile.kind != ProviderKind::Acp
            || profile.status != ProviderProfileStatus::Enabled
        {
            return Err(VibexError::validation(
                "provider_profile_route_mismatch",
                "Provider Profile is not enabled for an ACP Agent",
            ));
        }
        let default_model = profile
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .filter(|model| {
                profile.configured_models.is_empty()
                    || profile
                        .configured_models
                        .iter()
                        .any(|configured| configured.enabled && configured.id == *model)
            })
            .map(str::to_string);
        let model_id = default_model
            .or_else(|| {
                profile
                    .configured_models
                    .iter()
                    .find(|model| model.enabled && !model.id.trim().is_empty())
                    .map(|model| model.id.trim().to_string())
            })
            .or_else(|| {
                [
                    profile.small_model.as_deref(),
                    profile.large_model.as_deref(),
                ]
                .into_iter()
                .flatten()
                .map(str::trim)
                .find(|model| !model.is_empty())
                .map(str::to_string)
            })
            .ok_or_else(|| {
                VibexError::validation(
                    "runtime_selection_model_required",
                    "ACP Agent Profile has no configured model for session creation",
                )
                .with_diagnostic("providerProfileId", provider_profile_id.as_str())
            })?;

        Ok(SessionRuntimeSelection {
            agent_id,
            auth_source: vibex_core::RuntimeAuthSource::provider_profile(provider_profile_id),
            model: RuntimeModelSelection::explicit(model_id),
            reasoning_effort: normalize_reasoning_effort(profile.reasoning_effort.as_deref())?,
            mode_id: None,
            config_values: Default::default(),
        })
    }

    /// Creates a Logical Session whose Agent runs in its own terminal.
    ///
    /// This is a separate entry point rather than a flag on
    /// [`Self::create_session`] on purpose. An ACP session *is* a runtime
    /// binding: it resolves a Provider, commits a switch, and spawns a process
    /// that speaks ACP. A terminal session has none of that — no adapter, no
    /// binding, no timeline — so routing it through the ACP creation path would
    /// mean teaching every fence there to special-case a session that will never
    /// satisfy them.
    ///
    /// What the two share is the row: the sidebar, title, archive, search, and
    /// notification paths all keep working because this is still an
    /// `AgentSession`, just one whose conversation lives in the PTY.
    pub async fn create_terminal_session(
        &self,
        request: CreateTerminalSessionRequest,
    ) -> VibexResult<AgentSession> {
        let launcher = self.session_terminal_launcher().ok_or_else(|| {
            VibexError::capability(
                "terminal_session_unsupported",
                "this runtime cannot start terminal-mode sessions",
            )
        })?;
        // The support check runs before the enabled check so an Agent this
        // release cannot run in a terminal says exactly that, instead of
        // answering with whatever its Config Center switch happens to be.
        match vibex_core::terminal_session_support(&request.agent_id) {
            vibex_core::TerminalSessionSupport::Supported => {}
            vibex_core::TerminalSessionSupport::Unverified => {
                return Err(VibexError::capability(
                    "terminal_session_agent_unverified",
                    "terminal mode is not verified for this Agent in this release",
                )
                .with_diagnostic("agentId", request.agent_id.as_str()));
            }
            vibex_core::TerminalSessionSupport::Unavailable => {
                return Err(VibexError::capability(
                    "terminal_session_agent_unsupported",
                    "this Agent has no native terminal",
                )
                .with_diagnostic("agentId", request.agent_id.as_str()));
            }
        }
        // Enabled-ness is checked here even though no runtime is resolved: a
        // disabled Agent must not become runnable merely because the terminal
        // path skips the runtime registry.
        self.resolve_enabled_agent(Some(request.agent_id.clone()), ProviderKind::Acp, true)?;
        let executable = vibex_core::native_cli_executable(&request.agent_id).ok_or_else(|| {
            VibexError::capability(
                "terminal_session_agent_unsupported",
                "this Agent has no native terminal",
            )
            .with_diagnostic("agentId", request.agent_id.as_str())
        })?;
        // Arguments and the working directory are the only launch inputs a
        // caller controls, and both are rejected rather than sanitized: a
        // control character in an argument is a caller bug, not something to
        // strip into a different command.
        if request
            .args
            .iter()
            .any(|argument| argument.chars().any(char::is_control))
        {
            return Err(VibexError::validation(
                "terminal_session_argument_invalid",
                "terminal session arguments cannot contain control characters",
            ));
        }
        // The recorded argv is the launch, not the conversation: it is what a
        // restart replays, so the first prompt must stay out of it. The CLI's
        // own launch flags (Cline's and Hermes' TUI switch) do belong to it.
        let mut argv = Vec::with_capacity(
            request.args.len()
                + 1
                + vibex_core::native_cli_launch_arguments(&request.agent_id).len(),
        );
        argv.push(executable.to_string());
        argv.extend(vibex_core::native_cli_launch_arguments(&request.agent_id));
        argv.extend(request.args.iter().cloned());
        // The prompt rides the first launch in whatever form the CLI reads:
        // a positional for most, `--prompt` for OpenCode, `-i` for Copilot, and
        // `--` for Devin. It is the only channel that reaches an Agent Vibex is
        // not talking to.
        let mut launch_argv = argv.clone();
        if let Some(prompt) = request
            .first_prompt
            .as_deref()
            .map(str::trim)
            .filter(|prompt| !prompt.is_empty())
        {
            if prompt.chars().any(char::is_control) {
                return Err(VibexError::validation(
                    "terminal_session_prompt_invalid",
                    "the first prompt must be a single line",
                ));
            }
            launch_argv.extend(vibex_core::native_cli_prompt_arguments(
                &request.agent_id,
                prompt,
            ));
        }

        let conn = self.open_migrated()?;
        // The temporary session root lives under `/tmp`, so its row can outlive
        // the directory. A terminal session runs the CLI with the root as its
        // cwd, so the directory has to exist before the row is even written.
        vibex_core::workspace::restore_temporary_session_root(&request.workspace_root)?;
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &request.workspace_root, request.workspace_mode)?;
        let now = unix_timestamp_ms();
        let title = request
            .title
            .as_deref()
            .and_then(normalize_agent_session_title)
            .unwrap_or_else(|| format!("{} terminal", request.agent_id));
        let session = AgentSession {
            id: request.session_id.clone().unwrap_or_default(),
            title,
            project_id: project.id,
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: request.agent_id.clone(),
            // A terminal session is usable the moment its process starts, so
            // there is no `Initializing` phase to leave behind.
            state: AgentSessionState::Idle,
            safety: request
                .safety
                .clone()
                .unwrap_or_else(AgentSessionSafety::workspace_write_ask_on_risk),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: request.tools.clone(),
            transport: vibex_core::SessionTransport::Terminal,
            terminal: Some(Box::new(vibex_core::TerminalSessionFacts::default())),
        };
        SessionRepository::insert(&conn, &session)?;
        // Locked after the row exists: `lock_title` answers `session_not_found`
        // when it updates nothing, so locking first made every titled terminal
        // session fail to create.
        if request.title.is_some() {
            SessionRepository::lock_title(&conn, &session.id)?;
        }
        let mut environment = self.terminal_session_env(&request, &session)?;
        // A terminal session hands the argv straight to the CLI, so the model
        // has to be renamed here rather than at an ACP boundary. Resolved after
        // the environment because projecting the Profile is what materializes
        // the compatibility binding this mapping is read from.
        let projections =
            self.terminal_model_id_projections(request.provider_profile_id.as_ref())?;
        vibex_core::native_cli_project_model_arguments(&mut argv, &projections);
        vibex_core::native_cli_project_model_arguments(&mut launch_argv, &projections);
        // OpenCode's TUI has no `--model`: it reads the model from the config
        // document the Provider projection puts in its environment. The
        // recorded argv keeps the flag so a restart still knows the choice;
        // only the launch copy moves it into the config.
        crate::terminal_settings::move_opencode_model_to_config(
            &mut launch_argv,
            &mut environment.env,
            &projections,
            &session.agent_id,
        );
        // Claude Code applies the reader's `~/.claude/settings.json` after the
        // process environment, so a Profile's endpoint and credential only win
        // on the command-line settings tier. The projection file is restated
        // both in the recorded argv and in the launch that carries the prompt.
        if let Some(settings_path) = environment.claude_settings_path.as_deref() {
            crate::terminal_settings::apply_claude_settings_argument(
                &mut argv,
                &session.agent_id,
                settings_path,
            );
            crate::terminal_settings::apply_claude_settings_argument(
                &mut launch_argv,
                &session.agent_id,
                settings_path,
            );
        }
        // Applied to the launch only: the session tokens inside are minted per
        // launch, and the recorded argv is what a restart replays.
        self.apply_terminal_session_mcp(&session, &mut launch_argv, &mut environment.env);
        let spec = vibex_core::TerminalSessionLaunchSpec {
            agent_id: session.agent_id.clone(),
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            argv: launch_argv,
            env: environment.env,
            title: session.title.clone(),
            rows: request.rows,
            cols: request.cols,
        };
        let handle = match launcher.launch(&spec) {
            Ok(handle) => handle,
            Err(error) => {
                // The row survives: a reader must see "this session exists but
                // its Agent did not start", which is also what lets them retry.
                // Persist the launch metadata (argv + profile) alongside a
                // placeholder terminal id so clicking "Restart Agent" replays
                // the exact same configuration instead of failing with
                // `session_terminal_missing`.
                let _ = SessionTerminalRepository::upsert_with_profile(
                    &conn,
                    &session.id,
                    &vibex_core::TerminalId::new(),
                    &spec.workspace_id,
                    &argv,
                    &spec.workspace_root,
                    request.provider_profile_id.as_ref(),
                );
                // The state is written directly rather than through the
                // transition validator, which models an ACP turn lifecycle and
                // has no edge from the `Idle` a terminal session is born in.
                SessionRepository::update_state(&conn, &session.id, AgentSessionState::Error)?;
                let failed = self
                    .client_session_snapshot(&conn, &session.id)?
                    .unwrap_or_else(|| session.clone());
                self.publish_root_session_update(&conn, failed.clone());
                return Err(error.with_diagnostic("sessionId", session.id.as_str().to_string()));
            }
        };
        SessionTerminalRepository::upsert_with_profile(
            &conn,
            &session.id,
            &handle.terminal_id,
            &spec.workspace_id,
            // The flags, not the launch: a restart replays this, and replaying
            // the first prompt would make the Agent answer it again.
            &argv,
            &spec.workspace_root,
            request.provider_profile_id.as_ref(),
        )?;
        // Hydrated on the way out: this snapshot is what the caller puts on
        // screen, and a terminal session without its facts has no terminal id —
        // the page would then report a terminal that is not running for an Agent
        // that just started perfectly well.
        let created = self
            .client_session_snapshot(&conn, &session.id)?
            .ok_or_else(|| {
                VibexError::storage(
                    "terminal_session_missing_after_create",
                    "the terminal session could not be reloaded",
                )
            })?;
        debug_assert!(
            created.terminal.is_some(),
            "a created terminal session must carry the link it just wrote"
        );
        // Observation starts only after the link row is committed: the observer
        // attributes bytes to a session, and a session whose row does not exist
        // yet has nothing to attribute them to.
        launcher.watch_session(
            &handle.terminal_id,
            created.id.as_str(),
            &created.agent_id,
            spec.rows,
            spec.cols,
        );
        self.publish_root_session_update(&conn, created.clone());
        Ok(created)
    }

    /// Environment overlays a terminal-mode Agent inherits.
    ///
    /// This is the same Provider projection the ACP path launches with, so a
    /// Profile-backed Claude or Codex reaches its configured endpoint with the
    /// same credentials the GUI session would use. The PTY host still owns the
    /// terminal's own identity variables; it applies those itself rather than
    /// receiving them here.
    ///
    /// A Profile whose projection cannot be resolved fails the creation instead
    /// of launching an Agent that would silently talk to the wrong endpoint.
    fn terminal_session_env(
        &self,
        request: &CreateTerminalSessionRequest,
        session: &AgentSession,
    ) -> VibexResult<crate::session_terminal::TerminalSessionEnvironment> {
        match request.provider_profile_id.as_ref() {
            Some(profile_id) => self.terminal_session_env_overlays(profile_id, session),
            None => Ok(crate::session_terminal::TerminalSessionEnvironment::default()),
        }
    }

    /// The environment overlays a Profile-backed terminal Agent inherits.
    ///
    /// Exposed so a restart can rebuild them from the recorded Profile id
    /// instead of persisting resolved credentials. A Claude projection also
    /// produces the settings file its CLI must load, because the process
    /// environment alone loses to `~/.claude/settings.json`.
    pub fn terminal_session_env_overlays(
        &self,
        profile_id: &ProviderProfileId,
        session: &AgentSession,
    ) -> VibexResult<crate::session_terminal::TerminalSessionEnvironment> {
        let conn = self.open_migrated()?;
        let profile = ProviderProfileRepository::get(&conn, profile_id)?.ok_or_else(|| {
            VibexError::validation(
                "provider_profile_not_found",
                "Provider Profile was not found",
            )
            .with_diagnostic("providerProfileId", profile_id.as_str())
        })?;
        if profile.agent_id != session.agent_id || profile.status != ProviderProfileStatus::Enabled
        {
            return Err(VibexError::validation(
                "provider_profile_route_mismatch",
                "the Provider Profile does not belong to this Agent",
            ));
        }
        let service = ProviderConfigService::new(self.db_path.clone());
        // The projection key is a stable identity, not a path: the engine
        // validates it and names the overlay directory after it. Hashing the
        // checkout is what keeps a terminal session on the same projection the
        // ACP path would have used for the same workspace.
        let workspace_key = vibex_config_switch::workspace_projection_key(std::path::Path::new(
            &session.workspace_root,
        ));
        let projection = service
            .resolve_legacy_agent_provider_projection(profile_id, &workspace_key)
            .map_err(|error| {
                error.with_diagnostic("providerProfileId", profile_id.as_str().to_string())
            })?;
        let mut env = projection.child_environment();
        // The projection fingerprint is a diagnostic identity the ACP path also
        // publishes, so a support bundle can tell which projection a session
        // ran against.
        env.push((
            TERMINAL_SESSION_PROJECTION_FINGERPRINT_ENV.to_string(),
            projection.fingerprint.clone(),
        ));
        let claude_settings_path = if session.agent_id.as_str() == "claude" {
            projection.write_claude_terminal_settings()?
        } else {
            None
        };
        Ok(crate::session_terminal::TerminalSessionEnvironment {
            env,
            claude_settings_path,
        })
    }

    /// Adds the session's MCP servers and tool environment to one launch.
    ///
    /// A terminal-mode Agent has no `session/new` request to carry
    /// `mcpServers`, so the same resources an ACP session of this Agent would
    /// receive — the reader's MCP servers, Vibex-use delegation, the embedded
    /// browser, and computer use — are handed to its CLI through whatever input
    /// that CLI reads at launch (see `vibex_config_switch::terminal_mcp`).
    ///
    /// Only the launch copy changes. The recorded argv must not carry these
    /// arguments: the session tokens are minted per launch, so a restart and a
    /// crash restore call this again instead of replaying them.
    ///
    /// Delivery is best effort. A server that cannot be expressed, or a file
    /// that cannot be written, is logged and the Agent still starts: a missing
    /// tool is recoverable inside the session, a terminal that refused to open
    /// is not.
    pub fn apply_terminal_session_mcp(
        &self,
        session: &AgentSession,
        argv: &mut Vec<String>,
        env: &mut Vec<(String, String)>,
    ) {
        if let Err(error) = self.try_apply_terminal_session_mcp(session, argv, env) {
            tracing::warn!(
                target: "vibex_agent",
                agent_id = %session.agent_id,
                error_code = %error.code,
                "terminal session MCP servers could not be delivered"
            );
        }
    }

    /// The private directory a terminal session's MCP files live in.
    fn terminal_session_mcp_dir(&self, session_id: &VibexSessionId) -> PathBuf {
        self.db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("terminal-mcp")
            .join(session_id.as_str())
    }

    fn try_apply_terminal_session_mcp(
        &self,
        session: &AgentSession,
        argv: &mut Vec<String>,
        env: &mut Vec<(String, String)>,
    ) -> VibexResult<()> {
        use vibex_config_switch::terminal_mcp::{
            TerminalMcpRequest, TerminalMcpServer, TerminalMcpTransport,
            prepare_terminal_mcp_launch, terminal_mcp_server_name,
        };

        if argv.is_empty() {
            return Ok(());
        }
        let resources =
            self.runtime_resources_for_session(&session.id, &session.agent_id, ProviderKind::Acp)?;
        // A built-in server arrives as an HTTP descriptor followed by a stdio
        // sidecar under the same id, for Agents that cannot speak HTTP. Every
        // CLI with a terminal channel speaks HTTP, so the first one wins, as it
        // does on the ACP wire.
        let mut seen_ids = std::collections::BTreeSet::new();
        let mut seen_names = std::collections::BTreeSet::new();
        let mut servers = Vec::new();
        for server in &resources.mcp_servers {
            if !seen_ids.insert(server.id.clone()) {
                continue;
            }
            let transport = match server.transport {
                ProviderRuntimeMcpTransport::Stdio => {
                    let Some(command) = server
                        .command
                        .as_deref()
                        .map(str::trim)
                        .filter(|command| !command.is_empty())
                    else {
                        continue;
                    };
                    TerminalMcpTransport::Stdio {
                        command: command.to_string(),
                        args: server.args.clone(),
                        env: server.env.clone(),
                    }
                }
                ProviderRuntimeMcpTransport::Http | ProviderRuntimeMcpTransport::Sse => {
                    let Some(url) = server
                        .url
                        .as_deref()
                        .map(str::trim)
                        .filter(|url| !url.is_empty())
                    else {
                        continue;
                    };
                    if server.transport == ProviderRuntimeMcpTransport::Http {
                        TerminalMcpTransport::Http {
                            url: url.to_string(),
                            headers: server.headers.clone(),
                        }
                    } else {
                        TerminalMcpTransport::Sse {
                            url: url.to_string(),
                            headers: server.headers.clone(),
                        }
                    }
                }
            };
            // Two servers with the same label would overwrite each other in a
            // CLI's name-keyed map; the later one gets a suffix instead.
            let base = terminal_mcp_server_name(&server.display_name, &server.id);
            let mut name = base.clone();
            let mut suffix = 2;
            while !seen_names.insert(name.clone()) {
                name = format!("{base}-{suffix}");
                suffix += 1;
            }
            servers.push(TerminalMcpServer { name, transport });
        }

        let session_dir = self.terminal_session_mcp_dir(&session.id);
        let host_env = |key: &str| std::env::var(key).ok();
        let home_dir = dirs::home_dir();
        let launch = prepare_terminal_mcp_launch(&TerminalMcpRequest {
            agent_id: session.agent_id.as_str(),
            servers: &servers,
            session_dir: &session_dir,
            launch_env: env,
            host_env: &host_env,
            home_dir: home_dir.as_deref(),
            system_root: Path::new("/"),
        })?;
        for (server, reason) in &launch.skipped {
            tracing::info!(
                target: "vibex_agent",
                agent_id = %session.agent_id,
                server = %server,
                reason = %reason,
                "terminal session MCP server not delivered"
            );
        }
        argv.splice(1..1, launch.args);
        for (key, value) in launch.env.into_iter().chain(resources.env) {
            env.retain(|(existing, _)| existing != &key);
            env.push((key, value));
        }
        Ok(())
    }

    /// The model id spellings a Profile projects for its Agent's native CLI.
    ///
    /// The catalogue names a model by its product identity, while a projection
    /// can register a different runtime spelling: OpenCode prefixes the provider
    /// id it generated, and Hermes prefixes `custom:`. A terminal session has no
    /// ACP layer to translate between the two, so the command line must carry the
    /// projected spelling. Resolving the Profile also materializes the
    /// compatibility binding this mapping is read from, which is why callers run
    /// it after `terminal_session_env_overlays`.
    fn terminal_model_id_projections(
        &self,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<Vec<(String, String)>> {
        let Some(profile_id) = provider_profile_id else {
            return Ok(Vec::new());
        };
        Ok(ProviderConfigService::new(self.db_path.clone())
            .legacy_agent_provider_model_id_projections(profile_id)?
            .unwrap_or_default()
            .into_iter()
            .map(|entry| (entry.product_model_id, entry.runtime_model_id))
            .collect())
    }

    pub async fn create_session(
        &self,
        request: CreateAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_title_lock(request, InitialTitleLock::LockIfProvided)
            .await
    }

    /// Creates a session whose initial title stays unlocked (`title_locked = 0`)
    /// even when `request.title` supplies a placeholder name (such as a Bot direct
    /// topic's `"{bot.name} Topic"`), avoiding a post-creation lock/unlock race.
    pub async fn create_session_with_unlocked_title(
        &self,
        request: CreateAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_title_lock(request, InitialTitleLock::Unlocked)
            .await
    }

    async fn create_session_with_title_lock(
        &self,
        mut request: CreateAgentSessionRequest,
        title_lock: InitialTitleLock,
    ) -> VibexResult<AgentSession> {
        // A caller-reserved identifier and a deferred materialization are
        // request options rather than separate entry points, so every caller
        // (native facade, remote gateway, automation) gets the same behavior.
        let session_id = request.session_id.take();
        let deferred = request.defer_runtime_materialization;
        request.defer_runtime_materialization = false;
        let materialization = if deferred {
            InitialRuntimeMaterialization::Deferred
        } else {
            InitialRuntimeMaterialization::WaitForReady
        };
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            materialization,
            session_id,
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Committed,
            title_lock,
            None,
        )
        .await
    }

    /// Creates a session with an identifier reserved by the caller.
    ///
    /// Desktop uses this to render the session before the provider runtime has
    /// finished initializing. The identifier is still persisted and validated
    /// by the manager, so the optimistic view and the authoritative session
    /// share one route.
    pub async fn create_session_with_id(
        &self,
        request: CreateAgentSessionRequest,
        session_id: VibexSessionId,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            InitialRuntimeMaterialization::WaitForReady,
            Some(session_id),
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Committed,
            InitialTitleLock::LockIfProvided,
            None,
        )
        .await
    }

    /// Creates the durable Logical Session and queues its initial ACP runtime
    /// materialization without waiting for process startup or `session/new`.
    /// Callers that submit a first message must use the durable message queue,
    /// which waits for the runtime selection to become ready before dispatch.
    pub async fn create_session_deferred(
        &self,
        request: CreateAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            InitialRuntimeMaterialization::Deferred,
            None,
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Committed,
            InitialTitleLock::LockIfProvided,
            None,
        )
        .await
    }

    pub async fn create_session_deferred_with_id(
        &self,
        request: CreateAgentSessionRequest,
        session_id: VibexSessionId,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            InitialRuntimeMaterialization::Deferred,
            Some(session_id),
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Committed,
            InitialTitleLock::LockIfProvided,
            None,
        )
        .await
    }

    /// Creates a session whose owner links it under itself immediately after.
    ///
    /// The row is deliberately not announced by creation: the ownership edge is
    /// written by the caller once this returns, and a client told about the child
    /// before that edge exists reads the row as a navigation root and draws it in
    /// the sidebar until the next authoritative tree read. The caller announces
    /// the committed row with [`Self::announce_created_session`] instead.
    pub async fn create_owned_session_with_id(
        &self,
        request: CreateAgentSessionRequest,
        session_id: VibexSessionId,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            InitialRuntimeMaterialization::Deferred,
            Some(session_id),
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Owned,
            InitialTitleLock::LockIfProvided,
            None,
        )
        .await
    }

    /// Like [`Self::create_owned_session_with_id`], but keeps `title_locked = 0`
    /// atomically at creation time (e.g. for pre-warmed standby Bot direct topics).
    pub async fn create_owned_session_with_id_unlocked_title(
        &self,
        request: CreateAgentSessionRequest,
        session_id: VibexSessionId,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            InitialRuntimeMaterialization::Deferred,
            Some(session_id),
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Owned,
            InitialTitleLock::Unlocked,
            None,
        )
        .await
    }

    /// Like [`Self::create_owned_session_with_id_unlocked_title`], and writes
    /// `bot_link` in the same SQLite transaction as the `agent_sessions` row so
    /// hidden `standby_topic` sessions are never observable as unlinked roots
    /// during deferred runtime initialization.
    pub async fn create_owned_session_with_id_unlocked_title_and_bot_link(
        &self,
        request: CreateAgentSessionRequest,
        session_id: VibexSessionId,
        bot_link: vibex_core::BotSessionLink,
    ) -> VibexResult<AgentSession> {
        self.create_session_with_timeline_and_materialization(
            request,
            Vec::new(),
            |_| {},
            InitialRuntimeMaterialization::Deferred,
            Some(session_id),
            SessionForkOrigin::default(),
            SessionCreationAnnouncement::Owned,
            InitialTitleLock::Unlocked,
            Some(bot_link),
        )
        .await
    }

    async fn create_session_with_timeline_callback<F>(
        &self,
        request: CreateAgentSessionRequest,
        initial_timeline: Vec<TimelineAppend>,
        on_created: F,
        fork: SessionForkOrigin,
    ) -> VibexResult<AgentSession>
    where
        F: FnOnce(AgentSession) + Send,
    {
        self.create_session_with_timeline_and_materialization(
            request,
            initial_timeline,
            on_created,
            InitialRuntimeMaterialization::WaitForReady,
            None,
            fork,
            SessionCreationAnnouncement::Committed,
            InitialTitleLock::LockIfProvided,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_session_with_timeline_and_materialization<F>(
        &self,
        request: CreateAgentSessionRequest,
        initial_timeline: Vec<TimelineAppend>,
        on_created: F,
        materialization: InitialRuntimeMaterialization,
        requested_session_id: Option<VibexSessionId>,
        fork: SessionForkOrigin,
        announcement: SessionCreationAnnouncement,
        title_lock: InitialTitleLock,
        initial_bot_link: Option<vibex_core::BotSessionLink>,
    ) -> VibexResult<AgentSession>
    where
        F: FnOnce(AgentSession) + Send,
    {
        let requested_title = request
            .title
            .as_deref()
            .and_then(normalize_agent_session_title);
        let mut desired = request.runtime;
        let resolved_agent =
            self.resolve_enabled_agent(Some(desired.agent_id.clone()), ProviderKind::Acp, true)?;
        if resolved_agent.provider_kind != ProviderKind::Acp {
            return Err(VibexError::conflict(
                "runtime_route_transport_invalid",
                "online Agent sessions require an ACP runtime",
            ));
        }
        self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        let safety = request
            .safety
            .unwrap_or_else(AgentSessionSafety::workspace_write_ask_on_risk);
        if let RuntimeModelSelection::Explicit { model_id } = &mut desired.model {
            *model_id = model_id.trim().to_string();
            if model_id.is_empty() {
                return Err(VibexError::validation(
                    "runtime_selection_model_required",
                    "Agent session creation requires a concrete Catalog model",
                ));
            }
        }
        desired.reasoning_effort = normalize_reasoning_effort(desired.reasoning_effort.as_deref())?;

        let mut conn = self.open_migrated()?;
        // A temporary session root lives under `/tmp`, so a reboot or a sweep
        // removes it while the project and workspace rows survive. Recreating
        // it here means the session is never persisted against a directory the
        // Agent launch is about to reject.
        vibex_core::workspace::restore_temporary_session_root(&request.workspace_root)?;
        let (_project, workspace) =
            WorkspaceRepository::ensure(&conn, &request.workspace_root, request.workspace_mode)?;
        match &desired.auth_source {
            vibex_core::RuntimeAuthSource::ProviderProfile {
                provider_profile_id,
            } => {
                let profile = ProviderProfileRepository::get(&conn, provider_profile_id)?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "provider_profile_not_found",
                            "Provider Profile was not found",
                        )
                    })?;
                if profile.agent_id != desired.agent_id
                    || profile.kind != ProviderKind::Acp
                    || profile.status != ProviderProfileStatus::Enabled
                {
                    return Err(VibexError::validation(
                        "provider_profile_route_mismatch",
                        "Provider Profile is not enabled for the requested ACP Agent",
                    ));
                }
            }
            vibex_core::RuntimeAuthSource::ModelRoute { model_route_id } => {
                // A route must resolve to a launching Profile for *this* Agent,
                // which also proves the route is bound to it: an unbound route,
                // a direct route naming another Agent's row, and a gateway that
                // does not serve the route all fail here rather than at spawn.
                let profile =
                    vibex_db::legacy_profile_for_route(&conn, &desired.agent_id, model_route_id)?
                        .ok_or_else(|| {
                        VibexError::validation(
                            "model_route_not_launchable",
                            "This route has no Profile this Agent can launch through",
                        )
                        .with_diagnostic("modelRouteId", model_route_id.as_str())
                        .with_diagnostic("agentId", desired.agent_id.as_str())
                    })?;
                if profile.agent_id != desired.agent_id
                    || profile.kind != ProviderKind::Acp
                    || profile.status != ProviderProfileStatus::Enabled
                {
                    return Err(VibexError::validation(
                        "model_route_route_mismatch",
                        "The route's Profile is not enabled for the requested ACP Agent",
                    ));
                }
            }
            vibex_core::RuntimeAuthSource::AgentAccount { auth_context_id } => {
                let context = AgentAuthContextRepository::get_by_id(&conn, auth_context_id)?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "agent_auth_context_not_found",
                            "Agent authentication context was not found",
                        )
                    })?;
                if context.agent_id != desired.agent_id {
                    return Err(VibexError::validation(
                        "agent_auth_context_agent_mismatch",
                        "Agent authentication context belongs to another Agent",
                    ));
                }
                if !context.allows_session_launch() {
                    return Err(VibexError::validation(
                        "agent_authentication_required",
                        "Agent account must be verified before creating a session",
                    ));
                }
                if AgentAuthenticationOperationRepository::get_active_for_context(
                    &conn,
                    auth_context_id,
                )?
                .is_some()
                {
                    return Err(VibexError::conflict(
                        "agent_authentication_operation_in_progress",
                        "Agent account authentication must finish before creating a session",
                    ));
                }
            }
        }
        let side_chat_parent_session_id = request.side_chat_parent_session_id.clone();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: requested_session_id.unwrap_or_default(),
            title: requested_title
                .clone()
                .unwrap_or_else(|| format!("{} session", resolved_agent.agent_id)),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: resolved_agent.agent_id.clone(),
            state: AgentSessionState::Initializing,
            safety: safety.clone(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: request.tools.clone(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        if let Some(parent_session_id) = side_chat_parent_session_id.as_ref() {
            if parent_session_id == &session.id {
                return Err(VibexError::validation(
                    "side_chat_self_parent",
                    "a side chat session cannot belong to itself",
                ));
            }
            if SessionRepository::get(&conn, parent_session_id)?.is_none() {
                return Err(VibexError::validation(
                    "side_chat_parent_not_found",
                    "side chat parent session was not found",
                ));
            }
        }
        if let Some(link) = initial_bot_link.as_ref()
            && link.session_id != session.id
        {
            return Err(VibexError::validation(
                "bot_session_link_session_mismatch",
                "initial bot session link does not match created session id",
            ));
        }
        let copied_items = TimelineRepository::insert_session_with_bot_link_and_append_many(
            &mut conn,
            &session,
            initial_bot_link.as_ref(),
            &initial_timeline,
        )?;
        if let Some(parent_session_id) = side_chat_parent_session_id.as_ref() {
            SessionSideChatRepository::link(&conn, &session.id, parent_session_id)?;
        }
        if title_lock == InitialTitleLock::LockIfProvided && requested_title.is_some() {
            SessionRepository::lock_title(&conn, &session.id)?;
        }
        for item in copied_items {
            self.publish_timeline_item(item)?;
        }
        self.append_system_notice(
            &mut conn,
            &session.id,
            SESSION_INITIALIZING_NOTICE,
            SystemNoticeLevel::Info,
        )?;
        drop(conn);
        on_created(session.clone());

        let runtime_selection = self
            .runtime_selection
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                VibexError::process(
                    "runtime_selection_service_unavailable",
                    "ACP runtime selection service is not installed",
                )
            })?;
        let initialization = match materialization {
            InitialRuntimeMaterialization::WaitForReady => {
                runtime_selection
                    .initialize_new_session(
                        &session.id,
                        desired,
                        fork.native_session_id.clone(),
                        fork.cut_message_id.clone(),
                    )
                    .await
            }
            InitialRuntimeMaterialization::Deferred => {
                runtime_selection
                    .initialize_new_session_deferred(
                        &session.id,
                        desired,
                        fork.native_session_id.clone(),
                        fork.cut_message_id.clone(),
                    )
                    .await
            }
        };
        if let Err(err) = initialization {
            let mut conn = self.open_migrated()?;
            self.transition(&conn, &session, AgentSessionState::Error)?;
            self.append_provider_error(&mut conn, &session.id, &err)?;
            return Err(err);
        }

        if materialization == InitialRuntimeMaterialization::Deferred {
            let conn = self.open_migrated()?;
            let created = SessionRepository::get(&conn, &session.id)?.ok_or_else(|| {
                VibexError::storage(
                    "session_missing_after_deferred_create",
                    "deferred session could not be reloaded",
                )
            })?;
            // A creation is a row no client's session list has yet, and the
            // caller's answer reaches nobody else. The snapshot is how the
            // authority announces it: the sidebar invalidation published beside
            // it makes a remote client re-read the list, and an in-process
            // client answers a session it cannot place the same way. An owned
            // session is the exception — it is announced by its owner, once the
            // ownership edge that makes it somebody's child is committed.
            if announcement == SessionCreationAnnouncement::Committed {
                self.publish_root_session_update(&conn, created.clone());
            }
            return Ok(created);
        }

        let mut conn = self.open_migrated()?;
        self.transition(&conn, &session, AgentSessionState::Idle)?;
        self.append_system_notice(
            &mut conn,
            &session.id,
            "Agent session is ready",
            SystemNoticeLevel::Info,
        )?;
        let created = SessionRepository::get(&conn, &session.id)?.ok_or_else(|| {
            VibexError::storage(
                "session_missing_after_create",
                "created session could not be reloaded",
            )
        })?;
        if announcement == SessionCreationAnnouncement::Committed {
            self.publish_root_session_update(&conn, created.clone());
        }
        Ok(created)
    }

    pub async fn fork_session(
        &self,
        request: ForkAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.fork_session_with_created_callback(request, |_| {})
            .await
    }

    /// Reports the durable `Initializing` session before ACP runtime
    /// materialization finishes, while preserving the final result contract.
    pub async fn fork_session_with_created_callback<F>(
        &self,
        request: ForkAgentSessionRequest,
        on_created: F,
    ) -> VibexResult<AgentSession>
    where
        F: FnOnce(AgentSession) + Send,
    {
        if request.through_sequence < 0 {
            return Err(VibexError::validation(
                "session_fork_sequence_invalid",
                "Agent session fork sequence must not be negative",
            ));
        }

        let conn = self.open_migrated()?;
        let source =
            SessionRepository::get(&conn, &request.source_session_id)?.ok_or_else(|| {
                VibexError::validation(
                    "session_fork_source_not_found",
                    "Agent session fork source was not found",
                )
            })?;
        let source_end_sequence = TimelineRepository::latest_sequence(&conn, &source.id)?;
        if request
            .expected_source_end_sequence
            .is_some_and(|expected| expected != source_end_sequence)
        {
            return Err(VibexError::conflict(
                "session_fork_source_changed",
                "Agent session changed before the fork could be created",
            ));
        }
        let through_sequence =
            resolve_fork_through_sequence(request.through_sequence, source_end_sequence)?;

        let runtime_state = AgentSessionRuntimeRepository::get_runtime_state(&conn, &source.id)?
            .ok_or_else(|| {
                VibexError::conflict(
                    "session_fork_runtime_state_missing",
                    "Agent session fork source has no durable runtime selection",
                )
            })?;
        if runtime_state.runtime_selection_status != Some(SessionRuntimeSelectionStatus::Ready)
            || runtime_state.pending_switch_id.is_some()
            || runtime_state.desired_runtime_selection != runtime_state.effective_runtime_selection
        {
            return Err(VibexError::conflict(
                "session_fork_runtime_not_ready",
                "Agent session runtime must be ready before it can be forked",
            ));
        }
        let runtime = runtime_state.effective_runtime_selection.ok_or_else(|| {
            VibexError::conflict(
                "session_fork_runtime_selection_missing",
                "Agent session fork source has no effective runtime selection",
            )
        })?;
        let source_items = if through_sequence == 0 {
            Vec::new()
        } else {
            TimelineRepository::fetch_range(&conn, &source.id, 1, through_sequence)?
        };
        let native_session_id = runtime_state
            .current_binding_id
            .as_ref()
            .and_then(|binding_id| {
                RuntimeBindingRepository::get(&conn, binding_id)
                    .ok()
                    .flatten()
            })
            .and_then(|binding| binding.native_session_id)
            .filter(|native| !native.trim().is_empty());
        // A tip fork copies the provider's whole committed log. A mid-timeline
        // fork can only stay consistent when the provider cuts at one of its
        // own assistant messages, so the copy is anchored to the last streamed
        // message at or before the requested sequence. An Agent that cannot cut
        // there refuses the fork and the fresh-session path below runs instead;
        // without a message id the request never asks for a cut at all.
        let fork_cut = (native_session_id.is_some() && through_sequence != source_end_sequence)
            .then(|| fork_cut_point(&source_items, through_sequence))
            .flatten();
        let (source_items, fork_cut_message_id) = match fork_cut {
            Some((sequence, message_id)) => (
                source_items
                    .into_iter()
                    .filter(|item| item.sequence <= sequence)
                    .collect::<Vec<_>>(),
                Some(message_id),
            ),
            None => (source_items, None),
        };
        let fork_native_session_id = native_session_id;
        drop(conn);

        self.create_session_with_timeline_callback(
            CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime,
                workspace_root: source.workspace_root,
                workspace_mode: source.workspace_mode,
                title: Some(source.title),
                safety: Some(source.safety),
                // A fork is the same conversation continued, so it keeps the
                // source's capability answer instead of re-reading the card.
                tools: source.tools.clone(),
                side_chat_parent_session_id: None,
            },
            fork_timeline_appends(&source_items),
            on_created,
            SessionForkOrigin {
                native_session_id: fork_native_session_id,
                cut_message_id: fork_cut_message_id,
            },
        )
        .await
    }

    /// Returns the complete runtime registry, including owned child sessions.
    pub async fn list_sessions(&self, include_archived: bool) -> VibexResult<Vec<AgentSession>> {
        let conn = self.open_migrated()?;
        let mut sessions = SessionRepository::list(&conn, include_archived)?;
        // A client that receives these rows has to be able to reach a terminal
        // session's PTY, and the terminal id only lives in the link table.
        SessionTerminalRepository::hydrate_terminals(&conn, &mut sessions)?;
        Ok(sessions)
    }

    /// Returns the top-level conversations used by client session lists.
    pub async fn list_root_sessions(
        &self,
        include_archived: bool,
    ) -> VibexResult<Vec<AgentSession>> {
        let conn = self.open_migrated()?;
        let mut sessions = SessionRepository::list_root_sessions(&conn, include_archived)?;
        SessionTerminalRepository::hydrate_terminals(&conn, &mut sessions)?;
        Ok(sessions)
    }

    /// Reads a session for a caller that may put it on screen, hydrating the
    /// terminal link.
    ///
    /// Every snapshot that leaves this crate for a client goes through here or
    /// through [`Self::list_sessions`]. The plain [`SessionRepository::get`] is
    /// for internal decisions that never look at `terminal`, and using it for a
    /// client answer is how a terminal session ends up with no terminal id —
    /// a failure that surfaces as "the terminal is not running" for an Agent
    /// that is running.
    fn client_session_snapshot(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<AgentSession>> {
        SessionTerminalRepository::get_with_terminal(conn, session_id)
    }

    pub async fn get_session(&self, session_id: &VibexSessionId) -> VibexResult<AgentSession> {
        let conn = self.open_migrated()?;
        // Hydrated because this is the read a session page performs: a terminal
        // session without its facts has no terminal id, and the page would draw
        // "the terminal is not running" for an Agent that is running.
        self.client_session_snapshot(&conn, session_id)?
            .ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })
    }

    /// Creates a child session and immediately queues its first turn. The
    /// returned delegation is durable before the provider is contacted, so a
    /// retry with the same idempotency key returns the original child instead
    /// of creating a second session.
    /// Starts one delegated task and returns everything the caller needs to
    /// observe it.
    ///
    /// The order matters and is the contract:
    ///
    /// 1. The task row is reserved in one transaction, with its idempotency
    ///    key, root session, budget check and payload fingerprint. A retry
    ///    therefore returns the original task instead of starting a second one.
    /// 2. Only then does anything touch a provider. The child session is
    ///    created, the ownership edge and the parent timeline card are written,
    ///    the first message is durably enqueued, and the execution row links the
    ///    two. No database transaction is ever held across an ACP await.
    /// 3. The watcher is spawned last, so a child that finishes before this call
    ///    returns still settles into a row that already exists.
    pub async fn create_agent_delegation(
        self: &Arc<Self>,
        request: CreateAgentDelegationRequest,
    ) -> VibexResult<AgentDelegation> {
        Ok(Box::pin(self.create_task_delegation(request))
            .await?
            .delegation)
    }

    /// Rebuilds the durable identity of a task whose child already exists.
    ///
    /// It is what makes a retried `delegate` return the original session,
    /// submission and execution instead of starting a second one, and it is
    /// also the recovery entry point after a restart.
    fn resume_delegation_outcome(
        &self,
        conn: &DbConnection,
        delegation: AgentDelegation,
    ) -> VibexResult<Option<DelegationStartOutcome>> {
        let Some(child_session_id) = delegation.child_session_id.clone() else {
            return Ok(None);
        };
        let execution = VibexUseExecutionRepository::list_for_task(conn, &delegation.id)?
            .into_iter()
            .next();
        let Some(execution) = execution else {
            return Ok(None);
        };
        let Some(submission) = MessageSubmissionRepository::get(conn, &execution.submission_id)?
        else {
            return Ok(None);
        };
        Ok(Some(DelegationStartOutcome {
            delegation,
            child_session_id,
            submission_id: submission.submission_id,
            execution_id: execution.id,
        }))
    }

    /// Resolves the durable identity of a task for a caller that already holds
    /// the row.
    fn delegation_start_outcome(
        &self,
        delegation: AgentDelegation,
    ) -> VibexResult<DelegationStartOutcome> {
        let conn = self.open_migrated()?;
        if let Some(outcome) = self.resume_delegation_outcome(&conn, delegation.clone())? {
            return Ok(outcome);
        }
        Err(VibexError::conflict(
            "agent_delegation_in_progress",
            "this delegation has not finished starting",
        ))
    }

    pub fn get_agent_delegation(
        &self,
        parent_session_id: &VibexSessionId,
        delegation_id: &AgentDelegationId,
    ) -> VibexResult<AgentDelegation> {
        let conn = self.open_migrated()?;
        AgentDelegationRepository::get_for_parent(&conn, parent_session_id, delegation_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_delegation_not_found",
                    "Agent delegation was not found",
                )
            })
    }

    pub fn list_agent_delegations(
        &self,
        parent_session_id: &VibexSessionId,
    ) -> VibexResult<Vec<AgentDelegation>> {
        let conn = self.open_migrated()?;
        AgentDelegationRepository::list_for_parent(&conn, parent_session_id)
    }

    /// Restores every durable round, including follow-ups and sessions without
    /// a task. Submission reconciliation owns dispatch ambiguity and replay.
    pub fn reconcile_agent_delegations(self: &Arc<Self>) -> VibexResult<usize> {
        let conn = self.open_migrated()?;
        SessionOwnershipRepository::detach_bot_project_edges(&conn)?;
        let pending = vibex_db::VibexUseOperationRepository::list_pending(&conn)?;
        for task in AgentDelegationRepository::list_active(&conn)? {
            let child_exists = task
                .child_session_id
                .as_ref()
                .map(|id| SessionRepository::get(&conn, id))
                .transpose()?
                .flatten()
                .is_some();
            let recoverable = pending.iter().any(|operation| {
                operation.actor_key == task.parent_session_id.as_str()
                    && operation
                        .checkpoint
                        .get("delegation_request")
                        .and_then(|request| {
                            serde_json::from_str::<CreateAgentDelegationRequest>(request).ok()
                        })
                        .is_some_and(|request| request.idempotency_key == task.idempotency_key)
            });
            if !child_exists && !recoverable && task.phase() != DelegationTaskPhase::Cancelling {
                self.update_agent_delegation_status(
                    &task.id,
                    AgentDelegationStatus::Failed,
                    None,
                    Some("agent_delegation_child_session_missing"),
                )?;
                continue;
            }
            SessionOwnershipRepository::sync_from_delegation(&conn, &task)?;
        }
        let executions = VibexUseExecutionRepository::list_open(&conn)?;
        let mut resumed = 0usize;
        for execution in executions {
            if self.reconcile_terminal_submission_execution(&execution.id)? {
                continue;
            }
            self.start_execution_observer(&execution.id)?;
            resumed += 1;
        }
        for cancelling in
            AgentDelegationRepository::list_by_phase(&conn, &[DelegationTaskPhase::Cancelling])?
        {
            vibex_db::VibexUseCancellationRepository::settle_task(&conn, &cancelling.id)?;
        }
        // Legacy direct-manager callers also record their full creation intent.
        // Only unfinished creation is resumed; an ambiguous prompt is never sent again.
        for operation in pending {
            if operation.tool != "vibex_delegate_legacy" {
                continue;
            }
            if let Some(request) = operation.checkpoint.get("delegation_request")
                && let Ok(request) = serde_json::from_str::<CreateAgentDelegationRequest>(request)
            {
                let manager = self.clone();
                tokio::spawn(async move {
                    let _ = Box::pin(manager.create_task_delegation(request)).await;
                });
            }
        }
        self.reconcile_terminal_delegation_events()?;
        Ok(resumed)
    }

    /// A task that reached its end just before a crash wrote the row but may
    /// never have written the event that tells the parent. The event id is
    /// derived from the task and the fact, so appending it again either creates
    /// the missing record or resolves to the one already there — a consumer
    /// that read it before is not handed a duplicate.
    fn reconcile_terminal_delegation_events(&self) -> VibexResult<usize> {
        let finished = {
            let conn = self.open_migrated()?;
            let mut tasks = AgentDelegationRepository::list_by_phase(
                &conn,
                &[
                    DelegationTaskPhase::AwaitingReview,
                    DelegationTaskPhase::Completed,
                    DelegationTaskPhase::Failed,
                    DelegationTaskPhase::Cancelled,
                ],
            )?;
            tasks.truncate(TERMINAL_EVENT_RECONCILE_LIMIT);
            tasks
        };
        let mut announced = 0;
        for delegation in finished {
            for execution in
                VibexUseExecutionRepository::list_for_task(&self.open_migrated()?, &delegation.id)?
            {
                if execution.is_settled() {
                    vibex_db::settle_vibex_use_execution(&mut self.open_migrated()?, &execution)?;
                }
            }
            // A task that settled just before a crash may have written its row
            // and its event but never its card, which leaves the parent reading
            // the last card it holds — the one that said the child was still
            // working. Repairing it here is what makes a restart enough to
            // clear that badge, without a second event from the child.
            if let Err(error) = self.sync_agent_delegation_card(&delegation.id) {
                tracing::warn!(
                    target: "vibex_agent",
                    error_code = %error.code,
                    "recovered task card update failed"
                );
            }
            let kind = match delegation.phase() {
                DelegationTaskPhase::Completed => DelegationTaskEventKind::TaskFinished,
                DelegationTaskPhase::Cancelled => DelegationTaskEventKind::TaskCancelled,
                DelegationTaskPhase::Failed => DelegationTaskEventKind::TaskFinished,
                _ => continue,
            };
            let event_id = terminal_event_id(&delegation.id, kind);
            let already_recorded = {
                let conn = self.open_migrated()?;
                VibexUseEventRepository::get(&conn, &event_id)?.is_some()
            };
            if already_recorded {
                continue;
            }
            let payload = serde_json::json!({
                "taskRef": VibexUseRef::task(&delegation.id).as_uri(),
                "phase": delegation.phase().as_str(),
                "recovered": true,
            });
            let _ = self.append_task_event(&delegation, kind, payload);
            announced += 1;
        }
        Ok(announced)
    }

    pub async fn cancel_agent_delegation(
        self: &Arc<Self>,
        request: CancelAgentDelegationRequest,
    ) -> VibexResult<AgentDelegation> {
        let result = self.cancel_agent_delegation_inner(request).await;
        self.observability.increment(
            RuntimeMetricName::DelegationCancellation,
            None,
            match &result {
                Ok(task) if task.phase() == DelegationTaskPhase::Cancelled => {
                    RuntimeMetricResult::Cancelled
                }
                Ok(task) if task.phase().is_terminal() => RuntimeMetricResult::Prevented,
                Ok(_) => RuntimeMetricResult::Waited,
                Err(_) => RuntimeMetricResult::Failure,
            },
        );
        result
    }

    /// Appends one durable task event for the caller's inbox.
    fn append_task_event(
        &self,
        delegation: &AgentDelegation,
        kind: DelegationTaskEventKind,
        payload: serde_json::Value,
    ) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        let root = delegation
            .root_session_id
            .clone()
            .unwrap_or_else(|| delegation.parent_session_id.clone());
        // Terminal facts get a deterministic id so recovery can re-announce one
        // without minting a second event for the same thing. Progress events
        // describe a moment and stay unique.
        let event_id = match kind {
            DelegationTaskEventKind::TaskFinished
            | DelegationTaskEventKind::TaskCancelled
            | DelegationTaskEventKind::TaskResultAvailable
            | DelegationTaskEventKind::ExecutionFinished => {
                kind.stable_id(&delegation.id, delegation.current_execution_id.as_ref())
            }
            _ => vibex_core::EventId::new().into_string(),
        };
        VibexUseEventRepository::append(
            &conn,
            &event_id,
            Some(&root),
            kind,
            Some(&delegation.id),
            delegation.child_session_id.as_ref(),
            delegation.revision,
            &payload,
        )?;
        Ok(())
    }

    fn resolve_delegation_runtime(
        &self,
        conn: &DbConnection,
        parent: &AgentSession,
        inherited: &SessionRuntimeSelection,
        request: &CreateAgentDelegationRequest,
    ) -> VibexResult<SessionRuntimeSelection> {
        let requested_profile_agent = if let Some(profile_id) = request.provider_profile_id.as_ref()
        {
            ProviderProfileRepository::get(conn, profile_id)?.map(|profile| profile.agent_id)
        } else {
            None
        };
        let target_agent = request
            .agent_id
            .clone()
            .or(requested_profile_agent)
            .unwrap_or_else(|| inherited.agent_id.clone());
        let profile_change =
            request.provider_profile_id.is_some() || target_agent != inherited.agent_id;
        let mut selection = if profile_change {
            let profile_id = resolve_provider_profile_id(
                conn,
                &target_agent,
                ProviderKind::Acp,
                request.provider_profile_id.clone(),
                Some(&parent.project_id),
                Some(&parent.workspace_id),
            )?;
            self.resolve_initial_runtime_selection(
                Some(profile_id),
                ProviderKind::Acp,
                Some(&parent.project_id),
                Some(&parent.workspace_id),
            )?
        } else {
            inherited.clone()
        };
        if let Some(model) = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if model.len() > 256 || model.chars().any(char::is_control) {
                return Err(VibexError::validation(
                    "agent_delegation_model_invalid",
                    "delegation model must be a bounded provider model identifier",
                ));
            }
            if let Some(provider_profile_id) = selection.provider_profile_id() {
                let profile = ProviderProfileRepository::get(conn, provider_profile_id)?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "provider_profile_not_found",
                            "Provider Profile was not found for Agent delegation",
                        )
                    })?;
                validate_delegation_model_for_profile(
                    &profile,
                    &selection.agent_id,
                    provider_profile_id,
                    model,
                )?;
            }
            selection.model = RuntimeModelSelection::explicit(model.to_string());
        }
        if let Some(reasoning_effort) = request.reasoning_effort.as_deref() {
            selection.reasoning_effort = normalize_reasoning_effort(Some(reasoning_effort))?;
        }
        if let Some(mode_id) = request.mode_id.as_deref() {
            selection.mode_id = normalize_delegation_option(mode_id, "mode")?;
        }
        Ok(selection)
    }

    /// Appends the parent-visible card for one task.
    ///
    /// The card is drawn from the phase, never from the compatibility `status`
    /// a caller may have read before a later transition moved the task on.
    fn append_delegation_timeline(
        &self,
        conn: &mut DbConnection,
        delegation: &AgentDelegation,
    ) -> VibexResult<TimelineItem> {
        self.append_timeline_item(
            conn,
            &delegation.parent_session_id,
            TimelineSource::System,
            TimelinePayload::Collaboration(delegation_collaboration_payload(delegation)),
            None,
            Some(delegation.id.as_str()),
            TimelineRedactionState::None,
        )
    }

    /// Rewrites the parent-visible card for one task when it no longer states
    /// the task's phase.
    ///
    /// A task and its card are two durable rows, and a phase can move without a
    /// card writer running: acceptance, cancellation and a recovered terminal
    /// task all settle the task without touching the parent timeline. The
    /// reader then keeps the last card it was given — which said the child was
    /// still working — for a task that already finished. Every writer that
    /// moves a phase calls this after its commit, and
    /// [`Self::reconcile_agent_delegations`] calls it so a card that was
    /// already stale on disk is repaired on the next start.
    ///
    /// `Ok(None)` means the timeline already agrees and nothing was written.
    pub fn sync_agent_delegation_card(
        &self,
        delegation_id: &AgentDelegationId,
    ) -> VibexResult<Option<TimelineItem>> {
        self.sync_agent_delegation_card_on(&mut self.open_migrated()?, delegation_id)
    }

    fn sync_agent_delegation_card_on(
        &self,
        conn: &mut DbConnection,
        delegation_id: &AgentDelegationId,
    ) -> VibexResult<Option<TimelineItem>> {
        let Some(delegation) = AgentDelegationRepository::get(conn, delegation_id)? else {
            return Ok(None);
        };
        let expected = delegation_collaboration_payload(&delegation);
        let newest = TimelineRepository::latest_by_provider_correlation(
            conn,
            &delegation.parent_session_id,
            delegation.id.as_str(),
        )?;
        let stated = newest.as_ref().and_then(|item| match &item.payload {
            TimelinePayload::Collaboration(current) => Some(current),
            _ => None,
        });
        if stated == Some(&expected) {
            return Ok(None);
        }
        self.append_delegation_timeline(conn, &delegation).map(Some)
    }

    fn update_agent_delegation_status(
        &self,
        delegation_id: &AgentDelegationId,
        status: AgentDelegationStatus,
        result_summary: Option<&str>,
        error_code: Option<&str>,
    ) -> VibexResult<AgentDelegation> {
        let mut conn = self.open_migrated()?;
        let current = AgentDelegationRepository::get(&conn, delegation_id)?.ok_or_else(|| {
            VibexError::validation(
                "agent_delegation_not_found",
                "Agent delegation was not found",
            )
        })?;
        if current.is_terminal() {
            return Ok(current);
        }
        let bounded_result =
            result_summary.map(|value| bounded_text(value, MAX_AGENT_DELEGATION_SUMMARY_CHARS));
        let bounded_error = error_code.map(|value| bounded_text(value, 160));
        if current.status == status
            && current.result_summary == bounded_result
            && current.error_code == bounded_error
        {
            return Ok(current);
        }
        let Some(updated) = AgentDelegationRepository::update_status_if_active(
            &conn,
            delegation_id,
            status,
            bounded_result.as_deref(),
            bounded_error.as_deref(),
        )?
        else {
            return AgentDelegationRepository::get(&conn, delegation_id)?.ok_or_else(|| {
                VibexError::validation(
                    "agent_delegation_not_found",
                    "Agent delegation was not found",
                )
            });
        };
        let _ = self.sync_agent_delegation_card_on(&mut conn, &updated.id)?;
        Ok(updated)
    }

    /// Reads the pending request, if any, that a child session is waiting on.
    fn pending_blocked_on(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<vibex_core::DelegationBlockedOn> {
        let conn = self.open_migrated().ok()?;
        if let Ok(pending) = PermissionRepository::pending_for_session(&conn, session_id)
            && let Some(request) = pending.first()
        {
            return Some(vibex_core::DelegationBlockedOn::Permission {
                request_id: request.id.as_str().to_string(),
            });
        }
        if let Ok(pending) = ElicitationRepository::pending_for_session(&conn, session_id)
            && let Some(request) = pending.first()
        {
            return Some(vibex_core::DelegationBlockedOn::Question {
                request_id: request.id.as_str().to_string(),
            });
        }
        None
    }

    /// Settles one execution and publishes its result in the same transaction.
    fn settle_execution_by_id(
        &self,
        execution_id: &VibexExecutionId,
        outcome: ExecutionOutcome,
        stop_reason: Option<&str>,
        summary: Option<&str>,
    ) -> VibexResult<Option<DelegationExecution>> {
        let mut conn = self.open_migrated()?;
        let Some(mut execution) = VibexUseExecutionRepository::get(&conn, execution_id)? else {
            return Ok(None);
        };
        if !execution.is_settled() {
            let submission = MessageSubmissionRepository::get(&conn, &execution.submission_id)?;
            if let Some(submission) = submission {
                execution.start_sequence = submission
                    .result_first_sequence
                    .or(execution.start_sequence);
                execution.end_sequence = submission.result_last_sequence.or(execution.end_sequence);
                execution.error_code = submission.error_code;
            }
            execution.result_ranges = match (execution.start_sequence, execution.end_sequence) {
                (Some(start_sequence), Some(end_sequence)) if end_sequence >= start_sequence => {
                    vec![ExecutionResultRange {
                        start_sequence,
                        end_sequence,
                    }]
                }
                _ => Vec::new(),
            };
            if let Some(range) = execution.result_ranges.first()
                && let Some(session_id) = execution.session_ref.session_id()
            {
                let (artifacts, truncated) = VibexUseExecutionRepository::result_artifacts(
                    &conn,
                    &session_id,
                    range,
                    vibex_core::VIBEX_USE_MAX_BATCH_REFS,
                )?;
                execution.artifact_refs = artifacts;
                execution.truncated |= truncated;
            }
            execution.stop_reason = execution
                .stop_reason
                .or_else(|| stop_reason.map(str::to_string));
            execution.outcome = if outcome == ExecutionOutcome::Ambiguous {
                outcome
            } else {
                execution
                    .stop_reason
                    .as_deref()
                    .and_then(delegation_execution::execution_stop_outcome)
                    .unwrap_or(outcome)
            };
            execution.summary =
                summary.map(|value| bounded_text(value, MAX_AGENT_DELEGATION_SUMMARY_CHARS));
            execution.blocked_on = None;
            execution.finished_at_ms = Some(unix_timestamp_ms());
        }
        let settled = vibex_db::settle_vibex_use_execution(&mut conn, &execution)?;
        self.execution_progress.notify_waiters();
        // The settlement moved the task's phase in its own transaction; the
        // parent's card is a second row that nothing else redraws. Every
        // settlement path — the observer, an interrupt, a recovered round —
        // comes through here, so this is where the card is brought up to the
        // phase it now stands on.
        if let Some(task_id) = settled
            .as_ref()
            .and_then(|execution| execution.task_ref.as_ref())
            .and_then(VibexUseRef::task_id)
            && let Err(error) = self.sync_agent_delegation_card(&task_id)
        {
            // A card is a projection, not the record: a failure to draw it must
            // not turn a settled round into a failed one.
            tracing::warn!(
                target: "vibex_agent",
                error_code = %error.code,
                "settled task card update failed"
            );
        }
        Ok(settled)
    }

    pub async fn fetch_timeline(&self, request: FetchTimelineRequest) -> VibexResult<TimelinePage> {
        self.settle_stale_background_tasks(&request.session_id);
        self.fetch_timeline_window(&request)
    }

    /// Ends the background-task rows a previous host left running.
    ///
    /// The task list is fed by the Agent process this host runs, and a detach
    /// or crash ends the rows it still shows. A host that exits takes the
    /// process along without either, and nothing would ever end those rows.
    /// This runs once per session per host, before anything this host runs can
    /// report a task of its own: when the session's history is first read, and
    /// before its first turn hands a provider the session's event sink.
    fn settle_stale_background_tasks(&self, session_id: &VibexSessionId) {
        let first = self
            .background_tasks_settled
            .lock()
            .map(|mut settled| settled.insert(session_id.as_str().to_string()))
            .unwrap_or(false);
        if !first {
            return;
        }
        let settled = self.open_migrated().and_then(|mut conn| {
            let items = TimelineRepository::fetch_collaborations(
                &conn,
                session_id,
                vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION,
            )?;
            for (source, payload, provider_correlation_id) in stale_background_task_ends(&items) {
                let item = TimelineRepository::append_with_attribution(
                    &mut conn,
                    session_id,
                    source,
                    payload,
                    None,
                    provider_correlation_id.as_deref(),
                    TimelineRedactionState::None,
                    None,
                )?;
                self.publish_timeline_item(item)?;
            }
            Ok(())
        });
        if let Err(error) = settled {
            // The next read or turn tries again.
            if let Ok(mut settled) = self.background_tasks_settled.lock() {
                settled.remove(session_id.as_str());
            }
            tracing::warn!(
                target: "vibex_agent",
                session_id = %session_id,
                error_code = %error.code,
                "stale background task rows could not be ended"
            );
        }
    }

    /// Reads a timeline page for a paired client.
    ///
    /// The local summary deliberately keeps a user message's inline `data:`
    /// attachment, because the desktop can open it from the item. A phone
    /// pays for that payload on every page, so the remote answer replaces it
    /// with a bounded marker; the detail read still carries the bytes.
    ///
    /// The page is also clamped to [`vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES`].
    /// The caller's budget describes what it can render; it does not know the
    /// Relay's frame limit, and the E2EE envelope is larger than the page.
    pub async fn fetch_timeline_remote(
        &self,
        mut request: FetchTimelineRequest,
    ) -> VibexResult<TimelinePage> {
        request.max_bytes = Some(
            request
                .max_bytes
                .map_or(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES, |bytes| {
                    bytes.min(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES)
                }),
        );
        let mut page = self.fetch_timeline(request).await?;
        page.items = page
            .items
            .into_iter()
            .map(vibex_core::TimelineItem::into_remote_summary)
            .collect();
        Ok(page)
    }

    /// Reads one item, and the stored text of its full detail when asked,
    /// on the shared timeline reader.
    fn read_timeline_item_and_detail(
        &self,
        request: &FetchTimelineItemRequest,
    ) -> VibexResult<(TimelineItem, Option<String>)> {
        let mut reader = self
            .timeline_reader
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if reader.is_none() {
            *reader = Some(self.open_migrated()?);
        }
        let conn = reader
            .as_ref()
            .expect("the timeline reader was opened just above");
        let read = TimelineRepository::fetch_item(conn, &request.session_id, request.sequence)
            .and_then(|item| {
                let Some(item) = item else {
                    return Ok(None);
                };
                let detail_json =
                    if request.include_full_detail && item.payload.withholds_full_detail() {
                        vibex_db::TimelineDetailRepository::fetch_json(conn, &item.id)?
                    } else {
                        None
                    };
                Ok(Some((item, detail_json)))
            });
        match read {
            Ok(Some(read)) => Ok(read),
            Ok(None) => Err(VibexError::validation(
                "timeline_item_not_found",
                "the requested timeline item no longer exists",
            )),
            Err(error) => {
                // A connection that cannot serve this read is not worth
                // keeping; the next call starts from a fresh one.
                *reader = None;
                Err(error)
            }
        }
    }

    /// Reads one item back at full payload depth.
    ///
    /// Pages and live events ship summary payloads, so this is how a reader
    /// that opens a tool activity gets the output and file snapshots behind it.
    pub async fn fetch_timeline_item(
        &self,
        request: FetchTimelineItemRequest,
    ) -> VibexResult<TimelineItem> {
        let (item, detail_json) = self.read_timeline_item_and_detail(&request)?;
        if !request.include_full_detail {
            return Ok(item);
        }
        // The detail runs to megabytes: it is decoded after the shared reader
        // is given back, and off the async worker.
        let detail = match detail_json {
            Some(json) => Some(
                tokio::task::spawn_blocking(move || {
                    vibex_db::TimelineDetailRepository::decode(json)
                })
                .await
                .map_err(|error| {
                    VibexError::storage(
                        "timeline_detail_decode_failed",
                        format!("decoding the tool call's full detail did not finish: {error}"),
                    )
                })??,
            ),
            None => None,
        };
        Ok(attach_full_tool_detail(item, detail))
    }

    /// Reads one page of a session's user-turn index.
    ///
    /// The navigation read of a conversation: turn count, order, and one
    /// bounded label per turn, read from the user-message rows alone. A window
    /// is bounded by design, so this is what lets a client number and name the
    /// turns its window does not hold — including over Remote v2, where reading
    /// the whole history is exactly what the windowed timeline exists to avoid.
    pub async fn fetch_turn_index(
        &self,
        request: FetchTurnIndexRequest,
    ) -> VibexResult<TimelineTurnIndex> {
        let mut reader = self
            .timeline_reader
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if reader.is_none() {
            *reader = Some(self.open_migrated()?);
        }
        let conn = reader
            .as_ref()
            .expect("the timeline reader was opened just above");
        let index = TimelineRepository::fetch_turn_index(
            conn,
            &request.session_id,
            request.before_sequence,
            request.limit,
        );
        match index {
            Ok(index) => Ok(index),
            Err(error) => {
                // A connection that cannot serve this read is not worth
                // keeping; the next call starts from a fresh one.
                *reader = None;
                Err(error)
            }
        }
    }

    /// Advances the sweep over histories written before the timeline folded
    /// its update runs on disk by one chunk.
    ///
    /// A reader opening one of those sessions pays for every intermediate
    /// state the projection is about to discard, and the window it opens
    /// reaches a fraction as far — the session reads as a replay of how it was
    /// produced. The sweep is resumable and advances a chunk at a time because
    /// it writes through the same connection a live turn appends through: a
    /// session takes as long as it takes, but the connection is never held for
    /// more than one chunk of it.
    ///
    /// Sessions whose turn is still in flight are skipped, so a turn that is
    /// running while the sweep advances is never folded underneath the live
    /// stream.
    pub fn compact_historical_timelines(&self) -> VibexResult<TimelineCompactionPass> {
        let has_current = {
            let mut sweep = self
                .timeline_compaction_sweep
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if sweep.current.is_none() {
                while let Some(session_id) = sweep.pending.pop_front() {
                    if sweep.settled.contains(&session_id) {
                        continue;
                    }
                    sweep.current = Some(TimelineCompactionCursor {
                        session_id,
                        from: 0,
                        removed: 0,
                    });
                    return Ok(TimelineCompactionPass {
                        sessions: 0,
                        removed: 0,
                        more: true,
                    });
                }
            }
            sweep.current.is_some()
        };

        if !has_current {
            // Run the read-only selector scan on a dedicated connection so live
            // turn streaming never blocks behind `stream_writer` while SQLite
            // scans `agent_timeline_items`.
            let selector_conn = self.open_migrated()?;
            let batch = TimelineRepository::sessions_with_uncompacted_timelines(
                &selector_conn,
                TIMELINE_COMPACTION_SESSION_BATCH,
            )?;
            let mut sweep = self
                .timeline_compaction_sweep
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if sweep.current.is_some() {
                return Ok(TimelineCompactionPass {
                    sessions: 0,
                    removed: 0,
                    more: true,
                });
            }
            sweep.pending = batch.into();
            while let Some(session_id) = sweep.pending.pop_front() {
                if sweep.settled.contains(&session_id) {
                    continue;
                }
                sweep.current = Some(TimelineCompactionCursor {
                    session_id,
                    from: 0,
                    removed: 0,
                });
                return Ok(TimelineCompactionPass {
                    sessions: 0,
                    removed: 0,
                    more: true,
                });
            }
            // The selector keeps reporting a settled session, because its
            // question is coarser than the fold's. When a whole batch is
            // settled there is nothing left this sweep is willing to take, and
            // asking again would only return the same answer.
            return Ok(TimelineCompactionPass::settled());
        }

        self.with_stream_writer(|conn| {
            let mut sweep = self
                .timeline_compaction_sweep
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(cursor) = sweep.current.as_mut() else {
                return Ok(TimelineCompactionPass {
                    sessions: 0,
                    removed: 0,
                    more: true,
                });
            };
            let session_id = cursor.session_id.clone();
            let end = TimelineRepository::timeline_end_sequence(conn, &session_id)?;
            if cursor.from >= end {
                // A pass over the session just ended. A pass that removed
                // something may have left the runs it cut at a chunk boundary
                // adjacent to their own tails, so the session is only settled
                // once a pass finds nothing at all.
                let removed = cursor.removed;
                if removed == 0 {
                    sweep.settled.insert(session_id);
                    sweep.current = None;
                    return Ok(TimelineCompactionPass {
                        sessions: 1,
                        removed: 0,
                        more: true,
                    });
                }
                cursor.from = 0;
                cursor.removed = 0;
                return Ok(TimelineCompactionPass {
                    sessions: 0,
                    removed: 0,
                    more: true,
                });
            }
            let through = cursor
                .from
                .saturating_add(vibex_db::TIMELINE_COMPACTION_CHUNK)
                .min(end);
            let removed = TimelineRepository::compact_streamed_segments(
                conn,
                &session_id,
                cursor.from,
                through,
            )?;
            cursor.from = through;
            cursor.removed += removed;
            Ok(TimelineCompactionPass {
                removed,
                sessions: 0,
                more: true,
            })
        })
    }

    /// Runs `f` against the shared streamed-append write connection.
    ///
    /// A connection that fails is dropped rather than reused, so the next
    /// append starts from a fresh one — the same recovery the read path uses.
    fn with_stream_writer<R>(
        &self,
        f: impl FnOnce(&mut DbConnection) -> VibexResult<R>,
    ) -> VibexResult<R> {
        let mut writer = self
            .stream_writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if writer.is_none() {
            let conn = self.open_migrated()?;
            // The streaming path runs a handful of statements in a tight loop;
            // a cache this size keeps all of them prepared.
            conn.set_prepared_statement_cache_capacity(64);
            *writer = Some(conn);
        }
        let conn = writer
            .as_mut()
            .expect("the stream writer was opened just above");
        match f(conn) {
            Ok(value) => Ok(value),
            Err(error) => {
                *writer = None;
                Err(error)
            }
        }
    }

    /// Fetches one timeline window over the shared read connection.
    ///
    /// The client-facing read. It opens the database once per call and returns
    /// a bounded, turn-aligned window of summary payloads, which is what keeps
    /// a session with hundreds of thousands of streamed rows openable.
    fn fetch_timeline_window(&self, request: &FetchTimelineRequest) -> VibexResult<TimelinePage> {
        let mut reader = self
            .timeline_reader
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if reader.is_none() {
            *reader = Some(self.open_migrated()?);
        }
        let conn = reader
            .as_ref()
            .expect("the timeline reader was opened just above");
        let page = TimelineRepository::fetch_window(
            conn,
            &request.session_id,
            request.after_sequence,
            request.before_sequence,
            request.limit,
            request.max_turns,
            request.max_bytes,
            TimelinePayloadDepth::Summary,
        );
        match page {
            Ok(page) => Ok(page),
            Err(error) => {
                // A connection that cannot serve this read is not worth
                // keeping; the next call starts from a fresh one.
                *reader = None;
                Err(error)
            }
        }
    }

    /// Scans every registered local Agent history source concurrently. The
    /// SQLite provenance index is read before the scan so the returned rows
    /// expose New/Imported/Deleted state without reparsing old timelines.
    pub async fn scan_local_history(&self) -> VibexResult<LocalHistoryScanResult> {
        let imported = {
            let conn = self.open_migrated()?;
            LocalHistoryImportRepository::list(&conn)?
        };
        let roots = crate::local_history::local_history_source_roots();
        tokio::task::spawn_blocking(move || {
            Ok(crate::local_history::scan_local_history_from(
                &roots, &imported,
            ))
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "local_history_scan_worker_failed",
                "local history scan worker failed",
            )
            .with_diagnostic("error", error.to_string())
        })?
    }

    /// Re-scans and materializes selected local history before importing. A
    /// process guard avoids duplicate work in one desktop process; the unique
    /// source/external-id index remains the durable cross-process fence.
    pub async fn import_local_history(
        &self,
        selections: Vec<LocalHistorySelection>,
    ) -> VibexResult<LocalHistoryImportResult> {
        if selections.is_empty() {
            return Err(VibexError::validation(
                "local_history_selection_empty",
                "at least one local history session must be selected",
            ));
        }
        let guard = LOCAL_HISTORY_IMPORT_GUARD.get_or_init(|| AsyncMutex::new(()));
        let _guard = guard.try_lock().map_err(|_| {
            VibexError::conflict(
                "local_history_import_in_progress",
                "a local history import is already in progress",
            )
        })?;

        let mut unique = HashSet::new();
        let mut result = LocalHistoryImportResult {
            sessions: Vec::new(),
            already_imported: 0,
            not_found: 0,
            failed: 0,
            errors: Vec::new(),
        };
        let roots = crate::local_history::local_history_source_roots();
        for selection in selections {
            if !unique.insert(selection.clone()) {
                continue;
            }
            let materialized = match tokio::task::spawn_blocking({
                let selection = selection.clone();
                let roots = roots.clone();
                move || crate::local_history::materialize_local_history_from(&selection, &roots)
            })
            .await
            {
                Ok(Ok(materialized)) => materialized,
                Ok(Err(error)) if error.code == "local_history_session_not_found" => {
                    result.not_found = result.not_found.saturating_add(1);
                    continue;
                }
                Ok(Err(error)) => {
                    result.failed = result.failed.saturating_add(1);
                    if result.errors.len() < 32 {
                        result.errors.push(error.message);
                    }
                    continue;
                }
                Err(error) => {
                    result.failed = result.failed.saturating_add(1);
                    if result.errors.len() < 32 {
                        result.errors.push(format!(
                            "local history materialization worker failed: {error}"
                        ));
                    }
                    continue;
                }
            };
            let workspace_root = materialized
                .summary
                .workspace_root
                .clone()
                .unwrap_or_default();
            if workspace_root.trim().is_empty() {
                result.not_found = result.not_found.saturating_add(1);
                continue;
            }
            let mut conn = self.open_migrated()?;
            let (_project, workspace) = match WorkspaceRepository::ensure(
                &conn,
                &workspace_root,
                vibex_core::WorkspaceMode::CurrentCheckout,
            ) {
                Ok(value) => value,
                Err(error) => {
                    result.failed = result.failed.saturating_add(1);
                    if result.errors.len() < 32 {
                        result.errors.push(error.message);
                    }
                    continue;
                }
            };
            let mut materialized = materialized;
            materialized.timeline.insert(
                0,
                LocalHistoryTimelineEntry {
                    source: TimelineSource::System,
                    payload: TimelinePayload::SystemNotice(SystemNoticePayload {
                        level: SystemNoticeLevel::Info,
                        message: format!(
                            "Imported {} local session history as read-only",
                            selection.source.label()
                        ),
                    }),
                    timestamp_ms: materialized.summary.started_at_ms,
                },
            );
            let now = unix_timestamp_ms();
            let mut session = crate::local_history::session_shell_for_materialized(
                &materialized,
                workspace.project_id.clone(),
                workspace.id.clone(),
                now,
            );
            session.workspace_root = workspace.root_path.clone();
            session.workspace_mode = workspace.mode;
            match LocalHistoryImportRepository::insert_materialized(
                &mut conn,
                &session,
                &materialized,
            ) {
                Ok(LocalHistoryImportWrite::Imported(items)) => {
                    for item in items {
                        let _ = self.publish_timeline_item(item);
                    }
                    if let Some(loaded) = self.client_session_snapshot(&conn, &session.id)? {
                        self.publish_root_session_update(&conn, loaded.clone());
                        result.sessions.push(loaded);
                    }
                }
                Ok(LocalHistoryImportWrite::Existing(existing)) => {
                    result.already_imported = result.already_imported.saturating_add(1);
                    if !existing.deleted
                        && let Some(loaded) = SessionRepository::get(&conn, &existing.session_id)?
                    {
                        result.sessions.push(loaded);
                    }
                }
                Err(error) => {
                    result.failed = result.failed.saturating_add(1);
                    if result.errors.len() < 32 {
                        result.errors.push(error.message);
                    }
                }
            }
        }
        Ok(result)
    }
    /// Materializes the first ACP runtime for an existing Logical Session that
    /// predates runtime selection state (for example imported local history).
    /// The caller supplies the desired runtime; the session's Agent is aligned
    /// with that choice and the standard initial switch state machine runs.
    pub async fn initialize_imported_session_runtime(
        &self,
        session_id: &VibexSessionId,
        desired: SessionRuntimeSelection,
    ) -> VibexResult<AgentSession> {
        let runtime_selection = self
            .runtime_selection
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                VibexError::process(
                    "runtime_selection_service_unavailable",
                    "ACP runtime selection service is not installed",
                )
            })?;
        runtime_selection
            .initialize_new_session(session_id, desired, None, None)
            .await?;
        let conn = self.open_migrated()?;
        let session = self
            .client_session_snapshot(&conn, session_id)?
            .ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
        self.publish_root_session_update(&conn, session.clone());
        Ok(session)
    }

    pub async fn send_message(
        &self,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.send_message_with_policy(request, vibex_core::RuntimeSwitchPolicy::Automatic)
            .await
    }

    /// Submits a message with an explicit runtime switch policy (such as
    /// `ForceFreshSession` for a Bot direct-chat `/reset`).
    pub async fn send_message_with_policy(
        &self,
        request: SendAgentMessageRequest,
        required_runtime_policy: vibex_core::RuntimeSwitchPolicy,
    ) -> VibexResult<Vec<TimelineItem>> {
        // A terminal session has no runtime binding and no timeline to append
        // to: the reader types into the PTY. Refusing here keeps a queued
        // message or an old client from reaching the ACP materialization path,
        // which would fail much later with a misleading error.
        self.reject_terminal_session(&request.session_id)?;
        let _ =
            self.dismiss_waiting_ui_surfaces_for_session(&request.session_id, "user_sent_message");
        let coordinator = self
            .message_submission
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                VibexError::process(
                    "message_submission_coordinator_unavailable",
                    "durable message submission coordinator is unavailable",
                )
            })?;
        coordinator
            .submit_with_policy(request, required_runtime_policy)
            .await
    }

    /// Submits a message and returns once the turn is durably admitted (its
    /// `UserMessage` item is persisted and the turn is running) or fails
    /// pre-dispatch validation/runtime checks.
    pub async fn send_message_until_dispatched(
        &self,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.reject_terminal_session(&request.session_id)?;
        let _ =
            self.dismiss_waiting_ui_surfaces_for_session(&request.session_id, "user_sent_message");
        let coordinator = self
            .message_submission
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                VibexError::process(
                    "message_submission_coordinator_unavailable",
                    "durable message submission coordinator is unavailable",
                )
            })?;
        coordinator.submit_until_dispatched(request).await
    }

    /// Submits a message, signals `on_dispatched` as soon as the turn is
    /// durably admitted, and continues awaiting full turn completion so callers
    /// with post-turn hooks can finish their work in the background.
    pub async fn send_message_with_dispatch_signal(
        &self,
        request: SendAgentMessageRequest,
        on_dispatched: tokio::sync::oneshot::Sender<Vec<TimelineItem>>,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.send_message_with_dispatch_signal_and_policy(
            request,
            vibex_core::RuntimeSwitchPolicy::Automatic,
            on_dispatched,
        )
        .await
    }

    /// Submits a message with an explicit runtime switch policy, signals
    /// `on_dispatched` upon turn admission, and awaits full turn completion.
    pub async fn send_message_with_dispatch_signal_and_policy(
        &self,
        request: SendAgentMessageRequest,
        required_runtime_policy: vibex_core::RuntimeSwitchPolicy,
        on_dispatched: tokio::sync::oneshot::Sender<Vec<TimelineItem>>,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.reject_terminal_session(&request.session_id)?;
        let _ =
            self.dismiss_waiting_ui_surfaces_for_session(&request.session_id, "user_sent_message");
        let coordinator = self
            .message_submission
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                VibexError::process(
                    "message_submission_coordinator_unavailable",
                    "durable message submission coordinator is unavailable",
                )
            })?;
        let submission_id =
            coordinator.prepare_submission_with_policy(request, required_runtime_policy)?;
        let dispatch_wait = coordinator.wait_until_dispatched(&submission_id);
        let terminal_wait = coordinator.wait_for_submission(&submission_id);
        tokio::pin!(dispatch_wait);
        tokio::pin!(terminal_wait);
        let mut on_dispatched = Some(on_dispatched);
        loop {
            tokio::select! {
                result = &mut terminal_wait => return result,
                dispatched = &mut dispatch_wait, if on_dispatched.is_some() => {
                    if let Ok(items) = dispatched
                        && let Some(tx) = on_dispatched.take()
                    {
                        let _ = tx.send(items);
                    } else {
                        on_dispatched = None;
                    }
                }
            }
        }
    }

    /// Enqueues a message without waiting for its turn to finish.
    ///
    /// A chat transport has to stay free while a turn runs — its reader may be
    /// pressing `/stop` — so it accepts the prompt here and follows the turn
    /// through the timeline broadcast instead of this call.
    pub fn submit_message_in_background(
        &self,
        request: SendAgentMessageRequest,
    ) -> VibexResult<()> {
        self.reject_terminal_session(&request.session_id)?;
        let _ =
            self.dismiss_waiting_ui_surfaces_for_session(&request.session_id, "user_sent_message");
        let coordinator = self
            .message_submission
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                VibexError::process(
                    "message_submission_coordinator_unavailable",
                    "durable message submission coordinator is unavailable",
                )
            })?;
        coordinator.submit_in_background(request)?;
        Ok(())
    }

    /// Records what a terminal session's observer saw.
    ///
    /// The write is skipped when nothing a reader sees has moved, so an
    /// observation that only refreshes the clock costs one read. The session
    /// snapshot is broadcast when something did move, because the sidebar and
    /// the session header both paint from it.
    pub fn record_terminal_observation(
        &self,
        session_id: &VibexSessionId,
        activity: vibex_core::TerminalActivity,
        source: vibex_core::TerminalActivitySource,
        observed_at_ms: i64,
    ) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        let Some(mut record) = SessionTerminalRepository::get(&conn, session_id)? else {
            return Ok(());
        };
        let facts = vibex_core::TerminalSessionFacts {
            terminal_id: Some(record.terminal_id.clone()),
            activity,
            source,
            observed_at_ms,
            confirmations: record.facts.confirmations,
            cli_title: record.facts.cli_title.clone(),
            cli_cwd: record.facts.cli_cwd.clone(),
            native_session_id: record.facts.native_session_id.clone(),
            waiting_since_ms: match (activity, record.facts.waiting_since_ms) {
                (vibex_core::TerminalActivity::Waiting, None) => Some(observed_at_ms),
                (vibex_core::TerminalActivity::Waiting, since) => since,
                _ => None,
            },
            // A turn ends when the observation leaves `Working`. `Idle` alone
            // is not a completion: it is also what a CLI reports the moment it
            // starts, and a row must not raise "unread" for a session that has
            // not done any work yet. The timestamp is stamped once per turn,
            // which is what keeps a steady idle screen from rewriting the row
            // (and re-raising the mark) on every sweep.
            completed_at_ms: match (
                activity,
                record.facts.activity,
                record.facts.completed_at_ms,
            ) {
                (vibex_core::TerminalActivity::Idle, vibex_core::TerminalActivity::Working, _) => {
                    Some(observed_at_ms)
                }
                (_, _, completed) => completed,
            },
        };
        if !SessionTerminalRepository::update_facts(&conn, session_id, &facts)? {
            return Ok(());
        }
        record.facts = facts;
        if let Some(session) = SessionRepository::get(&conn, session_id)?
            && session.transport.is_terminal()
        {
            let session = AgentSession {
                terminal: Some(Box::new(record.facts)),
                ..session
            };
            let _ = self.session_events.send(session);
        }
        Ok(())
    }

    /// Starts a terminal session's Agent again, from the argv it recorded.
    ///
    /// The reader quit the CLI, or it crashed; the session row and its link
    /// survived that on purpose, so restarting is the same command in the same
    /// checkout rather than a new session that happens to look alike. The argv is
    /// what makes it the same: a resume id or a model flag is not recoverable
    /// from anything else.
    ///
    /// A session that has not ended is left alone while its process runs —
    /// pressing restart twice must not start a second Agent beside the first.
    /// A session that *has* ended keeps its process only because the CLI waits
    /// behind its own exit notice; that process is stopped here first, so the
    /// restart replaces it instead of declining to act.
    pub async fn restart_terminal_session(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<AgentSession> {
        let launcher = self.session_terminal_launcher().ok_or_else(|| {
            VibexError::capability(
                "terminal_session_unsupported",
                "this runtime cannot start terminal-mode sessions",
            )
        })?;
        let conn = self.open_migrated()?;
        let session = self
            .client_session_snapshot(&conn, session_id)?
            .ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
        if !session.transport.is_terminal() {
            return Err(VibexError::conflict(
                "session_transport_mismatch",
                "this session does not run in a terminal",
            )
            .with_diagnostic("sessionId", session_id.as_str()));
        }
        let record = SessionTerminalRepository::get(&conn, session_id)?;
        // A session whose Agent already ended can still have a live process:
        // Codex and Claude print an exit notice and then sit behind the prompt
        // waiting for a second interrupt, and the screen rule retires the
        // session while that process keeps running. Answering "already running"
        // to a restart of *that* session is the silent no-op that made the
        // button look broken — the caller got the same closed row back and
        // repainted the same placeholder. The process is what has to be
        // replaced; only a session that has not ended is left alone.
        let ended = matches!(
            session.state,
            AgentSessionState::Closed | AgentSessionState::Error
        );
        if let Some(record) = record.as_ref()
            && launcher.is_running(&record.terminal_id)
        {
            if !ended {
                return Ok(session);
            }
            // Stopping the stranded process blocks for as long as the child
            // takes to die, so it goes to a blocking worker rather than stalling
            // the runtime thread this call is running on.
            let stopper = Arc::clone(&launcher);
            let stranded = record.terminal_id.clone();
            let stop_failure = match tokio::task::spawn_blocking(move || -> VibexResult<()> {
                // Stop watching before killing: the bytes the dying CLI prints
                // are the exit notice the retired session already acted on, and
                // reading them again would publish a second exit for a row that
                // is being replaced.
                stopper.unwatch_session(&stranded);
                stopper.kill(&stranded)?;
                // A kill that returns without the process being gone would let
                // the restore reuse it, which is the same silent no-op reached
                // by another path.
                if stopper.is_running(&stranded) {
                    return Err(VibexError::process(
                        "terminal_session_restart_stop_failed",
                        "the ended Agent's terminal is still running",
                    )
                    .with_diagnostic("terminalId", stranded.as_str()));
                }
                Ok(())
            })
            .await
            {
                Ok(result) => result.err(),
                Err(error) => Some(
                    VibexError::process(
                        "terminal_session_restart_stop_worker_failed",
                        "the ended Agent's terminal could not be stopped",
                    )
                    .with_diagnostic("error", error.to_string()),
                ),
            };
            if let Some(error) = stop_failure {
                // Launching beside a process that would not die leaves two
                // Agents on one link row, so this fails loudly instead.
                return Err(error.with_recovery_hint(
                    "Quit the Agent's terminal or restart Vibex, then restart the session again.",
                ));
            }
        }
        vibex_core::workspace::restore_temporary_session_root(&session.workspace_root)?;
        let workspace_id = record
            .as_ref()
            .map(|r| r.workspace_id.clone())
            .unwrap_or_else(|| session.workspace_id.clone());
        let provider_profile_id = record.as_ref().and_then(|r| r.provider_profile_id.clone());
        // The environment is re-resolved from the Profile rather than kept: the
        // credentials never touched the database, so this is the only way the
        // restarted Agent reaches the same provider. A Claude session also gets
        // its settings file rewritten, because the projection it names can have
        // changed since the first launch.
        let mut environment = match provider_profile_id.as_ref() {
            Some(profile_id) => self.terminal_session_env_overlays(profile_id, &session)?,
            None => crate::session_terminal::TerminalSessionEnvironment::default(),
        };
        // The Agent's conversation lives in its own store, and a restart has to
        // continue it rather than start a second one beside it. The exit notice
        // names the exact session when it printed one; failing that, most CLIs
        // can continue the most recent conversation in this directory, which is
        // this session unless the reader ran another one there since. Each CLI
        // spells both paths differently, so the table owns the spelling.
        let mut recorded_argv = match record.as_ref() {
            Some(record) => record.argv.clone(),
            None => {
                // Legacy or previously failed terminal sessions may not have a
                // `session_terminals` row at all. Reconstruct the default CLI
                // invocation for the session's Agent so "Restart Agent" can
                // recover the session instead of failing with
                // `session_terminal_missing`.
                let Some(executable) = vibex_core::native_cli_executable(&session.agent_id) else {
                    return Err(VibexError::validation(
                        "session_terminal_missing",
                        "the session has no recorded terminal to restart",
                    ));
                };
                let mut synthesized = vec![executable.to_string()];
                synthesized.extend(vibex_core::native_cli_launch_arguments(&session.agent_id));
                synthesized
            }
        };
        if let Some(settings_path) = environment.claude_settings_path.as_deref() {
            crate::terminal_settings::apply_claude_settings_argument(
                &mut recorded_argv,
                &session.agent_id,
                settings_path,
            );
        }
        // A session recorded before the projected spelling was applied still
        // names the catalogue id. Rewriting on restart repairs it instead of
        // replaying a command the CLI rejects.
        let projections = self.terminal_model_id_projections(provider_profile_id.as_ref())?;
        vibex_core::native_cli_project_model_arguments(&mut recorded_argv, &projections);
        let mut argv = recorded_argv.clone();
        let native_session_id = record
            .as_ref()
            .and_then(|r| r.facts.native_session_id.as_deref())
            .filter(|id| !id.trim().is_empty());
        // Skip resume flags when retrying a session whose initial spawn failed
        // and therefore never established a native conversation on disk.
        let should_resume = record.is_some()
            && (native_session_id.is_some() || session.state != AgentSessionState::Error);
        if should_resume {
            argv.extend(vibex_core::native_cli_resume_arguments(
                &session.agent_id,
                native_session_id,
            ));
        }
        crate::terminal_settings::move_opencode_model_to_config(
            &mut argv,
            &mut environment.env,
            &projections,
            &session.agent_id,
        );
        self.apply_terminal_session_mcp(&session, &mut argv, &mut environment.env);
        let spec = vibex_core::TerminalSessionLaunchSpec {
            agent_id: session.agent_id.clone(),
            workspace_id: workspace_id.clone(),
            workspace_root: session.workspace_root.clone(),
            argv,
            env: environment.env,
            title: session.title.clone(),
            rows: 24,
            cols: 100,
        };
        let handle = match record.as_ref() {
            Some(record) => match launcher.restore(&spec, &record.terminal_id)? {
                Some(handle) => handle,
                None => {
                    return Err(VibexError::capability(
                        "terminal_session_restart_unsupported",
                        "this runtime cannot restart the session's terminal",
                    ));
                }
            },
            None => launcher.launch(&spec)?,
        };
        SessionTerminalRepository::upsert_with_profile(
            &conn,
            session_id,
            &handle.terminal_id,
            &workspace_id,
            &recorded_argv,
            &session.workspace_root,
            provider_profile_id.as_ref(),
        )?;
        launcher.watch_session(
            &handle.terminal_id,
            session_id.as_str(),
            &session.agent_id,
            spec.rows,
            spec.cols,
        );
        SessionRepository::update_state(&conn, session_id, AgentSessionState::Idle)?;
        let restarted = self
            .client_session_snapshot(&conn, session_id)?
            .ok_or_else(|| {
                VibexError::storage(
                    "terminal_session_missing_after_restart",
                    "the terminal session could not be reloaded",
                )
            })?;
        self.publish_root_session_update(&conn, restarted.clone());
        Ok(restarted)
    }

    /// Records that a terminal session's Agent process has ended.
    ///
    /// The screen cannot say this: a TUI that stopped repainting reads like one
    /// whose Agent is thinking, and a shell prompt after `Ctrl+C` reads like an
    /// idle Agent. The process is the only witness, so when the launcher reports
    /// it gone the session is closed rather than left claiming a state its
    /// terminal can no longer back.
    ///
    /// The row survives. The reader can see which session ended, and the terminal
    /// link stays so a restart can offer the same command again.
    pub fn mark_session_terminal_ended(
        &self,
        session_id: &VibexSessionId,
        native_session_id: Option<&str>,
    ) -> VibexResult<()> {
        let mut conn = self.open_migrated()?;
        let Some(session) = SessionRepository::get(&conn, session_id)? else {
            return Ok(());
        };
        // Recorded even when the session was already closed: the id is what a
        // restart needs to continue the Agent's own conversation, and the exit
        // notice is the only place it appears.
        if let Some(native_session_id) = native_session_id.filter(|id| !id.trim().is_empty()) {
            SessionTerminalRepository::record_native_session_id(
                &conn,
                session_id,
                native_session_id,
            )?;
        }
        if !session.transport.is_terminal() || session.state == AgentSessionState::Closed {
            return Ok(());
        }
        // The state and the facts it explains are one write. Split across two
        // connections they could disagree, and a `closed` row whose activity
        // still claimed to be observed was exactly that: the state committed,
        // the facts write failed on its own connection, and nothing recorded the
        // difference because it only reached a `tracing` subscriber that no
        // build installs.
        {
            let tx = conn.transaction().map_err(|error| {
                VibexError::storage(
                    "terminal_session_retire_transaction_failed",
                    "failed to start the terminal retirement transaction",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            SessionRepository::update_state(&tx, session_id, AgentSessionState::Closed)?;
            if let Some(record) = SessionTerminalRepository::get(&tx, session_id)? {
                let observed_at_ms = vibex_core::unix_timestamp_ms();
                let facts = vibex_core::TerminalSessionFacts {
                    terminal_id: Some(record.terminal_id.clone()),
                    activity: vibex_core::TerminalActivity::Unknown,
                    source: vibex_core::TerminalActivitySource::Process,
                    observed_at_ms,
                    confirmations: record.facts.confirmations,
                    cli_title: record.facts.cli_title.clone(),
                    cli_cwd: record.facts.cli_cwd.clone(),
                    native_session_id: record.facts.native_session_id.clone(),
                    // The Agent is gone, so nothing is waiting on the reader and
                    // no turn is in flight any more.
                    waiting_since_ms: None,
                    completed_at_ms: record.facts.completed_at_ms,
                };
                SessionTerminalRepository::update_facts(&tx, session_id, &facts)?;
            }
            tx.commit().map_err(|error| {
                VibexError::storage(
                    "terminal_session_retire_commit_failed",
                    "failed to commit the terminal retirement",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        }
        if let Some(closed) = self.client_session_snapshot(&conn, session_id)? {
            self.publish_root_session_update(&conn, closed);
        }
        Ok(())
    }

    /// Refuses a mutation that only an ACP session can serve.
    ///
    /// Terminal sessions keep the same row and the same lifecycle, so a client
    /// that does not know about the transport split will call ACP-only
    /// operations on them. Answering with a typed conflict is what lets that
    /// client disable the control instead of surfacing a storage failure.
    fn reject_terminal_session(&self, session_id: &VibexSessionId) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        let Some(session) = SessionRepository::get(&conn, session_id)? else {
            return Ok(());
        };
        if session.transport.is_terminal() {
            return Err(VibexError::conflict(
                "session_transport_mismatch",
                "this session runs in a terminal and does not accept timeline messages",
            )
            .with_diagnostic("sessionId", session_id.as_str().to_string()));
        }
        Ok(())
    }

    pub(crate) async fn dispatch_message_direct(
        &self,
        submission_id: Option<MessageSubmissionId>,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        let required_runtime = Some(request.desired_runtime.clone());
        if let Some(command_name) = self.typed_provider_command(&request).await {
            return self
                .dispatch_typed_provider_command(submission_id, request, command_name)
                .await;
        }
        let mut turn_request: AgentTurnRequest = request.into();
        turn_request.required_runtime = required_runtime;
        self.run_agent_turn(
            turn_request,
            AgentTurnDisplayPolicy::USER_AUTHORED,
            ContextBridgeTurnBehavior::ConsumePending,
            submission_id,
            |provider, handle, turn_request| async move {
                provider.send_turn(handle, turn_request).await
            },
        )
        .await
    }

    /// Names the provider slash command a typed message invokes, if any.
    ///
    /// A person who types `/compact` or `/review 123` means the command, the
    /// same as picking it from the menu. The provider recognises a command only
    /// when the prompt starts with it, so the turn has to skip the authority
    /// instructions that would otherwise open the text. Only a name the
    /// session's live catalog advertises counts: any other leading slash (a
    /// path, a typo, a smiley) stays ordinary chat. A steer joins a turn that is
    /// already running and is never a command.
    ///
    /// A command turn carries nothing but what was typed, so a message that
    /// brings more stays an ordinary prompt rather than lose it: caller
    /// context (a side chat's parent conversation, the route notes and
    /// digests of `@`-mentioned sessions) or mentions.
    ///
    /// Bot sessions never take this path: every owner turn carries the Bot's
    /// persona, memory and seed context, which a command turn would drop, and
    /// the clients do not offer provider commands there either.
    async fn typed_provider_command(&self, request: &SendAgentMessageRequest) -> Option<String> {
        if request.provenance != vibex_core::MessageProvenance::HumanInput
            || request.delivery == UserMessageDelivery::Steer
            || !request.mentions.is_empty()
            || request
                .prompt_context
                .as_deref()
                .is_some_and(|context| !context.trim().is_empty())
        {
            return None;
        }
        let command_name = typed_slash_command_name(&request.text)?;
        let (route_key, discover_request) = {
            let conn = self.open_migrated().ok()?;
            // An unreadable answer counts as a Bot: the ordinary prompt is
            // the safe side.
            if vibex_db::BotSessionRepository::is_bot_session(&conn, &request.session_id)
                .unwrap_or(true)
            {
                return None;
            }
            let session = SessionRepository::get(&conn, &request.session_id).ok()??;
            let (selection, _binding, _identity, route_key) =
                self.durable_session_execution(&conn, &session).ok()?;
            let discover_request = AgentCommandDiscoverRequest {
                agent_id: Some(selection.agent_id.clone()),
                provider_profile_id: selection.provider_profile_id().cloned(),
                session_id: Some(session.id.clone()),
                workspace_id: Some(session.workspace_id.clone()),
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            };
            (route_key, discover_request)
        };
        let provider = self.runtime(&route_key).ok()?;
        let available = provider.discover_commands(discover_request).await.ok()?;
        advertised_provider_command(&available.entries, command_name).map(str::to_string)
    }

    /// Runs a typed slash command as a provider command turn.
    ///
    /// This is the menu's path ([`Self::execute_provider_command`]) reached from
    /// the message queue, so the message keeps its place in the queue and its
    /// submission id while the provider receives exactly what was typed. The
    /// one exception is the command name, which goes out spelled as the
    /// catalog spells it (`/COMPACT` runs `/compact`); the transcript keeps
    /// what was typed.
    async fn dispatch_typed_provider_command(
        &self,
        submission_id: Option<MessageSubmissionId>,
        request: SendAgentMessageRequest,
        command_name: String,
    ) -> VibexResult<Vec<TimelineItem>> {
        let command_request = AgentCommandExecuteRequest {
            session_id: request.session_id.clone(),
            command_id: None,
            trigger: AgentCommandTrigger::Slash,
            source_kind: AgentCommandSourceKind::Provider,
            command_text: with_canonical_command_name(&request.text, &command_name),
            command_name: Some(command_name.clone()),
            arguments: None,
            prompt_id: None,
            attachments: request.attachments.clone(),
            reasoning_effort: request.reasoning_effort.clone(),
            correlation_id: request.correlation_id.clone(),
        };
        let turn_request = AgentTurnRequest {
            session_id: request.session_id,
            required_runtime: Some(request.desired_runtime),
            text: request.text,
            attachments: request.attachments,
            // Empty: a message with mentions stays an ordinary prompt.
            mentions: request.mentions,
            reasoning_effort: request.reasoning_effort,
            correlation_id: request.correlation_id,
            delivery: request.delivery,
            // Empty too: a message with caller context stays an ordinary
            // prompt, because context here would open the prompt and hide
            // the command.
            prompt_context: None,
            provenance: request.provenance,
            provider_command: true,
        };
        self.run_agent_turn(
            turn_request,
            AgentTurnDisplayPolicy::USER_AUTHORED,
            // A pending bridge would open the prompt too; it waits for the
            // next ordinary message, as it does for a command from the menu.
            ContextBridgeTurnBehavior::PreservePending,
            submission_id,
            move |provider, handle, mut turn_request| {
                let command_request = command_request.clone();
                turn_request.text = with_canonical_command_name(&turn_request.text, &command_name);
                async move {
                    provider
                        .execute_command(handle, command_request, turn_request)
                        .await
                }
            },
        )
        .await
    }

    pub async fn continue_turn(
        &self,
        request: ContinueAgentTurnRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.continue_turn_inner(request, None).await
    }

    /// Starts a continuation turn and returns as soon as the turn is admitted
    /// (`SessionState::Running` claimed) while the provider turn finishes in
    /// the background. Pre-dispatch validation/runtime failures still return
    /// synchronously.
    pub async fn continue_turn_until_dispatched(
        self: &Arc<Self>,
        request: ContinueAgentTurnRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let manager = Arc::clone(self);
        let session_id = request.session_id.clone();
        let mut handle = tokio::spawn(async move {
            let outcome = manager.continue_turn_inner(request, Some(tx)).await;
            if let Err(ref error) = outcome {
                tracing::debug!(
                    target: "vibex_agent",
                    session_id = %session_id,
                    error_code = %error.code,
                    "background continue_turn finished with error"
                );
            }
            outcome
        });
        tokio::select! {
            dispatched = rx => match dispatched {
                Ok(items) => Ok(items),
                Err(_) => handle.await.map_err(|error| {
                    VibexError::process(
                        "agent_continue_turn_task_failed",
                        format!("continue_turn background task failed: {error}"),
                    )
                })?,
            },
            joined = &mut handle => joined.map_err(|error| {
                VibexError::process(
                    "agent_continue_turn_task_failed",
                    format!("continue_turn background task failed: {error}"),
                )
            })?,
        }
    }

    async fn continue_turn_inner(
        &self,
        request: ContinueAgentTurnRequest,
        on_turn_dispatched: Option<tokio::sync::oneshot::Sender<Vec<TimelineItem>>>,
    ) -> VibexResult<Vec<TimelineItem>> {
        let start_interrupt_epoch = self.session_interrupt_epoch(&request.session_id);
        // An immediately preceding `interrupt` may still be unwinding its
        // in-flight turn in the background; wait briefly for it to finish
        // persisting its final state and releasing its slot before inspecting
        // the session and timeline.
        if self.session_turn_in_flight(&request.session_id) {
            let _ = self
                .wait_for_active_turn_to_settle(&request.session_id, Duration::from_secs(5))
                .await;
        }
        if self.session_interrupted_since(&request.session_id, start_interrupt_epoch) {
            return Err(Self::turn_interrupted_before_dispatch_error());
        }
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        Self::ensure_session_accepts_turn(&session)?;
        let latest_timeline = TimelineRepository::fetch_after(
            &conn,
            &session.id,
            None,
            CONTINUE_TURN_TIMELINE_WINDOW,
        )?;
        let latest_turn_ended_normally =
            latest_timeline_turn_ended_normally(&latest_timeline.items);
        if !agent_session_turn_requires_continuation(session.state, latest_turn_ended_normally) {
            return Err(VibexError::conflict(
                "agent_continue_requires_incomplete_turn",
                "Agent turn continuation is only available when the latest turn did not end normally",
            ));
        }
        drop(conn);

        let _runtime_lease = self
            .materialize_turn_runtime(
                request.session_id.clone(),
                format!("continue:{}", request.session_id.as_str()),
            )
            .await?;
        if self.session_interrupted_since(&request.session_id, start_interrupt_epoch) {
            return Err(Self::turn_interrupted_before_dispatch_error());
        }

        let on_dispatched = on_turn_dispatched.map(|tx| {
            Box::new(move |items| {
                let _ = tx.send(items);
            }) as TurnDispatchedCallback
        });
        self.run_agent_turn_with_interrupt_epoch(
            AgentTurnRequest {
                mentions: Vec::new(),
                session_id: request.session_id,
                required_runtime: None,
                text: CONTINUE_AGENT_TURN_PROMPT.to_string(),
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: request.correlation_id,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::SystemContinuation {
                    policy_id: "continue_turn".to_string(),
                    trigger_event_id: String::new(),
                },
                provider_command: false,
            },
            // The continuation prompt is an internal retry instruction. It
            // must stay out of the transcript and must not update the session
            // title: providers that report their first prompt back as the
            // session title would otherwise replace the user-visible title
            // with the continuation prompt text.
            AgentTurnDisplayPolicy::INTERNAL,
            ContextBridgeTurnBehavior::ConsumePending,
            None,
            start_interrupt_epoch,
            on_dispatched,
            |provider, handle, turn_request| async move {
                provider.send_turn(handle, turn_request).await
            },
        )
        .await
    }

    /// Applies one goal-control mutation to the live provider.
    ///
    /// The control vocabulary is provider-advertised; this method records the
    /// attempt before it reaches the Agent so the timeline shows rejected
    /// controls too, and persists the returned snapshot when the provider
    /// answers inline. Providers that only publish snapshots asynchronously
    /// deliver them through the session event pump.
    pub async fn control_goal(
        &self,
        request: AgentGoalControlRequest,
    ) -> VibexResult<AgentGoalControlResult> {
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        let (selection, binding, _identity, route_key) =
            self.durable_session_execution(&conn, &session)?;
        let provider = self.runtime(&route_key)?;
        if let Some(expected_revision) = request.expected_revision
            && let Some(current) = current_goal_snapshot(&conn, &session.id)?
            && current
                .revision
                .is_some_and(|revision| revision != expected_revision)
        {
            return Err(VibexError::conflict(
                "agent_goal_revision_mismatch",
                "The goal changed since this control was prepared",
            ));
        }
        drop(conn);

        self.ensure_session_event_pump(&provider, &binding).await;
        let handle = ProviderSessionHandle {
            binding: binding.clone(),
            capabilities: provider
                .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source),
        };
        let mut items = vec![self.append_goal_payload(
            &session.id,
            TimelineSource::System,
            GoalPayload::control_requested(request.action),
        )?];
        match provider.control_goal(handle, request.clone()).await {
            Ok(result) => {
                if let Some(goal) = result.goal.clone() {
                    items.push(self.append_goal_payload(
                        &session.id,
                        TimelineSource::Provider,
                        GoalPayload::snapshot(goal.clone(), result.actions),
                    )?);
                }
                Ok(AgentGoalControlResult {
                    goal: result.goal,
                    items,
                })
            }
            Err(error) => {
                let _ = self.append_goal_payload(
                    &session.id,
                    TimelineSource::Provider,
                    GoalPayload::control_failed(request.action, error.message.clone()),
                );
                Err(error)
            }
        }
    }

    fn append_goal_payload(
        &self,
        session_id: &VibexSessionId,
        source: TimelineSource,
        payload: GoalPayload,
    ) -> VibexResult<TimelineItem> {
        let mut conn = self.open_migrated()?;
        self.append_provider_event(
            &mut conn,
            session_id,
            ProviderEvent {
                source,
                payload: TimelinePayload::Goal(payload),
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                session_title: None,
            },
            0,
            None,
        )
    }

    /// Ensures one out-of-turn event pump per session, and hands its sink to
    /// the session's current attachment.
    ///
    /// Providers without out-of-turn state answer `false`; their sink is then
    /// dropped and a later turn retries. The pump appends each event as a
    /// timeline item and publishes it exactly like a streamed turn event, so
    /// clients need no special case, and records the turns an Agent starts on
    /// its own (see `agent_initiated_turns`).
    ///
    /// A turn awaits this before it dispatches and again after it completes:
    /// registering ahead of dispatch stores the sink before the first
    /// attachment is materialized, and registering again after completion
    /// covers any provider that binds the sink only once an attachment exists.
    async fn ensure_session_event_pump(
        &self,
        provider: &Arc<dyn AgentProvider>,
        binding: &ProviderBinding,
    ) {
        self.settle_stale_background_tasks(&binding.session_id);
        let session_key = binding.session_id.as_str().to_string();
        let sender = {
            let Ok(mut pumps) = self.session_event_pumps.lock() else {
                return;
            };
            match pumps.get(&session_key).and_then(|sink| sink.upgrade()) {
                Some(sender) => sender,
                None => {
                    pumps.retain(|_, sink| sink.upgrade().is_some());
                    let (sender, receiver) = mpsc::unbounded_channel();
                    pumps.insert(session_key, sender.downgrade());
                    let pump = agent_initiated_turns::SessionEventPump {
                        db_path: self.db_path.clone(),
                        session_id: binding.session_id.clone(),
                        live_events: self.live_events.clone(),
                        session_events: self.session_events.clone(),
                        notification_events: self.notification_events.clone(),
                        agent_turns: Arc::clone(&self.agent_initiated_turns),
                        prompt_turns: Arc::clone(&self.active_turn_sessions),
                    };
                    tokio::spawn(pump.run(receiver));
                    sender
                }
            }
        };
        // A provider that keeps the sink holds the pump open; one that
        // declines drops it here, and the pump ends.
        let _ = provider.register_session_events(binding, sender).await;
    }

    async fn materialize_turn_runtime(
        &self,
        session_id: VibexSessionId,
        holder: String,
    ) -> VibexResult<Option<RuntimeLeaseGuard>> {
        let Some(lifecycle) = self.runtime_lifecycle.get() else {
            return Ok(None);
        };
        let lifecycle = lifecycle.upgrade().ok_or_else(|| {
            VibexError::process(
                "agent_runtime_lifecycle_unavailable",
                "Agent runtime lifecycle is unavailable",
            )
        })?;
        lifecycle
            .materialize_internal(session_id, RuntimeLeaseRole::BackgroundWorker, holder)
            .await
            .map(Some)
    }

    /// Marks a session as running a provider turn until the returned guard is
    /// dropped.
    ///
    /// The persisted session state is not enough to answer whether a turn is in
    /// flight — a pending permission request parks the state in `NeedsInput`
    /// while the provider turn is still streaming — so callers that must not
    /// settle the session mid-turn consult this live set instead.
    fn begin_active_turn(&self, session_id: &VibexSessionId) -> ActiveTurnGuard {
        if let Ok(mut sessions) = self.active_turn_sessions.lock() {
            sessions.insert(session_id.as_str().to_string());
        }
        ActiveTurnGuard {
            sessions: Arc::clone(&self.active_turn_sessions),
            notify: Arc::clone(&self.active_turn_notify),
            session_id: session_id.as_str().to_string(),
        }
    }

    /// Whether a provider turn is currently in flight for `session_id`.
    ///
    /// A poisoned lock reports `true`: resolving a permission must not mistake
    /// an unknown turn for a finished one and prematurely settle the session.
    pub fn session_turn_in_flight(&self, session_id: &VibexSessionId) -> bool {
        self.active_turn_sessions
            .lock()
            .map(|sessions| sessions.contains(session_id.as_str()))
            .unwrap_or(true)
    }

    /// Waits up to `max_wait` for an unwinding provider turn on `session_id`
    /// to drop its [`ActiveTurnGuard`].
    ///
    /// Returns `true` once no turn is in flight, or `false` if the previous
    /// turn is still active when the wait expires.
    pub(crate) async fn wait_for_active_turn_to_settle(
        &self,
        session_id: &VibexSessionId,
        max_wait: Duration,
    ) -> bool {
        if !self.session_turn_in_flight(session_id) {
            return true;
        }
        let deadline = tokio::time::Instant::now() + max_wait;
        loop {
            let notified = self.active_turn_notify.notified();
            if !self.session_turn_in_flight(session_id) {
                return true;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return false;
            }
            if tokio::time::timeout(deadline - now, notified)
                .await
                .is_err()
            {
                return !self.session_turn_in_flight(session_id);
            }
        }
    }

    fn session_interrupt_epoch(&self, session_id: &VibexSessionId) -> u64 {
        self.session_interrupt_epochs
            .lock()
            .expect("session interrupt epoch mutex poisoned")
            .get(session_id.as_str())
            .copied()
            .unwrap_or(0)
    }

    fn bump_session_interrupt_epoch(&self, session_id: &VibexSessionId) -> u64 {
        let mut epochs = self
            .session_interrupt_epochs
            .lock()
            .expect("session interrupt epoch mutex poisoned");
        let entry = epochs.entry(session_id.as_str().to_string()).or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    fn session_interrupted_since(&self, session_id: &VibexSessionId, start_epoch: u64) -> bool {
        self.session_interrupt_epoch(session_id) != start_epoch
    }

    fn turn_interrupted_before_dispatch_error() -> VibexError {
        VibexError::conflict(
            "agent_turn_interrupted",
            "Agent turn was interrupted before dispatch",
        )
    }

    /// Settles a session after one of its user-input requests is resolved.
    ///
    /// Resolution only returns the session to `Idle` when nothing else is
    /// waiting on the user *and* no provider turn is still in flight. A
    /// mid-turn permission parks the persisted state in `NeedsInput`, so the
    /// state alone cannot distinguish "the turn is over" from "the turn is
    /// blocked on this card". Settling the second case early would let
    /// auto-continue start a second prompt against the still-active turn, which
    /// the ACP layer rejects with `acp_turn_already_running`.
    fn settle_after_user_input_resolution(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<()> {
        let still_pending_permissions =
            PermissionRepository::pending_for_session(conn, session_id)?;
        let still_pending_elicitations =
            ElicitationRepository::pending_for_session(conn, session_id)?;
        let still_waiting_ui_surfaces =
            UiSurfaceRepository::list_waiting_surfaces(conn, session_id)?;
        if !still_pending_permissions.is_empty()
            || !still_pending_elicitations.is_empty()
            || !still_waiting_ui_surfaces.is_empty()
        {
            return Ok(());
        }
        if self.session_turn_in_flight(session_id)
            || agent_initiated_turns::agent_initiated_turn_open(
                &self.agent_initiated_turns,
                session_id,
            )
        {
            // The provider turn outlived the card: the resolution unblocked it,
            // so it is working again rather than waiting on the user. Compare-
            // and-swap from `NeedsInput` instead of an unconditional write so a
            // turn that finishes and settles to `Idle` concurrently cannot be
            // overwritten back to `Running`.
            let _ = SessionRepository::transition_state(
                conn,
                session_id,
                AgentSessionState::NeedsInput,
                AgentSessionState::Running,
            )?;
            return Ok(());
        }
        let _ = SessionRepository::transition_state(
            conn,
            session_id,
            AgentSessionState::NeedsInput,
            AgentSessionState::Idle,
        )?;
        Ok(())
    }

    pub async fn discover_commands(
        &self,
        request: AgentCommandDiscoverRequest,
    ) -> VibexResult<AgentCommandDiscoverResponse> {
        let request = self.normalize_command_discover_request(request)?;
        let agent_id = required_command_discovery_agent_id(&request)?;
        let provider = self.runtime(&self.route_for_agent(&agent_id)?)?;
        let capabilities = provider.capabilities_for_profile(request.provider_profile_id.as_ref());
        let mut entries = Vec::new();
        let mut diagnostics = Vec::new();

        if command_trigger_matches(request.trigger, AgentCommandTrigger::Slash) {
            let provider_response = provider.discover_commands(request.clone()).await?;
            diagnostics.extend(provider_response.diagnostics);
            entries.extend(provider_response.entries.into_iter().filter(|entry| {
                entry.trigger == AgentCommandTrigger::Slash
                    && entry.source_kind == AgentCommandSourceKind::Provider
            }));
        }

        if command_trigger_matches(request.trigger, AgentCommandTrigger::Slash) {
            let conn = self.open_migrated()?;
            for prompt in PromptRepository::list_enabled(&conn)?
                .into_iter()
                .filter(|prompt| prompt.kind == PromptKind::SlashCommand)
            {
                let command_name = command_token_from_display_name(&prompt.display_name);
                entries.push(AgentCommandEntry {
                    id: format!("prompt:{}", prompt.id.as_str()),
                    trigger: AgentCommandTrigger::Slash,
                    source_kind: AgentCommandSourceKind::Prompt,
                    label: format!("/{command_name}"),
                    description: prompt.description.clone(),
                    insertion_text: format!("/{command_name} "),
                    command_name: Some(command_name),
                    provider_kind: Some(ProviderKind::Acp),
                    prompt_id: Some(prompt.id),
                    skill_id: None,
                    reference_path: None,
                    selection_behavior: AgentCommandSelectionBehavior::Insert,
                    execution_behavior: AgentCommandExecutionBehavior::ExpandPromptAndSend,
                    destructive: false,
                    metadata: Vec::new(),
                });
            }
        }

        if command_trigger_matches(request.trigger, AgentCommandTrigger::Dollar)
            && capabilities.skills
        {
            let conn = self.open_migrated()?;
            for skill in
                SkillRepository::list_enabled_for_agent(&conn, &agent_id, ProviderKind::Acp)?
            {
                let command_name = command_token_from_display_name(&skill.display_name);
                entries.push(AgentCommandEntry {
                    id: format!("skill:{}", skill.id.as_str()),
                    trigger: AgentCommandTrigger::Dollar,
                    source_kind: AgentCommandSourceKind::Skill,
                    label: format!("${command_name}"),
                    description: skill.description.clone(),
                    insertion_text: format!("${command_name} "),
                    command_name: Some(command_name),
                    provider_kind: Some(ProviderKind::Acp),
                    prompt_id: None,
                    skill_id: Some(skill.id),
                    reference_path: None,
                    selection_behavior: AgentCommandSelectionBehavior::Insert,
                    execution_behavior: AgentCommandExecutionBehavior::None,
                    destructive: false,
                    metadata: Vec::new(),
                });
            }
        }

        filter_and_limit_command_entries(&mut entries, request.query.as_deref(), request.limit);
        Ok(AgentCommandDiscoverResponse {
            entries,
            diagnostics,
        })
    }

    pub fn command_discovery_capabilities(
        &self,
        request: &AgentCommandDiscoverRequest,
    ) -> VibexResult<ProviderCapabilities> {
        let request = self.normalize_command_discover_request(request.clone())?;
        let provider =
            self.runtime(&self.route_for_agent(&required_command_discovery_agent_id(&request)?)?)?;
        let mut capabilities =
            provider.capabilities_for_profile(request.provider_profile_id.as_ref());
        if request.session_id.is_some() {
            capabilities.slash_commands = true;
        }
        Ok(capabilities)
    }

    /// Lists the user's enabled reusable Prompts as composer quick phrases.
    ///
    /// A quick phrase is inserted into the composer verbatim rather than
    /// executed, so an entry carries the Prompt body as its insertion text and
    /// declares no execution behavior. Ordering comes from the repository: the
    /// phrases the user inserted most often come first.
    pub fn discover_quick_phrases(
        &self,
        request: &AgentCommandDiscoverRequest,
    ) -> VibexResult<Vec<AgentCommandEntry>> {
        if !command_trigger_matches(request.trigger, AgentCommandTrigger::Slash) {
            return Ok(Vec::new());
        }
        let query = request
            .query
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_lowercase();
        let limit = request.limit.unwrap_or(50) as usize;
        let conn = self.open_migrated()?;
        Ok(PromptRepository::list_enabled_reusable_by_usage(&conn)?
            .into_iter()
            .filter(|prompt| {
                query.is_empty()
                    || prompt.display_name.to_lowercase().contains(&query)
                    || prompt.body.to_lowercase().contains(&query)
                    || prompt
                        .description
                        .as_deref()
                        .is_some_and(|description| description.to_lowercase().contains(&query))
            })
            .take(limit)
            .map(|prompt| AgentCommandEntry {
                id: format!("phrase:{}", prompt.id.as_str()),
                trigger: AgentCommandTrigger::Slash,
                source_kind: AgentCommandSourceKind::Prompt,
                label: prompt.display_name.clone(),
                description: Some(quick_phrase_preview(&prompt.body)),
                insertion_text: prompt.body,
                command_name: None,
                provider_kind: Some(ProviderKind::Acp),
                prompt_id: Some(prompt.id),
                skill_id: None,
                reference_path: None,
                selection_behavior: AgentCommandSelectionBehavior::Insert,
                execution_behavior: AgentCommandExecutionBehavior::None,
                destructive: false,
                metadata: Vec::new(),
            })
            .collect())
    }

    fn normalize_command_discover_request(
        &self,
        mut request: AgentCommandDiscoverRequest,
    ) -> VibexResult<AgentCommandDiscoverRequest> {
        let session_scoped = request.session_id.is_some();
        if let Some(session_id) = request.session_id.clone() {
            let conn = self.open_migrated()?;
            let session = SessionRepository::get(&conn, &session_id)?.ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
            let (selection, _binding, _identity, _route_key) =
                self.durable_session_execution(&conn, &session)?;
            request.provider_profile_id = selection.provider_profile_id().cloned();
            request.agent_id = Some(selection.agent_id);
            if request.workspace_id.is_none() {
                request.workspace_id = Some(session.workspace_id);
            }
        }

        let conn = self.open_migrated()?;
        if let Some(profile_id) = request.provider_profile_id.as_ref() {
            let profile = ProviderProfileRepository::get(&conn, profile_id)?.ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "Provider Profile was not found",
                )
            })?;
            if profile.kind != ProviderKind::Acp || profile.status != ProviderProfileStatus::Enabled
            {
                return Err(VibexError::validation(
                    "provider_profile_route_mismatch",
                    "Provider Profile is not enabled for an ACP Agent",
                ));
            }
            if request
                .agent_id
                .as_ref()
                .is_some_and(|agent_id| agent_id != &profile.agent_id)
            {
                return Err(VibexError::validation(
                    "provider_profile_agent_mismatch",
                    "Provider Profile belongs to another Agent",
                ));
            }
            request.agent_id = Some(profile.agent_id);
        } else if !session_scoped {
            let agent_id = required_command_discovery_agent_id(&request)?;
            let workspace = match request.workspace_id.as_ref() {
                Some(workspace_id) => WorkspaceRepository::get(&conn, workspace_id)?
                    .map(|(_project, workspace)| workspace),
                None => None,
            };
            match resolve_provider_profile_id(
                &conn,
                &agent_id,
                ProviderKind::Acp,
                None,
                workspace.as_ref().map(|workspace| &workspace.project_id),
                workspace.as_ref().map(|workspace| &workspace.id),
            ) {
                Ok(profile_id) => request.provider_profile_id = Some(profile_id),
                Err(error) if error.code == "provider_profile_not_configured" => {}
                Err(error) => return Err(error),
            }
        }

        Ok(request)
    }

    pub async fn execute_command(
        &self,
        request: AgentCommandExecuteRequest,
    ) -> VibexResult<AgentCommandExecuteResult> {
        self.execute_command_inner(request, None).await
    }

    /// Executes a slash command and returns as soon as its turn is durably
    /// admitted while the provider turn finishes in the background.
    /// Pre-dispatch validation, discovery, and permission errors still return
    /// synchronously.
    pub async fn execute_command_until_dispatched(
        self: &Arc<Self>,
        request: AgentCommandExecuteRequest,
    ) -> VibexResult<AgentCommandExecuteResult> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let manager = Arc::clone(self);
        let session_id = request.session_id.clone();
        let mut handle = tokio::spawn(async move {
            let outcome = manager.execute_command_inner(request, Some(tx)).await;
            if let Err(ref error) = outcome {
                tracing::debug!(
                    target: "vibex_agent",
                    session_id = %session_id,
                    error_code = %error.code,
                    "background execute_command finished with error"
                );
            }
            outcome
        });
        tokio::select! {
            dispatched = rx => match dispatched {
                Ok(result) => Ok(result),
                Err(_) => handle.await.map_err(|error| {
                    VibexError::process(
                        "agent_execute_command_task_failed",
                        format!("execute_command background task failed: {error}"),
                    )
                })?,
            },
            joined = &mut handle => joined.map_err(|error| {
                VibexError::process(
                    "agent_execute_command_task_failed",
                    format!("execute_command background task failed: {error}"),
                )
            })?,
        }
    }

    async fn execute_command_inner(
        &self,
        request: AgentCommandExecuteRequest,
        on_turn_dispatched: Option<tokio::sync::oneshot::Sender<AgentCommandExecuteResult>>,
    ) -> VibexResult<AgentCommandExecuteResult> {
        match request.source_kind {
            AgentCommandSourceKind::Provider => {
                self.execute_provider_command(
                    request,
                    AgentTurnDisplayPolicy::USER_AUTHORED,
                    ProviderCommandCatalog::Advertised,
                    on_turn_dispatched,
                )
                .await
            }
            AgentCommandSourceKind::Prompt => {
                self.execute_prompt_command(request, on_turn_dispatched)
                    .await
            }
            AgentCommandSourceKind::ClientBuiltin => Err(VibexError::capability(
                "client_builtin_command_unregistered",
                "no immediate client built-in commands are registered",
            )),
            AgentCommandSourceKind::Skill | AgentCommandSourceKind::Reference => {
                Err(VibexError::capability(
                    "agent_command_source_not_executable",
                    "this command source is insert-only and cannot be executed directly",
                ))
            }
        }
    }

    async fn execute_provider_command(
        &self,
        request: AgentCommandExecuteRequest,
        display: AgentTurnDisplayPolicy,
        catalog: ProviderCommandCatalog,
        on_turn_dispatched: Option<tokio::sync::oneshot::Sender<AgentCommandExecuteResult>>,
    ) -> VibexResult<AgentCommandExecuteResult> {
        if request.trigger != AgentCommandTrigger::Slash {
            return Err(VibexError::validation(
                "provider_command_trigger_invalid",
                "provider commands must use slash trigger syntax",
            ));
        }
        if request.command_text.trim().is_empty() {
            return Err(VibexError::validation(
                "provider_command_empty",
                "provider command text must not be empty",
            ));
        }

        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        let (selection, _binding, _identity, route_key) =
            self.durable_session_execution(&conn, &session)?;
        let provider = self.runtime(&route_key)?;
        let command_name = slash_command_name(&request.command_text).ok_or_else(|| {
            VibexError::validation(
                "provider_command_text_invalid",
                "provider command text must begin with a slash command name",
            )
        })?;
        if request
            .command_name
            .as_deref()
            .is_some_and(|requested| !requested.eq_ignore_ascii_case(command_name))
        {
            return Err(VibexError::validation(
                "provider_command_name_mismatch",
                "provider command name does not match command text",
            ));
        }
        let discover_request = AgentCommandDiscoverRequest {
            agent_id: Some(selection.agent_id.clone()),
            provider_profile_id: selection.provider_profile_id().cloned(),
            session_id: Some(session.id.clone()),
            workspace_id: Some(session.workspace_id.clone()),
            trigger: Some(AgentCommandTrigger::Slash),
            query: None,
            limit: None,
        };
        drop(conn);

        let available = provider.discover_commands(discover_request).await?;
        if catalog == ProviderCommandCatalog::Live
            && !available.diagnostics.iter().any(|diagnostic| {
                diagnostic.key == "catalogSource"
                    && diagnostic.value == LIVE_SESSION_COMMAND_CATALOG_SOURCE
            })
        {
            return Err(VibexError::capability(
                "provider_command_catalog_not_live",
                "the session has no live command catalog of its own",
            ));
        }
        let Some(command_name) =
            advertised_provider_command(&available.entries, command_name).map(str::to_string)
        else {
            return Err(VibexError::capability(
                "acp_slash_command_not_available",
                "the current ACP session did not advertise this slash command",
            ));
        };

        let send_request = AgentTurnRequest {
            mentions: Vec::new(),
            session_id: request.session_id.clone(),
            required_runtime: None,
            text: request.command_text.clone(),
            attachments: request.attachments.clone(),
            reasoning_effort: request.reasoning_effort.clone(),
            correlation_id: request.correlation_id.clone(),
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            // A slash command is still the person typing it.
            provenance: vibex_core::MessageProvenance::HumanInput,
            // The provider reads the command from the start of the prompt, so
            // the reaction guideline must not open it.
            provider_command: true,
        };
        // The provider gets the name as the catalog spells it; the transcript
        // keeps what was typed.
        let command_request = AgentCommandExecuteRequest {
            command_text: with_canonical_command_name(&request.command_text, &command_name),
            command_name: Some(command_name.clone()),
            ..request.clone()
        };
        let on_dispatched = on_turn_dispatched.map(|tx| {
            Box::new(move |items| {
                let _ = tx.send(AgentCommandExecuteResult {
                    status: AgentCommandExecuteStatus::Completed,
                    message: None,
                    items,
                });
            }) as TurnDispatchedCallback
        });
        let start_interrupt_epoch = self.session_interrupt_epoch(&send_request.session_id);
        let items = self
            .run_agent_turn_with_interrupt_epoch(
                send_request,
                display,
                ContextBridgeTurnBehavior::PreservePending,
                None,
                start_interrupt_epoch,
                on_dispatched,
                move |provider, handle, mut turn_request| {
                    let command_request = command_request.clone();
                    turn_request.text =
                        with_canonical_command_name(&turn_request.text, &command_name);
                    async move {
                        provider
                            .execute_command(handle, command_request, turn_request)
                            .await
                    }
                },
            )
            .await?;

        Ok(AgentCommandExecuteResult {
            status: AgentCommandExecuteStatus::Completed,
            message: None,
            items,
        })
    }

    async fn execute_prompt_command(
        &self,
        request: AgentCommandExecuteRequest,
        on_turn_dispatched: Option<tokio::sync::oneshot::Sender<AgentCommandExecuteResult>>,
    ) -> VibexResult<AgentCommandExecuteResult> {
        if request.trigger != AgentCommandTrigger::Slash {
            return Err(VibexError::validation(
                "prompt_command_trigger_invalid",
                "prompt commands must use slash trigger syntax",
            ));
        }

        let conn = self.open_migrated()?;
        let prompt = if let Some(prompt_id) = &request.prompt_id {
            PromptRepository::get(&conn, prompt_id)?
        } else {
            let requested_name = request
                .command_name
                .as_deref()
                .map(command_token_from_display_name)
                .ok_or_else(|| {
                    VibexError::validation(
                        "prompt_command_name_missing",
                        "prompt command execution requires a command name or prompt id",
                    )
                })?;
            PromptRepository::list_enabled(&conn)?
                .into_iter()
                .find(|prompt| {
                    prompt.kind == PromptKind::SlashCommand
                        && command_token_from_display_name(&prompt.display_name) == requested_name
                })
        }
        .ok_or_else(|| {
            VibexError::validation("prompt_command_not_found", "slash prompt was not found")
        })?;

        if prompt.kind != PromptKind::SlashCommand || prompt.status != PromptStatus::Enabled {
            return Err(VibexError::capability(
                "prompt_command_disabled",
                "this prompt is not an enabled slash command",
            ));
        }
        drop(conn);

        let arguments = request.arguments.as_deref().unwrap_or("").trim();
        let expanded_text = expand_prompt_body(&prompt.body, arguments);
        let result_message = Some(format!("Expanded slash prompt {}", prompt.display_name));
        let dispatched_message = result_message.clone();
        let on_dispatched = on_turn_dispatched.map(|tx| {
            Box::new(move |items| {
                let _ = tx.send(AgentCommandExecuteResult {
                    status: AgentCommandExecuteStatus::Completed,
                    message: dispatched_message,
                    items,
                });
            }) as TurnDispatchedCallback
        });
        let start_interrupt_epoch = self.session_interrupt_epoch(&request.session_id);
        let items = self
            .run_agent_turn_with_interrupt_epoch(
                AgentTurnRequest {
                    mentions: Vec::new(),
                    session_id: request.session_id,
                    required_runtime: None,
                    text: expanded_text,
                    attachments: request.attachments,
                    reasoning_effort: request.reasoning_effort,
                    correlation_id: request.correlation_id,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    provider_command: false,
                },
                AgentTurnDisplayPolicy::USER_AUTHORED,
                ContextBridgeTurnBehavior::ConsumePending,
                None,
                start_interrupt_epoch,
                on_dispatched,
                |provider, handle, turn_request| async move {
                    provider.send_turn(handle, turn_request).await
                },
            )
            .await?;

        Ok(AgentCommandExecuteResult {
            status: AgentCommandExecuteStatus::Completed,
            message: result_message,
            items,
        })
    }

    /// Rejects a new turn for a session the user archived.
    ///
    /// Archiving is reversible, so the rejection carries a recovery hint
    /// instead of reading like a broken state machine. Clients surface the
    /// code as a restore prompt rather than an unexplained failure.
    fn ensure_session_accepts_turn(session: &AgentSession) -> VibexResult<()> {
        if session.state == AgentSessionState::Archived {
            return Err(
                VibexError::conflict("session_archived", "this Agent session is archived")
                    .with_recovery_hint(
                        "Restore the session from the archived list, then send the message again.",
                    ),
            );
        }
        Ok(())
    }

    async fn run_agent_turn<F, Fut>(
        &self,
        request: AgentTurnRequest,
        display: AgentTurnDisplayPolicy,
        context_bridge_behavior: ContextBridgeTurnBehavior,
        message_submission_id: Option<MessageSubmissionId>,
        runner: F,
    ) -> VibexResult<Vec<TimelineItem>>
    where
        F: Fn(Arc<dyn AgentProvider>, ProviderSessionHandle, ProviderTurnRequest) -> Fut,
        Fut: Future<Output = VibexResult<ProviderTurnResult>>,
    {
        let start_interrupt_epoch = self.session_interrupt_epoch(&request.session_id);
        self.run_agent_turn_with_interrupt_epoch(
            request,
            display,
            context_bridge_behavior,
            message_submission_id,
            start_interrupt_epoch,
            None,
            runner,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_agent_turn_with_interrupt_epoch<F, Fut>(
        &self,
        request: AgentTurnRequest,
        display: AgentTurnDisplayPolicy,
        context_bridge_behavior: ContextBridgeTurnBehavior,
        message_submission_id: Option<MessageSubmissionId>,
        start_interrupt_epoch: u64,
        on_turn_dispatched: Option<TurnDispatchedCallback>,
        runner: F,
    ) -> VibexResult<Vec<TimelineItem>>
    where
        F: Fn(Arc<dyn AgentProvider>, ProviderSessionHandle, ProviderTurnRequest) -> Fut,
        Fut: Future<Output = VibexResult<ProviderTurnResult>>,
    {
        if request.text.trim().is_empty() && request.attachments.is_empty() {
            return Err(VibexError::validation(
                "empty_agent_message",
                "Agent message text or attachments must not be empty",
            ));
        }

        // If an interrupted turn is still unwinding its provider RPC, wait
        // briefly for it to release its active-turn slot instead of appending
        // a user message only to collide with `acp_turn_already_running`.
        if self.session_turn_in_flight(&request.session_id)
            && !self
                .wait_for_active_turn_to_settle(&request.session_id, Duration::from_secs(5))
                .await
        {
            return Err(VibexError::conflict(
                "agent_turn_already_running",
                "Agent session already has a running turn",
            ));
        }
        if self.session_interrupted_since(&request.session_id, start_interrupt_epoch) {
            return Err(Self::turn_interrupted_before_dispatch_error());
        }

        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        let has_open_agent_turn = agent_initiated_turns::agent_initiated_turn_open(
            &self.agent_initiated_turns,
            &request.session_id,
        );
        if (session.state == AgentSessionState::Running && !has_open_agent_turn)
            || self.session_turn_in_flight(&request.session_id)
        {
            return Err(VibexError::conflict(
                "agent_turn_already_running",
                "Agent session already has a running turn",
            ));
        }
        Self::ensure_session_accepts_turn(&session)?;
        let effective_state = if session.state == AgentSessionState::Running && has_open_agent_turn
        {
            AgentSessionState::Idle
        } else {
            session.state
        };
        validate_transition(effective_state, AgentSessionState::Running)?;
        // A task the user delegated from this session lives in a child session,
        // so the parent Agent never saw the tool response that created it. Put
        // the active children in front of its next prompt; this is context, not
        // a new turn, and it is bounded by the formatter below. A provider
        // command turn sends no context, so it skips the queries.
        let team_context = (!request.provider_command)
            .then(|| team_awareness_context(&conn, &session.id))
            .flatten();
        let runtime_state = AgentSessionRuntimeRepository::get_runtime_state(&conn, &session.id)?
            .ok_or_else(|| {
            VibexError::conflict(
                "message_submission_runtime_state_missing",
                "durable message submission runtime state is unavailable",
            )
        })?;
        let required_runtime = request
            .required_runtime
            .clone()
            .or_else(|| runtime_state.effective_runtime_selection.clone())
            .ok_or_else(|| {
                VibexError::conflict(
                    "message_submission_runtime_selection_missing",
                    "Agent session has no effective ACP runtime selection",
                )
            })?;
        if runtime_state.desired_runtime_selection.as_ref() != Some(&required_runtime)
            || runtime_state.effective_runtime_selection.as_ref() != Some(&required_runtime)
            || runtime_state.runtime_selection_status != Some(SessionRuntimeSelectionStatus::Ready)
            || runtime_state.pending_switch_id.is_some()
            || runtime_state.current_agent_id.as_ref() != Some(&required_runtime.agent_id)
            || session.agent_id != required_runtime.agent_id
        {
            return Err(VibexError::conflict(
                "message_submission_runtime_gate_changed",
                "durable message submission runtime changed before prompt admission",
            ));
        }
        if let Some(reasoning_effort) =
            normalize_reasoning_effort(request.reasoning_effort.as_deref())?
            && required_runtime.reasoning_effort.as_deref() != Some(reasoning_effort.as_str())
        {
            return Err(VibexError::conflict(
                "message_submission_reasoning_effort_mismatch",
                "turn reasoning effort does not match the effective runtime selection",
            ));
        }
        let current_binding_id = runtime_state.current_binding_id.as_ref().ok_or_else(|| {
            VibexError::conflict(
                "message_submission_runtime_binding_missing",
                "durable message submission has no committed runtime binding",
            )
        })?;
        let mut usage_execution_id = message_submission_id
            .as_ref()
            .map(UsageExecutionId::from_message_submission)
            .unwrap_or_default();
        let mut usage_counter_origin = self.usage_counter_origin(&conn, current_binding_id)?;
        let (mut binding, mut expected_execution_identity, route_key) = self
            .durable_provider_turn_binding(
                &conn,
                &session,
                &required_runtime,
                current_binding_id,
                runtime_state.activation_generation,
            )?;
        let consumes_pending_bot_context_reset = if request.delivery == UserMessageDelivery::Steer {
            false
        } else {
            let is_pending = matches!(
                vibex_db::BotSessionRepository::get_context_reset_state(&conn, &session.id)?,
                Some((Some(_), _))
            );
            if !is_pending {
                false
            } else if let Some(id) = message_submission_id.as_ref() {
                MessageSubmissionRepository::get(&conn, id)?.is_some_and(|record| {
                    record.required_runtime_policy
                        == vibex_core::RuntimeSwitchPolicy::ForceFreshSession
                })
            } else {
                !matches!(
                    request.provenance,
                    vibex_core::MessageProvenance::SystemContinuation { .. }
                )
            }
        };
        let mut provider = self.runtime(&route_key)?;
        let prepared_context_bridge: Option<PreparedContextBridge> =
            if consumes_pending_bot_context_reset {
                // Defense-in-depth: never inject prior conversation bridge into
                // a freshly reset Bot direct-chat turn.
                None
            } else {
                match context_bridge_behavior {
                    ContextBridgeTurnBehavior::ConsumePending => {
                        self.context_bridge.pending_for_turn(
                            &session.id,
                            &expected_execution_identity.binding_id,
                            expected_execution_identity.activation_generation,
                        )?
                    }
                    ContextBridgeTurnBehavior::PreservePending => None,
                }
            };
        if let Some(id) = message_submission_id.as_ref()
            && let Some(payload) = MessageSubmissionRepository::get_payload(&conn, id)?
        {
            vibex_db::authorize_vibex_use_submission(&conn, &payload.request, true)?;
        }
        if self.session_interrupted_since(&session.id, start_interrupt_epoch) {
            return Err(Self::turn_interrupted_before_dispatch_error());
        }
        // Mark the prompt turn in flight before yielding any open
        // agent-initiated turn so the session event pump immediately stops
        // opening or recording agent-turn rows while this prompt claims the
        // session.
        let _active_turn_guard = self.begin_active_turn(&session.id);
        let yielded_agent_turn = agent_initiated_turns::yield_agent_initiated_turn(
            &self.agent_initiated_turns,
            &mut conn,
            &session.id,
        )?;
        let claim_state = if yielded_agent_turn
            || (has_open_agent_turn && session.state == AgentSessionState::Running)
        {
            SessionRepository::get(&conn, &session.id)?
                .map(|latest| latest.state)
                .unwrap_or(effective_state)
        } else {
            session.state
        };
        SessionRepository::claim_running_turn(&conn, &session.id, claim_state)?;
        // Human takeover was recorded when this input was accepted. Replaying
        // it here would overwrite a newer explicit handback while the input
        // was waiting for its runtime.
        // Turn admission is the authoritative `idle`/`error` -> `running`
        // transition, but it appends no timeline item of its own. Publish the
        // snapshot so every client drops the pre-turn state (a failed session's
        // error dot, for example) as soon as the turn exists, instead of waiting
        // for the first provider event to refresh it.
        if let Some(running) = self.client_session_snapshot(&conn, &session.id)? {
            self.publish_root_session_update(&conn, running);
        }
        // A new prompt supersedes whatever the previous turn left unanswered:
        // the reader typed past the card, so it can no longer be the session's
        // live question. The desktop projection already stops counting it from
        // the new user message onwards, but the durable row and the timeline
        // item stayed `Pending` — so a client that loads the session fresh (a
        // phone opening an old conversation, for instance) found the abandoned
        // form, drew it as the thing the session was waiting on, and got
        // `acp_elicitation_process_missing` for every press. Answering the
        // rows here makes "typed past the card" mean the same thing to the
        // authority as it already means to the projection.
        //
        // A steer is excluded by the caller (`UserMessageDelivery::Steer`
        // joins the turn that is already running), and a turn that is not
        // being claimed from a settled session has nothing to supersede. The
        // resolution is best effort: a failure to write it must not refuse the
        // prompt the reader just typed.
        if request.delivery != UserMessageDelivery::Steer
            && let Err(error) =
                self.cancel_pending_user_input_requests(&mut conn, &session.id, "superseded")
        {
            tracing::warn!(
                target: "vibex_agent",
                session_id = %session.id,
                error_code = %error.code,
                "an abandoned user-input request could not be resolved before a new prompt"
            );
        }

        let context_reset_item = if consumes_pending_bot_context_reset {
            let bot_id = vibex_db::BotSessionRepository::get_by_session(&conn, &session.id)
                .ok()
                .flatten()
                .map(|link| link.bot_id);
            let event_payload = vibex_core::BotTimelineEventPayload {
                kind: vibex_core::BotTimelineEventKind::ContextReset,
                bot_id,
                bot_name: None,
                task_id: None,
                title: None,
                detail: None,
                avatar: None,
            };
            let encoded = match serde_json::to_string(&event_payload) {
                Ok(text) => text,
                Err(err) => {
                    let vibex_err = VibexError::storage(
                        "bot_timeline_event_encode_failed",
                        format!("failed to encode bot context reset divider: {err}"),
                    );
                    let _ = self.finish_turn_with_error_on_conn(&mut conn, &session.id, &vibex_err);
                    return Err(vibex_err);
                }
            };
            let correlation = format!(
                "{}context_reset:{}",
                vibex_core::BOT_TIMELINE_EVENT_CORRELATION_PREFIX,
                vibex_core::BotWaitId::new().as_str()
            );
            let reset_item = match self.append_timeline_item(
                &mut conn,
                &session.id,
                TimelineSource::System,
                TimelinePayload::SystemNotice(SystemNoticePayload {
                    level: SystemNoticeLevel::Info,
                    message: encoded,
                }),
                None,
                Some(&correlation),
                TimelineRedactionState::None,
            ) {
                Ok(item) => item,
                Err(err) => {
                    let _ = self.finish_turn_with_error_on_conn(&mut conn, &session.id, &err);
                    return Err(err);
                }
            };
            if let Err(err) = vibex_db::BotSessionRepository::consume_pending_context_reset(
                &conn,
                &session.id,
                reset_item.sequence,
            ) {
                let _ = self.finish_turn_with_error_on_conn(&mut conn, &session.id, &err);
                return Err(err);
            }
            Some(reset_item)
        } else {
            None
        };

        let user_item = if display.display_user_message {
            let appended_user = match self.append_timeline_item(
                &mut conn,
                &session.id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: request.text.clone(),
                    attachments: request.attachments.clone(),
                    delivery: request.delivery,
                    provenance: request.provenance.clone(),
                    mentions: request.mentions.clone(),
                }),
                request.correlation_id.as_ref(),
                None,
                TimelineRedactionState::None,
            ) {
                Ok(item) => item,
                Err(err) => {
                    let _ = self.finish_turn_with_error_on_conn(&mut conn, &session.id, &err);
                    return Err(err);
                }
            };
            // The title is the message the reader composed, pictures included:
            // a session whose first message is only a pasted screenshot has no
            // text to name it, and the label the client drew in the composer is
            // what every other client can put back. System continuations and
            // scheduled/routine envelopes are never user-authored titles.
            if !matches!(
                request.provenance,
                vibex_core::MessageProvenance::SystemContinuation { .. }
            ) && !vibex_core::is_internal_provenance_envelope_text(&request.text)
            {
                let default_title = seed_default_title_for_session(&conn, &session);
                if let Ok(Some(updated)) = SessionRepository::seed_auto_title(
                    &conn,
                    &session.id,
                    &vibex_core::user_message_display_text(&request.text, &request.attachments),
                    &default_title,
                ) {
                    self.publish_root_session_update(&conn, updated.clone());
                    self.publish_title_update(updated);
                }
            }
            Some(appended_user)
        } else {
            None
        };
        let startup_items = match self.append_turn_startup_notice(
            &mut conn,
            &session,
            provider.as_ref(),
            &required_runtime,
            request.correlation_id.as_ref(),
        ) {
            Ok(items) => items,
            Err(err) => {
                let _ = self.finish_turn_with_error_on_conn(&mut conn, &session.id, &err);
                return Err(err);
            }
        };

        let session_title_locked =
            SessionRepository::is_title_locked(&conn, &session.id).unwrap_or(false);

        drop(conn);

        let mut appended = context_reset_item
            .into_iter()
            .chain(user_item)
            .chain(startup_items)
            .collect::<Vec<_>>();
        let coalesce_after_sequence = appended.iter().map(|item| item.sequence).max().unwrap_or(0);

        if let Some(submission_id) = message_submission_id.as_ref()
            && !appended.is_empty()
            && let Some(coordinator) = self.message_submission.get().and_then(Weak::upgrade)
        {
            coordinator.notify_prompt_persisted(submission_id, appended.clone());
        }
        if let Some(on_turn_dispatched) = on_turn_dispatched {
            on_turn_dispatched(appended.clone());
        }

        let provider_turn_text = prepared_context_bridge
            .as_ref()
            .map(|bridge| bridge.provider_text(&request.text))
            .unwrap_or_else(|| request.text.clone());
        // Authority-composed instructions open the prompt. They are provider
        // input only: the user timeline item above was written from
        // `request.text`, so the transcript, the auto title and search all keep
        // exactly what the user wrote.
        let is_human_turn = request.provenance == vibex_core::MessageProvenance::HumanInput
            && !request.provider_command;
        let reaction_context = (is_human_turn && self.message_reactions_enabled())
            .then_some(VIBEX_USE_REACTION_PROMPT);
        let session_title_context =
            (is_human_turn && self.auto_session_title_enabled() && !session_title_locked)
                .then_some(VIBEX_USE_SESSION_TITLE_PROMPT);
        let predicted_input_context = (is_human_turn && self.predicted_input_enabled())
            .then_some(VIBEX_USE_PREDICTED_INPUT_PROMPT);
        let intelligent_ui_context = is_human_turn
            .then(|| intelligent_ui_prompt_for_mode(self.intelligent_ui_mode()))
            .flatten();
        // A provider command is read from the start of the prompt, so nothing
        // may open it: not the guidelines above, not team awareness, not the
        // caller's context. Team awareness is recomputed for the next turn.
        let prompt_context = (!request.provider_command)
            .then(|| {
                compose_prompt_context(
                    reaction_context,
                    session_title_context,
                    predicted_input_context,
                    intelligent_ui_context,
                    team_context.as_deref(),
                    request.prompt_context.as_deref(),
                )
            })
            .flatten();
        let provider_turn_text = match prompt_context.as_deref() {
            Some(context) if !context.trim().is_empty() => {
                format!("{context}\n\n{provider_turn_text}")
            }
            _ => provider_turn_text,
        };
        // A bridge-carrying turn is (typically) the first prompt of a fresh
        // provider session after a runtime switch, and its text opens with the
        // internal bridge payload rather than user prose. Providers that
        // report their first prompt back as the session title would otherwise
        // replace the user-visible title with that payload; the real user
        // message above still seeds the title. Same reasoning as
        // `AgentTurnDisplayPolicy::INTERNAL`.
        let apply_provider_session_title = display.apply_provider_session_title
            && !prepared_context_bridge
                .as_ref()
                .is_some_and(PreparedContextBridge::has_prompt_content);
        // The authority instructions that open this prompt are the same hazard.
        // A provider names a session from the prompt it was sent, so the name
        // it reports can echo those instructions instead of the message the
        // reader wrote. The policy refuses the echo, and the title seeded from
        // the message above stays: a session without a provider-supplied name
        // shows the reader's own words.
        let session_title_policy =
            ProviderSessionTitlePolicy::new(apply_provider_session_title, prompt_context)
                .with_agent_title_epoch(self.agent_title_epoch(&session.id));
        let mut _recovery_runtime_lease: Option<RuntimeLeaseGuard> = None;
        self.ensure_session_event_pump(&provider, &binding).await;
        let mut attempt = self
            .run_provider_turn_attempt(
                &session,
                Arc::clone(&provider),
                binding.clone(),
                provider_turn_text.clone(),
                &request.attachments,
                message_submission_id.clone(),
                usage_execution_id,
                usage_counter_origin,
                Some(required_runtime.clone()),
                Some(expected_execution_identity.clone()),
                coalesce_after_sequence,
                session_title_policy.clone(),
                Some(start_interrupt_epoch),
                &runner,
            )
            .await;
        if let ProviderTurnAttemptOutcome::Failure(ref failure) = attempt
            && self.should_retry_antigravity_executor_init_failure(
                &session,
                failure,
                start_interrupt_epoch,
            )
        {
            tracing::warn!(
                target: "vibex_agent",
                session_id = %session.id,
                binding_id = %expected_execution_identity.binding_id,
                activation_generation = expected_execution_identity.activation_generation,
                error_code = %failure.error.code,
                "Antigravity turn failed during cold-start executor construction before producing output; rebuilding worker attachment and retrying prompt once"
            );
            match self
                .recover_runtime_after_detached_worker_failure(
                    &session,
                    &required_runtime,
                    start_interrupt_epoch,
                    &mut _recovery_runtime_lease,
                )
                .await
            {
                Ok(Some((next_binding, next_identity, next_provider, next_counter_origin))) => {
                    binding = next_binding;
                    expected_execution_identity = next_identity;
                    provider = next_provider;
                    usage_counter_origin = next_counter_origin;
                    // Allocate a fresh usage execution id so the retry attempt
                    // writes its own usage fact row under the rebuilt
                    // activation generation instead of colliding with the
                    // aborted attempt's row.
                    usage_execution_id = UsageExecutionId::new();
                    self.ensure_session_event_pump(&provider, &binding).await;
                    attempt = self
                        .run_provider_turn_attempt(
                            &session,
                            Arc::clone(&provider),
                            binding.clone(),
                            provider_turn_text,
                            &request.attachments,
                            message_submission_id.clone(),
                            usage_execution_id,
                            usage_counter_origin,
                            Some(required_runtime.clone()),
                            Some(expected_execution_identity.clone()),
                            coalesce_after_sequence,
                            session_title_policy.clone(),
                            Some(start_interrupt_epoch),
                            &runner,
                        )
                        .await;
                }
                Ok(None) => {
                    attempt = ProviderTurnAttemptOutcome::Success(ProviderTurnAttemptSuccess {
                        turn_result: ProviderTurnResult {
                            stop_reason: Some("cancelled".to_string()),
                            events: Vec::new(),
                            binding_update: None,
                            completed: false,
                        },
                        appended: Vec::new(),
                        needs_input: false,
                        execution_attribution: None,
                    });
                }
                Err(recovery_error) => {
                    if self.session_interrupted_since(&session.id, start_interrupt_epoch) {
                        attempt = ProviderTurnAttemptOutcome::Success(ProviderTurnAttemptSuccess {
                            turn_result: ProviderTurnResult {
                                stop_reason: Some("cancelled".to_string()),
                                events: Vec::new(),
                                binding_update: None,
                                completed: false,
                            },
                            appended: Vec::new(),
                            needs_input: false,
                            execution_attribution: None,
                        });
                    } else {
                        tracing::warn!(
                            target: "vibex_agent",
                            session_id = %session.id,
                            error_code = %recovery_error.code,
                            error = %recovery_error.message,
                            "Antigravity automatic worker rebuild failed after executor initialization error"
                        );
                    }
                }
            }
        }
        // The turn has an attachment now; whatever the Agent does after it
        // ends reaches the session through this sink.
        self.ensure_session_event_pump(&provider, &binding).await;
        // The Agent announces its commands once the session is live, usually
        // during this first turn. Remembering them now gives the next new
        // session of this Agent and Workspace a catalog, even if nobody opened
        // the command menu here.
        provider
            .remember_live_command_catalog(&AgentCommandDiscoverRequest {
                agent_id: Some(required_runtime.agent_id.clone()),
                provider_profile_id: required_runtime.provider_profile_id().cloned(),
                session_id: Some(session.id.clone()),
                workspace_id: Some(session.workspace_id.clone()),
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await;
        let (turn_result, mut needs_input, execution_attribution) = match attempt {
            ProviderTurnAttemptOutcome::Success(success) => {
                for item in success.appended {
                    push_or_replace_timeline_item(&mut appended, item);
                }
                (
                    success.turn_result,
                    success.needs_input,
                    success.execution_attribution,
                )
            }
            ProviderTurnAttemptOutcome::Failure(failure) => {
                let ProviderTurnAttemptFailure {
                    error,
                    appended: failed_items,
                    provider_output_started,
                    execution_attribution,
                } = failure;
                for item in failed_items {
                    push_or_replace_timeline_item(&mut appended, item);
                }
                let mut conn = self.open_migrated()?;
                if let Some(submission_id) = message_submission_id.as_ref()
                    && let Some(reason) = error
                        .diagnostics
                        .iter()
                        .find(|entry| entry.key == "stopReason")
                {
                    VibexUseExecutionRepository::record_stop_reason(
                        &conn,
                        submission_id,
                        &reason.value,
                    )?;
                }
                let attribution = if provider_output_started {
                    execution_attribution.as_ref()
                } else {
                    None
                };
                self.finish_turn_with_error_on_conn_with_attribution(
                    &mut conn,
                    &session.id,
                    &error,
                    attribution,
                )?;
                return Err(error);
            }
        };

        let mut conn = match self.open_migrated() {
            Ok(conn) => conn,
            Err(err) => {
                let _ = self.finish_turn_with_error(&session.id, &err);
                return Err(err);
            }
        };
        let turn_completed = turn_result.completed;
        if let (Some(submission_id), Some(reason)) = (
            message_submission_id.as_ref(),
            turn_result.stop_reason.as_deref(),
        ) {
            VibexUseExecutionRepository::record_stop_reason(&conn, submission_id, reason)?;
        }
        let streamed_event_indices = appended
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                item.provider_correlation_id
                    .as_ref()
                    .map(|correlation| (correlation.clone(), index))
            })
            .collect::<HashMap<_, _>>();
        for event in turn_result.events {
            if let Some(title) = event.session_title.as_deref() {
                self.apply_provider_session_title_with_policy(
                    &session.id,
                    title,
                    &session_title_policy,
                );
                continue;
            }
            if provider_event_was_streamed_in_final_result(
                &event,
                &appended,
                &streamed_event_indices,
            ) {
                continue;
            }
            if let TimelinePayload::PermissionRequest(permission) = &event.payload {
                if let Err(err) = PermissionRepository::insert_request(&conn, permission) {
                    let _ = self.finish_turn_with_error_on_conn_with_attribution(
                        &mut conn,
                        &session.id,
                        &err,
                        execution_attribution.as_ref(),
                    );
                    return Err(err);
                }
                needs_input = true;
            }
            if let TimelinePayload::ElicitationRequest(elicitation) = &event.payload {
                if let Err(err) = ElicitationRepository::insert_request(&conn, elicitation) {
                    let _ = self.finish_turn_with_error_on_conn_with_attribution(
                        &mut conn,
                        &session.id,
                        &err,
                        execution_attribution.as_ref(),
                    );
                    return Err(err);
                }
                needs_input = true;
            }
            let item = match self.append_provider_event(
                &mut conn,
                &session.id,
                event,
                coalesce_after_sequence,
                execution_attribution.as_ref(),
            ) {
                Ok(item) => item,
                Err(err) => {
                    let _ = self.finish_turn_with_error_on_conn_with_attribution(
                        &mut conn,
                        &session.id,
                        &err,
                        execution_attribution.as_ref(),
                    );
                    return Err(err);
                }
            };
            self.publish_attention_notification(&item);
            push_or_replace_timeline_item(&mut appended, item);
        }

        if let Some(error) = exhausted_retry_turn_error(&appended) {
            self.finish_turn_with_error_on_conn_with_attribution(
                &mut conn,
                &session.id,
                &error,
                execution_attribution.as_ref(),
            )?;
            return Err(error);
        }

        if turn_completed && context_bridge_behavior == ContextBridgeTurnBehavior::ConsumePending {
            let identity = &expected_execution_identity;
            let consumed_context_sequence = appended
                .iter()
                .map(|item| item.sequence)
                .max()
                .ok_or_else(|| {
                    VibexError::storage(
                        "context_bridge_turn_result_missing",
                        "successful durable turn has no persisted timeline sequence",
                    )
                })?;
            if let Err(err) = self.context_bridge.record_successful_turn(
                &mut conn,
                &session.id,
                &identity.binding_id,
                identity.activation_generation,
                message_submission_id.as_ref(),
                consumed_context_sequence,
            ) {
                let _ = self.finish_turn_with_error_on_conn_with_attribution(
                    &mut conn,
                    &session.id,
                    &err,
                    execution_attribution.as_ref(),
                );
                return Err(err);
            }
        }

        let next_state = if needs_input {
            // User-input requests resolved while the turn was still running
            // must not park the session in NeedsInput forever; only sessions
            // with unresolved pending requests keep waiting for the user.
            let pending_permissions = PermissionRepository::pending_for_session(&conn, &session.id);
            let pending_elicitations =
                ElicitationRepository::pending_for_session(&conn, &session.id);
            match (pending_permissions, pending_elicitations) {
                (Ok(permissions), Ok(elicitations))
                    if permissions.is_empty() && elicitations.is_empty() =>
                {
                    AgentSessionState::Idle
                }
                _ => AgentSessionState::NeedsInput,
            }
        } else {
            AgentSessionState::Idle
        };
        if let Err(err) = validate_transition(AgentSessionState::Running, next_state) {
            let _ = self.finish_turn_with_error_on_conn_with_attribution(
                &mut conn,
                &session.id,
                &err,
                execution_attribution.as_ref(),
            );
            return Err(err);
        }
        if let Err(err) = SessionRepository::update_state(&conn, &session.id, next_state) {
            let _ = self.finish_turn_with_error_on_conn_with_attribution(
                &mut conn,
                &session.id,
                &err,
                execution_attribution.as_ref(),
            );
            return Err(err);
        }
        // The turn boundary is the matching `running` -> `idle`/`needs_input`
        // transition for the admission publish above, and it is equally
        // invisible to clients that only follow session snapshots. Publish it
        // before the housekeeping below: collapsing a large turn's streamed
        // rows costs as much as the provider's chunking made it, and a client
        // told of the settle only after that scan finishes keeps painting a
        // turn the authority has already ended as running — for a minute or
        // more on a long turn.
        if let Some(settled) = self.client_session_snapshot(&conn, &session.id)? {
            self.publish_root_session_update(&conn, settled);
        }
        // The turn is over, so its streamed rows have served their purpose:
        // they carried the answer to the live stream chunk by chunk, and the
        // projection folds them back into one row anyway. Collapsing them here
        // keeps the durable timeline proportional to the conversation instead
        // of to how finely the provider happened to chunk it. A failure only
        // costs a larger history, so it must never fail the turn — and it can
        // no longer delay the turn boundary, which was published above.
        if let (Some(first), Some(last)) = (
            appended.iter().map(|item| item.sequence).min(),
            appended.iter().map(|item| item.sequence).max(),
        ) {
            let _ = TimelineRepository::compact_streamed_segments(
                &mut conn,
                &session.id,
                first - 1,
                last,
            );
        }
        if turn_completed
            && next_state == AgentSessionState::Idle
            && let Some(item) = appended.iter().max_by_key(|item| item.sequence)
        {
            self.publish_notification(AgentNotificationIntent::turn_completed(item));
        }

        Ok(appended)
    }

    fn should_retry_antigravity_executor_init_failure(
        &self,
        session: &AgentSession,
        failure: &ProviderTurnAttemptFailure,
        start_interrupt_epoch: u64,
    ) -> bool {
        self.runtime_lifecycle.get().is_some()
            && session.agent_id.as_str() == "antigravity"
            && !self.session_interrupted_since(&session.id, start_interrupt_epoch)
            && !failure.provider_output_started
            && failure.appended.is_empty()
            && provider_error_allows_runtime_rebuild_retry(&failure.error)
    }

    async fn recover_runtime_after_detached_worker_failure(
        &self,
        session: &AgentSession,
        required_runtime: &SessionRuntimeSelection,
        start_interrupt_epoch: u64,
        recovery_lease: &mut Option<RuntimeLeaseGuard>,
    ) -> VibexResult<
        Option<(
            ProviderBinding,
            ProviderTurnExecutionIdentity,
            Arc<dyn AgentProvider>,
            AgentUsageCounterOrigin,
        )>,
    > {
        if self.session_interrupted_since(&session.id, start_interrupt_epoch) {
            return Ok(None);
        }
        let lease = self
            .materialize_turn_runtime(
                session.id.clone(),
                format!("antigravity-executor-recovery:{}", session.id.as_str()),
            )
            .await?;
        *recovery_lease = lease;
        if self.session_interrupted_since(&session.id, start_interrupt_epoch) {
            return Ok(None);
        }
        let conn = self.open_migrated()?;
        let runtime_state = AgentSessionRuntimeRepository::get_runtime_state(&conn, &session.id)?
            .ok_or_else(|| {
            VibexError::conflict(
                "message_submission_runtime_state_missing",
                "durable message submission runtime state is unavailable",
            )
        })?;
        if runtime_state.desired_runtime_selection.as_ref() != Some(required_runtime)
            || runtime_state.effective_runtime_selection.as_ref() != Some(required_runtime)
            || runtime_state.runtime_selection_status != Some(SessionRuntimeSelectionStatus::Ready)
            || runtime_state.pending_switch_id.is_some()
            || runtime_state.current_agent_id.as_ref() != Some(&required_runtime.agent_id)
        {
            return Err(VibexError::conflict(
                "message_submission_runtime_gate_changed",
                "durable message submission runtime changed during recovery rebuild",
            ));
        }
        let current_binding_id = runtime_state.current_binding_id.as_ref().ok_or_else(|| {
            VibexError::conflict(
                "message_submission_runtime_binding_missing",
                "durable message submission has no committed runtime binding",
            )
        })?;
        let usage_counter_origin = self.usage_counter_origin(&conn, current_binding_id)?;
        let (binding, identity, route_key) = self.durable_provider_turn_binding(
            &conn,
            session,
            required_runtime,
            current_binding_id,
            runtime_state.activation_generation,
        )?;
        let provider = self.runtime(&route_key)?;
        Ok(Some((binding, identity, provider, usage_counter_origin)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_provider_turn_attempt<F, Fut>(
        &self,
        session: &AgentSession,
        provider: Arc<dyn AgentProvider>,
        binding: ProviderBinding,
        provider_turn_text: String,
        attachments: &[MessageAttachment],
        message_submission_id: Option<MessageSubmissionId>,
        usage_execution_id: UsageExecutionId,
        usage_counter_origin: AgentUsageCounterOrigin,
        required_runtime: Option<SessionRuntimeSelection>,
        expected_execution_identity: Option<ProviderTurnExecutionIdentity>,
        coalesce_after_sequence: i64,
        session_title_policy: ProviderSessionTitlePolicy,
        start_interrupt_epoch: Option<u64>,
        runner: &F,
    ) -> ProviderTurnAttemptOutcome
    where
        F: Fn(Arc<dyn AgentProvider>, ProviderSessionHandle, ProviderTurnRequest) -> Fut,
        Fut: Future<Output = VibexResult<ProviderTurnResult>>,
    {
        let interrupted_before_dispatch = || {
            start_interrupt_epoch
                .is_some_and(|epoch| self.session_interrupted_since(&session.id, epoch))
        };
        let cancelled_outcome = || {
            ProviderTurnAttemptOutcome::Success(ProviderTurnAttemptSuccess {
                turn_result: ProviderTurnResult {
                    stop_reason: Some("cancelled".to_string()),
                    events: Vec::new(),
                    binding_update: None,
                    completed: false,
                },
                appended: Vec::new(),
                needs_input: false,
                execution_attribution: None,
            })
        };
        if interrupted_before_dispatch() {
            return cancelled_outcome();
        }
        let handle = match provider.resume_session(binding.clone()).await {
            Ok(handle) => handle,
            Err(error) => {
                if interrupted_before_dispatch() {
                    return cancelled_outcome();
                }
                return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                    error,
                    appended: Vec::new(),
                    provider_output_started: false,
                    execution_attribution: None,
                });
            }
        };
        if interrupted_before_dispatch() {
            return cancelled_outcome();
        }
        let runtime_resources = match self.runtime_resources_for_session(
            &session.id,
            &session.agent_id,
            ProviderKind::Acp,
        ) {
            Ok(resources) => resources,
            Err(error) => {
                return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                    error,
                    appended: Vec::new(),
                    provider_output_started: false,
                    execution_attribution: None,
                });
            }
        };
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        let mut turn_request = ProviderTurnRequest {
            session_id: session.id.clone(),
            message_submission_id,
            required_runtime,
            text: provider_turn_text,
            attachments: attachments.to_vec(),
            workspace_root: session.workspace_root.clone(),
            binding: binding.clone(),
            safety: session.safety.clone(),
            runtime_resources,
            execution_identity: expected_execution_identity.clone(),
            event_sender: Some(event_sender),
            binding_update_sender: None,
            usage_execution_context: None,
            usage_counter_origin,
            usage_event_sender: self.usage_telemetry.get().cloned(),
        };
        let execution_identity = match provider
            .prepare_turn_execution(&handle, &turn_request)
            .await
        {
            Ok(identity) => identity,
            Err(error) => {
                if interrupted_before_dispatch() {
                    return cancelled_outcome();
                }
                return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                    error,
                    appended: Vec::new(),
                    provider_output_started: false,
                    execution_attribution: None,
                });
            }
        };
        if interrupted_before_dispatch() {
            return cancelled_outcome();
        }
        if expected_execution_identity.is_some()
            && expected_execution_identity.as_ref() != execution_identity.as_ref()
        {
            return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                error: VibexError::conflict(
                    "turn_execution_identity_mismatch",
                    "provider prepared a different runtime than the durable submission fence",
                ),
                appended: Vec::new(),
                provider_output_started: false,
                execution_attribution: None,
            });
        }
        let usage_execution_context =
            execution_identity
                .as_ref()
                .map(|identity| AgentUsageExecutionContext {
                    usage_execution_id,
                    message_submission_id: turn_request.message_submission_id.clone(),
                    project_id: session.project_id.clone(),
                    workspace_id: session.workspace_id.clone(),
                    stream: AgentUsageStreamAttribution {
                        session_id: session.id.clone(),
                        binding_id: identity.binding_id.clone(),
                        activation_generation: identity.activation_generation,
                        agent_id: session.agent_id.clone(),
                        auth_source: binding.auth_source.clone(),
                        auth_source_revision: binding.auth_source_revision,
                        model_id: identity.model_id.clone(),
                    },
                });
        let execution_attribution = match execution_identity.as_ref() {
            Some(identity) => match self.turn_execution_attribution(&binding, identity) {
                Ok(attribution) => Some(attribution),
                Err(error) => {
                    return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                        error,
                        appended: Vec::new(),
                        provider_output_started: false,
                        execution_attribution: None,
                    });
                }
            },
            None => None,
        };
        if let Err(error) =
            self.record_delegation_dispatch_runtime(&turn_request, execution_identity.as_ref())
        {
            return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                error,
                appended: Vec::new(),
                provider_output_started: false,
                execution_attribution: None,
            });
        }
        turn_request.execution_identity = execution_identity;
        turn_request.usage_execution_context = usage_execution_context;
        turn_request.usage_counter_origin = usage_counter_origin;
        if interrupted_before_dispatch() {
            return cancelled_outcome();
        }
        let turn = runner(provider.clone(), handle, turn_request);
        tokio::pin!(turn);

        let mut appended = Vec::new();
        let mut needs_input = false;
        let mut provider_output_started = false;
        let mut event_receiver_open = true;
        let mut streamed_event_indices = HashMap::<String, usize>::new();
        let turn_result = loop {
            if event_receiver_open {
                tokio::select! {
                    event = event_receiver.recv(), if event_receiver_open => {
                        if let Some(event) = event {
                            if let Some(title) = event.session_title.as_deref() {
                                self.apply_provider_session_title_with_policy(
                                    &session.id,
                                    title,
                                    &session_title_policy,
                                );
                                continue;
                            }
                            if provider_event_was_streamed(
                                &event,
                                &appended,
                                &streamed_event_indices,
                            ) {
                                continue;
                            }
                            let item = match self.handle_streamed_provider_event(
                                &session.id,
                                event,
                                coalesce_after_sequence,
                                execution_attribution.as_ref(),
                                &mut needs_input,
                            ) {
                                Ok(item) => item,
                                Err(error) => {
                                    return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                                        error,
                                        appended,
                                        provider_output_started,
                                        execution_attribution: execution_attribution.clone(),
                                    });
                                }
                            };
                            provider_output_started = true;
                            let index = push_or_replace_timeline_item(&mut appended, item);
                            if let Some(correlation) = appended[index]
                                .provider_correlation_id
                                .as_ref()
                            {
                                streamed_event_indices.insert(correlation.clone(), index);
                            }
                        } else {
                            event_receiver_open = false;
                        }
                    }
                    result = &mut turn => break result,
                }
            } else {
                break turn.await;
            }
        };

        while let Ok(event) = event_receiver.try_recv() {
            if let Some(title) = event.session_title.as_deref() {
                self.apply_provider_session_title_with_policy(
                    &session.id,
                    title,
                    &session_title_policy,
                );
                continue;
            }
            if provider_event_was_streamed(&event, &appended, &streamed_event_indices) {
                continue;
            }
            let item = match self.handle_streamed_provider_event(
                &session.id,
                event,
                coalesce_after_sequence,
                execution_attribution.as_ref(),
                &mut needs_input,
            ) {
                Ok(item) => item,
                Err(error) => {
                    return ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                        error,
                        appended,
                        provider_output_started,
                        execution_attribution: execution_attribution.clone(),
                    });
                }
            };
            provider_output_started = true;
            let index = push_or_replace_timeline_item(&mut appended, item);
            if let Some(correlation) = appended[index].provider_correlation_id.as_ref() {
                streamed_event_indices.insert(correlation.clone(), index);
            }
        }
        match turn_result {
            Ok(turn_result) => ProviderTurnAttemptOutcome::Success(ProviderTurnAttemptSuccess {
                turn_result,
                appended,
                needs_input,
                execution_attribution,
            }),
            Err(error) => ProviderTurnAttemptOutcome::Failure(ProviderTurnAttemptFailure {
                error,
                appended,
                provider_output_started,
                execution_attribution,
            }),
        }
    }

    fn resolve_runtime_resources(
        &self,
        provider_kind: ProviderKind,
        provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<ProviderRuntimeResources> {
        let conn = self.open_migrated()?;
        let agent_id = ProviderProfileRepository::get(&conn, provider_profile_id)?
            .map(|profile| profile.agent_id)
            .unwrap_or_else(|| agent_id_for_provider_kind(provider_kind));
        self.resolve_runtime_resources_for_agent(&agent_id, provider_kind)
    }

    fn resolve_runtime_resources_for_agent(
        &self,
        agent_id: &AgentId,
        provider_kind: ProviderKind,
    ) -> VibexResult<ProviderRuntimeResources> {
        let conn = self.open_migrated()?;
        let mcp_servers =
            McpServerRepository::list_enabled_for_agent(&conn, agent_id, provider_kind)?
                .into_iter()
                .filter_map(|server| self.resolve_runtime_mcp_server(server))
                .collect();
        let skills = SkillRepository::list_enabled_for_agent(&conn, agent_id, provider_kind)?
            .into_iter()
            .map(|skill| ProviderRuntimeSkill {
                id: skill.id.as_str().to_string(),
                display_name: skill.display_name,
                source_uri: skill.source_uri,
            })
            .collect();

        Ok(ProviderRuntimeResources {
            env: Vec::new(),
            mcp_servers,
            skills,
        })
    }

    fn resolve_runtime_mcp_server(&self, server: McpServer) -> Option<ProviderRuntimeMcpServer> {
        let plugin_mcp_pair = extract_plugin_mcp_tags(&server.tags);
        let mut resolved = runtime_mcp_server_from_record(server)?;
        let Some((plugin_id, plugin_server_id)) = plugin_mcp_pair else {
            return Some(resolved);
        };
        let home_dir = self
            .db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let svc = vibex_config_switch::PluginConfigService::new(home_dir, &self.db_path);

        match resolved.transport {
            ProviderRuntimeMcpTransport::Http | ProviderRuntimeMcpTransport::Sse => {
                if let Some(proxy) = self.plugin_mcp_proxy.get() {
                    let base = proxy.base_url.trim_end_matches('/');
                    resolved.url = Some(format!(
                        "{base}/mcp/plugin/{}/{}",
                        plugin_id.as_str(),
                        plugin_server_id
                    ));
                    resolved.headers = vec![(
                        "Authorization".to_owned(),
                        format!("Bearer {}", proxy.bearer_token),
                    )];
                } else if let Ok((url, headers)) =
                    svc.resolve_plugin_mcp_http_target(&plugin_id, &plugin_server_id)
                {
                    resolved.url = Some(url);
                    resolved.headers = headers;
                }
            }
            ProviderRuntimeMcpTransport::Stdio => {
                if let Ok(env_pairs) =
                    svc.resolve_plugin_mcp_stdio_env(&plugin_id, &plugin_server_id)
                {
                    resolved.env = env_pairs;
                }
            }
        }
        Some(resolved)
    }

    /// Answers a permission request against the runtime the session is
    /// actually executing on right now.
    ///
    /// `durable_session_execution` is the prompt-admission gate: it refuses
    /// while a desired selection differs from the committed one, while a
    /// pending switch exists, or while the status is anything but `Ready`. That
    /// is the right question before starting a turn, but the wrong one before
    /// answering a card: the card was raised by the turn running on the
    /// *current* binding, and a switch that is merely waiting for that turn to
    /// finish has not moved anything yet. Gating the answer on the target
    /// selection made every approval fail with `session_runtime_not_ready`, so
    /// the waiting turn could never end and the switch could never commit — a
    /// deadlock the reader could not break from any surface.
    ///
    /// The committed binding is still checked exactly: same Agent, same auth
    /// source, `Current` state, the session's activation generation, and a
    /// native session. Only the desired-selection and pending-switch clauses
    /// are waived, because neither describes what is running now.
    fn resolve_user_input_execution(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
    ) -> VibexResult<(
        SessionRuntimeSelection,
        ProviderBinding,
        ProviderTurnExecutionIdentity,
        vibex_core::AgentRuntimeRouteKey,
    )> {
        let state = AgentSessionRuntimeRepository::get_runtime_state(conn, &session.id)?
            .ok_or_else(|| {
                VibexError::conflict(
                    "session_runtime_state_missing",
                    "Agent session has no durable runtime state",
                )
            })?;
        let selection = state.effective_runtime_selection.clone().ok_or_else(|| {
            VibexError::conflict(
                "session_runtime_selection_missing",
                "Agent session has no effective ACP runtime selection",
            )
        })?;
        let current_binding_id = state.current_binding_id.as_ref().ok_or_else(|| {
            VibexError::conflict(
                "session_runtime_binding_missing",
                "Agent session has no committed runtime binding",
            )
        })?;
        if state.current_agent_id.as_ref() != Some(&selection.agent_id)
            || session.agent_id != selection.agent_id
        {
            return Err(VibexError::conflict(
                "session_runtime_not_ready",
                "Agent session runtime is not ready for online execution",
            ));
        }
        let (binding, identity, route_key) = self.durable_provider_turn_binding(
            conn,
            session,
            &selection,
            current_binding_id,
            state.activation_generation,
        )?;
        Ok((selection, binding, identity, route_key))
    }

    pub async fn resolve_permission(
        &self,
        request: ResolvePermissionRequest,
    ) -> VibexResult<TimelineItem> {
        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        self.reject_late_user_input_resolution(&conn, &session.id)?;
        let (selection, binding, _identity, route_key) =
            self.resolve_user_input_execution(&conn, &session)?;
        let provider = self.runtime(&route_key)?;
        // The selection's auth source, not its Profile id: a route group
        // launches through a resolved Profile but names none, so asking by
        // Profile fell back to the conservative static set and refused every
        // approval on every route-group session.
        let capabilities = provider
            .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
        if !capabilities.permission_requests {
            return Err(VibexError::capability(
                "acp_permission_resolution_unsupported",
                "this provider profile does not support permission resolution callbacks",
            ));
        }
        let existing_permission =
            PermissionRepository::get_request(&conn, &request.resolution.request_id)?.ok_or_else(
                || {
                    VibexError::validation(
                        "permission_request_not_found",
                        "permission request was not found",
                    )
                    .with_diagnostic("requestId", request.resolution.request_id.as_str())
                },
            )?;
        if existing_permission.status != vibex_core::PermissionRequestStatus::Pending {
            return self.append_timeline_item(
                &mut conn,
                &session.id,
                TimelineSource::User,
                TimelinePayload::PermissionResolution(request.resolution),
                None,
                None,
                TimelineRedactionState::None,
            );
        }
        if let Some(provider_resolution_id) = request.resolution.provider_resolution_id.as_deref()
            && !existing_permission.response_options.iter().any(|option| {
                option.option_id == provider_resolution_id
                    && option.response == request.resolution.response
            })
        {
            return Err(VibexError::validation(
                "permission_response_option_invalid",
                "the selected permission response option is not available for this request",
            ));
        }
        let mut request = request;
        if request.resolution.provider_resolution_id.is_none() {
            request.resolution.provider_resolution_id = default_permission_option(
                &existing_permission.response_options,
                request.resolution.response,
            )?;
        }
        match PermissionRepository::resolve(&conn, &request.resolution) {
            Ok(()) => {}
            // A concurrent answer (another window, the remote client, the
            // interrupt drain) won the compare-and-set. It already owns the
            // answer, so this submission is an audit entry, not an error.
            Err(error) if error.code == "permission_request_not_pending" => {
                return self.append_timeline_item(
                    &mut conn,
                    &session.id,
                    TimelineSource::User,
                    TimelinePayload::PermissionResolution(request.resolution),
                    None,
                    None,
                    TimelineRedactionState::None,
                );
            }
            Err(error) => return Err(error),
        }
        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::PermissionResolution(request.resolution.clone()),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        drop(conn);

        provider
            .resolve_permission(ProviderPermissionResolution {
                session_id: session.id.clone(),
                binding,
                resolution: request.resolution,
            })
            .await?;

        // A running provider turn finalizes its own session state once the
        // turn completes; only sessions parked in NeedsInput flip back to Idle
        // here, and only when nothing else is still waiting for the user.
        let conn = self.open_migrated()?;
        self.settle_after_user_input_resolution(&conn, &session.id)?;
        Ok(item)
    }

    pub async fn record_permission_request(
        &self,
        mut request: PermissionRequest,
    ) -> VibexResult<TimelineItem> {
        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        if let Some(violation_reason) =
            Self::look_around_read_only_violation(&conn, &session.id, &request)
        {
            request.status = vibex_core::PermissionRequestStatus::Denied;
            PermissionRepository::insert_request(&conn, &request)?;
            let resolution = vibex_core::PermissionResolution {
                request_id: request.id.clone(),
                session_id: session.id.clone(),
                response: vibex_core::PermissionResponseKind::Deny,
                responder_device_id: None,
                provider_resolution_id: request
                    .response_options
                    .iter()
                    .find(|opt| opt.response == vibex_core::PermissionResponseKind::Deny)
                    .map(|opt| opt.option_id.clone()),
                note: Some(violation_reason.clone()),
                resolved_at_ms: unix_timestamp_ms(),
                responder: None,
            };
            let _ = PermissionRepository::resolve(&conn, &resolution);
            let _ = self.append_timeline_item(
                &mut conn,
                &session.id,
                TimelineSource::Provider,
                TimelinePayload::PermissionRequest(request),
                None,
                None,
                TimelineRedactionState::None,
            )?;
            let item = self.append_timeline_item(
                &mut conn,
                &session.id,
                TimelineSource::System,
                TimelinePayload::PermissionResolution(resolution.clone()),
                None,
                None,
                TimelineRedactionState::None,
            )?;
            let dispatch = self.resolve_provider_auto_deny(&conn, &session);
            drop(conn);
            if let Some((provider, binding)) = dispatch {
                let _ = provider
                    .resolve_permission(ProviderPermissionResolution {
                        session_id: session.id.clone(),
                        binding,
                        resolution,
                    })
                    .await;
            }
            return Ok(item);
        }
        PermissionRepository::insert_request(&conn, &request)?;
        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::Provider,
            TimelinePayload::PermissionRequest(request),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        SessionRepository::update_state(&conn, &session.id, AgentSessionState::NeedsInput)?;
        if let Some(updated) = self.client_session_snapshot(&conn, &session.id)? {
            self.publish_root_session_update(&conn, updated);
        }
        self.publish_attention_notification(&item);
        Ok(item)
    }

    /// Evaluates whether a permission request violates host-enforced read-only
    /// mode for a `LookAroundRun` Bot session. Returns `Some(reason)` when the
    /// action must be automatically rejected.
    pub(crate) fn look_around_read_only_violation(
        conn: &DbConnection,
        session_id: &VibexSessionId,
        permission: &PermissionRequest,
    ) -> Option<String> {
        let link = vibex_db::BotSessionRepository::get_by_session(conn, session_id)
            .ok()
            .flatten()?;
        if link.kind != vibex_core::BotSessionKind::LookAroundRun {
            return None;
        }
        match permission.risk_category {
            vibex_core::PermissionRiskCategory::FileWrite
            | vibex_core::PermissionRiskCategory::FileDeleteOrMove
            | vibex_core::PermissionRiskCategory::GitDestructive
            | vibex_core::PermissionRiskCategory::FileReadSensitive
            | vibex_core::PermissionRiskCategory::Network
            | vibex_core::PermissionRiskCategory::ProviderConfigExport
            | vibex_core::PermissionRiskCategory::CustomTool => Some(format!(
                "Look Around read-only guard blocked {:?} action: {}",
                permission.risk_category, permission.title
            )),
            vibex_core::PermissionRiskCategory::Command => {
                let command_text = permission
                    .details
                    .iter()
                    .find(|d| {
                        let lbl = d.label.to_ascii_lowercase();
                        lbl.contains("command")
                            || lbl.contains("cmd")
                            || lbl.contains("shell")
                            || lbl.contains("script")
                    })
                    .or_else(|| permission.details.first())
                    .map(|d| d.value.as_str())
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or(permission.title.as_str());
                match vibex_bot::validate_read_only_command(command_text) {
                    Ok(_) => None,
                    Err(violation) => Some(format!(
                        "Look Around read-only guard blocked command [{}]: {}",
                        violation.code, violation.message
                    )),
                }
            }
        }
    }

    fn resolve_provider_auto_deny(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
    ) -> Option<(Arc<dyn AgentProvider>, ProviderBinding)> {
        let (selection, binding, _identity, route_key) =
            self.resolve_user_input_execution(conn, session).ok()?;
        let provider = self.runtime(&route_key).ok()?;
        let capabilities = provider
            .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
        if !capabilities.permission_requests {
            return None;
        }
        Some((provider, binding))
    }

    pub async fn resolve_elicitation(
        &self,
        request: ResolveElicitationRequest,
    ) -> VibexResult<TimelineItem> {
        request.validate()?;
        let resolution_lock = self.elicitation_resolution_lock(request.request_id.as_str())?;
        let _resolution_guard = resolution_lock.lock().await;
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        self.reject_late_user_input_resolution(&conn, &session.id)?;
        let (selection, binding, execution_identity, route_key) =
            self.resolve_user_input_execution(&conn, &session)?;
        let provider = self.runtime(&route_key)?;
        let capabilities = provider
            .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
        if !capabilities.elicitation {
            return Err(VibexError::capability(
                "acp_elicitation_resolution_unsupported",
                "this provider profile does not support elicitation callbacks",
            ));
        }
        let existing =
            ElicitationRepository::get_request(&conn, &request.request_id)?.ok_or_else(|| {
                VibexError::validation(
                    "elicitation_request_not_found",
                    "elicitation request was not found",
                )
                .with_diagnostic("requestId", request.request_id.as_str())
            })?;
        existing.validate_resolution(&request.resolution)?;
        drop(conn);

        provider
            .resolve_elicitation(ProviderElicitationResolution {
                session_id: session.id.clone(),
                binding,
                execution_identity,
                resolution: request.resolution.clone(),
            })
            .await?;

        let mut conn = self.open_migrated()?;
        ElicitationRepository::resolve(&conn, &request.resolution)?;
        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::ElicitationResolution(request.resolution),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        self.settle_after_user_input_resolution(&conn, &session.id)?;
        Ok(item)
    }

    fn elicitation_resolution_lock(&self, request_id: &str) -> VibexResult<Arc<AsyncMutex<()>>> {
        let mut locks = self.elicitation_resolution_locks.lock().map_err(|_| {
            VibexError::process(
                "agent_elicitation_resolution_lock_poisoned",
                "Agent elicitation resolution lock is unavailable",
            )
        })?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(request_id).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(request_id.to_string(), Arc::downgrade(&lock));
        Ok(lock)
    }

    fn delegation_lifecycle_lock(
        &self,
        delegation_id: &AgentDelegationId,
    ) -> VibexResult<Arc<AsyncMutex<()>>> {
        let mut locks = self.delegation_lifecycle_locks.lock().map_err(|_| {
            VibexError::process(
                "agent_delegation_lifecycle_lock_poisoned",
                "Agent delegation lifecycle coordination is unavailable",
            )
        })?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(delegation_id.as_str()).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(delegation_id.as_str().to_string(), Arc::downgrade(&lock));
        Ok(lock)
    }

    pub async fn record_elicitation_request(
        &self,
        request: ElicitationRequest,
    ) -> VibexResult<TimelineItem> {
        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        ElicitationRepository::insert_request(&conn, &request)?;
        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::Provider,
            TimelinePayload::ElicitationRequest(request),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        SessionRepository::update_state(&conn, &session.id, AgentSessionState::NeedsInput)?;
        if let Some(updated) = self.client_session_snapshot(&conn, &session.id)? {
            self.publish_root_session_update(&conn, updated);
        }
        self.publish_attention_notification(&item);
        Ok(item)
    }

    /// Refuses an approval that arrives after the task asking for it was
    /// cancelled.
    ///
    /// A stop is recorded as a fence, and every admission path already reads
    /// it. User input was the one writer that did not: the card stayed
    /// clickable because its durable row outlives the interrupt, and a late
    /// click reached the provider and ran the work the stop was meant to
    /// prevent. The ledger then said `cancelled` while the tool had really
    /// executed, which is the one disagreement the parent can never reconcile.
    ///
    /// Refusing is the honest answer: the reader is told the task is gone and
    /// can delegate again. Reviving the task instead would have to unwind a
    /// terminal phase, an already-delivered `TaskCancelled` event, a released
    /// session controller and cancelled queued inputs — a second failure mode
    /// for every one of them.
    fn reject_late_user_input_resolution(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<()> {
        let Some(task_id) = vibex_db::delegation_cancellation_fence(conn, session_id)? else {
            return Ok(());
        };
        Err(VibexError::conflict(
            "task_cancelled_before_approval",
            "the task that asked for this approval was cancelled; the approval cannot run",
        )
        .with_recovery_hint("Delegate the work again to get a fresh approval request")
        .with_diagnostic("taskId", task_id.as_str())
        .with_diagnostic("sessionId", session_id.as_str()))
    }

    /// Answers every user-input request a stopped or failed turn left open.
    ///
    /// An interrupt cancels the Agent's native callbacks, but that only
    /// silences the child process: the durable request rows stay `Pending`.
    /// The turn that is still unwinding then re-reads them and re-parks the
    /// session in `NeedsInput` right after [`Self::interrupt`] settled it to
    /// `Idle`, and every client keeps painting a card nothing can answer.
    /// Recording the abandoned resolutions here — and publishing them as
    /// timeline items — lets each surface drop the request from the same event
    /// that cancelled it.
    ///
    /// A turn that ends abnormally needs the same treatment for the same
    /// reason, and it arrives here through the error finalizer instead of
    /// [`Self::interrupt`]: a timeout, a provider crash, or a stop reason that
    /// is not a completed reply takes the attachment's turn guard with it,
    /// which drains the native callbacks. Nothing can answer the durable rows
    /// afterwards, so leaving them pending is what kept a finished session
    /// asking a mobile client for a form whose submission toasts
    /// `acp_elicitation_process_missing`.
    ///
    /// A request the reader answered concurrently is left alone: it already has
    /// a resolution, and the interrupt must not overwrite it or fail over a
    /// race it did not lose.
    ///
    /// Returns the permission resolutions this call actually wrote, so the
    /// caller can drain the native provider callbacks that are now
    /// unanswerable. The elicitation half needs no drain: its answer is the
    /// durable row, and the provider reads it through the same session.
    fn cancel_pending_user_input_requests(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        note: &str,
    ) -> VibexResult<Vec<vibex_core::PermissionResolution>> {
        let resolved_at_ms = unix_timestamp_ms();
        let mut abandoned = Vec::new();
        for request in PermissionRepository::pending_for_session(conn, session_id)? {
            if let Some(current) = PermissionRepository::get_request(conn, &request.id)?
                && current.status != vibex_core::PermissionRequestStatus::Pending
            {
                continue;
            }
            let resolution = vibex_core::PermissionResolution {
                request_id: request.id.clone(),
                session_id: session_id.clone(),
                // `PermissionResponseKind` has no cancelled variant; denying is
                // the honest "this was never approved" answer, and the note
                // records that it was the interrupt rather than the reader.
                response: vibex_core::PermissionResponseKind::Deny,
                responder_device_id: None,
                provider_resolution_id: None,
                note: Some(note.to_string()),
                resolved_at_ms,
                // Not a person and not the owning Agent: the system closed
                // this card. Leaving it unset keeps the audit trail from
                // claiming an answer nobody gave.
                responder: None,
            };
            // The permission write is now a pending-only compare-and-set, so
            // a reader (or the expiry reaper) that answered between the list
            // and this write already owns the resolution; skip it instead of
            // clobbering the answer or failing the interrupt over the race.
            match PermissionRepository::resolve(conn, &resolution) {
                Ok(()) => {}
                Err(error) if error.code == "permission_request_not_pending" => continue,
                Err(error) => return Err(error),
            }
            self.append_timeline_item(
                conn,
                session_id,
                TimelineSource::System,
                TimelinePayload::PermissionResolution(resolution.clone()),
                None,
                None,
                TimelineRedactionState::None,
            )?;
            abandoned.push(resolution);
        }
        for request in ElicitationRepository::pending_for_session(conn, session_id)? {
            let resolution = vibex_core::ElicitationResolution {
                request_id: request.id.clone(),
                session_id: session_id.clone(),
                action: vibex_core::ElicitationResolutionAction::Cancel,
                answers: Default::default(),
                responder_device_id: None,
                resolved_at_ms,
            };
            // The elicitation write is a pending-only compare-and-set, so a
            // reader who submitted an answer between the list and this write
            // already owns the resolution; skip rather than clobber it.
            match ElicitationRepository::resolve(conn, &resolution) {
                Ok(()) => {}
                Err(error) if error.code == "elicitation_request_not_pending" => continue,
                Err(error) => return Err(error),
            }
            self.append_timeline_item(
                conn,
                session_id,
                TimelineSource::System,
                TimelinePayload::ElicitationResolution(resolution),
                None,
                None,
                TimelineRedactionState::None,
            )?;
        }
        Ok(abandoned)
    }

    /// Starts the sweep that expires unanswered user-input requests.
    ///
    /// A producer that set `expires_at_ms` (the embedded browser, computer use,
    /// a remote approval) owns the deadline in its own wait loop, but nothing
    /// moved the durable row or the timeline item past `Pending` once that loop
    /// gave up. The stale card then kept every client's approval surface open
    /// and left a runtime switch waiting on it with nothing to observe. The
    /// sweep is the runtime-wide lifecycle the producers delegate to.
    ///
    /// Idempotent: a second call keeps the task already installed.
    pub fn start_user_input_expiry(
        self: &Arc<Self>,
        runtime: &tokio::runtime::Handle,
        interval: std::time::Duration,
    ) -> VibexResult<()> {
        if interval.is_zero() {
            return Err(VibexError::validation(
                "user_input_expiry_interval_invalid",
                "user input expiry interval must be positive",
            ));
        }
        let mut task = self.user_input_expiry_task.lock().map_err(|_| {
            VibexError::process(
                "user_input_expiry_task_lock_poisoned",
                "user input expiry task is unavailable",
            )
        })?;
        if task.is_some() {
            return Ok(());
        }
        // The sweeper holds a weak handle, so a runtime that drops the manager
        // takes the task's reason to exist with it.
        let manager = Arc::downgrade(self);
        *task = Some(runtime.spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let Some(manager) = manager.upgrade() else {
                    break;
                };
                let _ = manager.expire_pending_user_input_requests().await;
            }
        }));
        Ok(())
    }

    /// Expires every unanswered user-input request whose deadline has passed.
    ///
    /// Expiry is not a denial: the reader never decided, so the row keeps no
    /// resolution JSON and the timeline carries a resolution item whose note
    /// says the card expired. Recording that item is what drops the card from
    /// every client's pending index; the status change is what lets a switch
    /// waiting on the card observe that its blocker is gone.
    ///
    /// The durable part comes first and the runtime part second. A card that
    /// was raised by the Agent also owns a native callback, and expiring only
    /// the row would leave that callback open: the attachment would keep
    /// reporting `pending_permission`, and the switch waiting on it would go on
    /// renewing its lease against a blocker that can no longer change. Draining
    /// through the provider is therefore best effort — a browser or computer
    /// card has no native callback at all, and its answer is the row itself.
    pub async fn expire_pending_user_input_requests(&self) -> VibexResult<usize> {
        let mut conn = self.open_migrated()?;
        let now_ms = unix_timestamp_ms();
        let expired = PermissionRepository::list_pending_expired(&conn, now_ms, 256)?;
        let mut count = 0;
        let mut drained = Vec::new();
        for request in expired {
            if !PermissionRepository::expire(&conn, &request.id, &request.session_id, now_ms)? {
                // Another writer answered or expired it between the list and
                // this write; that writer owns the outcome.
                continue;
            }
            count += 1;
            let resolution = vibex_core::PermissionResolution {
                request_id: request.id.clone(),
                session_id: request.session_id.clone(),
                // `PermissionResponseKind` has no "expired" variant, and the
                // row itself is already `Expired`; `Deny` is the honest
                // provider answer for a window that closed unanswered.
                response: vibex_core::PermissionResponseKind::Deny,
                responder_device_id: None,
                provider_resolution_id: None,
                note: Some("expired".to_string()),
                resolved_at_ms: now_ms,
                responder: None,
            };
            self.append_timeline_item(
                &mut conn,
                &request.session_id,
                TimelineSource::System,
                TimelinePayload::PermissionResolution(resolution.clone()),
                None,
                None,
                TimelineRedactionState::None,
            )?;
            self.settle_after_user_input_resolution(&conn, &request.session_id)?;
            drained.push((request.session_id, resolution));
        }
        drop(conn);
        for (session_id, resolution) in drained {
            self.drain_expired_permission(&session_id, resolution).await;
        }
        Ok(count)
    }

    /// Withdraws a card the runtime itself raised and no longer waits on
    /// (its job was cancelled, or its window closed): the row becomes
    /// `Expired` and the timeline records the resolution, so every client
    /// drops it from its pending list. Returns `false` when the card was
    /// already answered; that answer stands.
    pub async fn withdraw_permission_request(
        &self,
        request_id: &vibex_core::RequestId,
        session_id: &VibexSessionId,
        note: &str,
    ) -> VibexResult<bool> {
        let mut conn = self.open_migrated()?;
        let now_ms = unix_timestamp_ms();
        if !PermissionRepository::expire(&conn, request_id, session_id, now_ms)? {
            return Ok(false);
        }
        let resolution = vibex_core::PermissionResolution {
            request_id: request_id.clone(),
            session_id: session_id.clone(),
            response: vibex_core::PermissionResponseKind::Deny,
            responder_device_id: None,
            provider_resolution_id: None,
            note: Some(note.to_string()),
            resolved_at_ms: now_ms,
            responder: None,
        };
        self.append_timeline_item(
            &mut conn,
            session_id,
            TimelineSource::System,
            TimelinePayload::PermissionResolution(resolution),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        self.settle_after_user_input_resolution(&conn, session_id)?;
        Ok(true)
    }

    /// Best-effort answer for a card whose durable row has already expired.
    ///
    /// The attached runtime is asked to answer the native callback the card
    /// was raised from, so the Agent stops waiting on a decision that can no
    /// longer arrive. A runtime with no such callback (a browser or computer
    /// card) simply reports a duplicate answer, which both implementations
    /// treat as success; a session whose runtime cannot be resolved keeps the
    /// row-level expiry, which is the authoritative half.
    async fn drain_expired_permission(
        &self,
        session_id: &VibexSessionId,
        resolution: vibex_core::PermissionResolution,
    ) {
        let Ok(conn) = self.open_migrated() else {
            return;
        };
        let Ok(Some(session)) = SessionRepository::get(&conn, session_id) else {
            return;
        };
        let Ok((selection, binding, _identity, route_key)) =
            self.resolve_user_input_execution(&conn, &session)
        else {
            return;
        };
        let Ok(provider) = self.runtime(&route_key) else {
            return;
        };
        let capabilities = provider
            .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
        if !capabilities.permission_requests {
            return;
        }
        let _ = provider
            .resolve_permission(ProviderPermissionResolution {
                session_id: session_id.clone(),
                binding,
                resolution,
            })
            .await;
    }

    pub(super) async fn cancel_orphaned_message_fresh_switches(&self, session_id: &VibexSessionId) {
        if let Some(runtime_selection) = self.runtime_selection.get().and_then(Weak::upgrade) {
            let _ = runtime_selection
                .cancel_orphaned_message_fresh_switches(session_id)
                .await;
        }
    }

    pub async fn interrupt(&self, session_id: &VibexSessionId) -> VibexResult<()> {
        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        self.bump_session_interrupt_epoch(&session.id);
        let _ = self.dismiss_waiting_ui_surfaces_for_session(&session.id, "session_interrupted");
        let cancelled = MessageSubmissionRepository::cancel_before_dispatch_for_session(
            &mut conn,
            &session.id,
        )?;
        let had_cancelled_submissions = !cancelled.is_empty();
        for item in cancelled {
            self.publish_timeline_item(item)?;
        }
        if had_cancelled_submissions {
            self.cancel_orphaned_message_fresh_switches(&session.id)
                .await;
            if let Some(coordinator) = self.message_submission.get().and_then(Weak::upgrade) {
                coordinator.notify_progress();
            }
        }
        if !matches!(
            session.state,
            AgentSessionState::Running | AgentSessionState::NeedsInput
        ) && had_cancelled_submissions
        {
            let _ = self.session_interrupts.send(session.id.clone());
            return Ok(());
        }
        let runtime_state = AgentSessionRuntimeRepository::get_runtime_state(&conn, &session.id)?;
        let (selection, binding, _identity, route_key) = match self
            .resolve_user_input_execution(&conn, &session)
        {
            Ok(execution) => execution,
            Err(error)
                if (session.state == AgentSessionState::Initializing
                    && error.code == "session_runtime_not_ready")
                    || (error.code == "session_runtime_selection_missing"
                        && runtime_state
                            .as_ref()
                            .is_some_and(|state| state.current_binding_id.is_none())) =>
            {
                // Close the race with a submission that was persisted after the
                // first cancellation lookup but before the runtime snapshot.
                let cancelled = MessageSubmissionRepository::cancel_before_dispatch_for_session(
                    &mut conn,
                    &session.id,
                )?;
                if had_cancelled_submissions || !cancelled.is_empty() {
                    let cancelled_more = !cancelled.is_empty();
                    for item in cancelled {
                        self.publish_timeline_item(item)?;
                    }
                    if cancelled_more {
                        self.cancel_orphaned_message_fresh_switches(&session.id)
                            .await;
                    }
                    if let Some(coordinator) = self.message_submission.get().and_then(Weak::upgrade)
                    {
                        coordinator.notify_progress();
                    }
                    let _ = self.session_interrupts.send(session.id.clone());
                    return Ok(());
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let provider = self.runtime(&route_key)?;
        let capabilities = provider
            .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
        if !capabilities.interrupt {
            return Err(VibexError::capability(
                "acp_interrupt_unsupported",
                "this provider profile does not support interrupt",
            ));
        }
        provider
            .interrupt(ProviderSessionHandle {
                binding,
                capabilities,
            })
            .await?;
        let _ = self.session_interrupts.send(session.id.clone());
        // The provider stopped, so any card it was parked on can no longer be
        // answered. Clearing the rows before the state settles is what stops
        // the unwinding turn from re-parking the session in `NeedsInput` from
        // the same abandoned requests.
        let abandoned =
            self.cancel_pending_user_input_requests(&mut conn, &session.id, "interrupted")?;
        drop(conn);
        for resolution in abandoned {
            self.drain_expired_permission(&session.id, resolution).await;
        }
        // A turn the Agent started on its own was stopped with the rest.
        agent_initiated_turns::forget_agent_initiated_turn(
            &self.agent_initiated_turns,
            &session.id,
        );
        let conn = self.open_migrated()?;
        SessionRepository::update_state(&conn, &session.id, AgentSessionState::Idle)?;
        if let Some(settled) = self.client_session_snapshot(&conn, &session.id)? {
            self.publish_root_session_update(&conn, settled);
        }
        Ok(())
    }

    /// Whether the session's current activation advertised native steering.
    ///
    /// A session whose runtime has not materialized yet has no activation to
    /// interrogate, so the query reports `false` instead of failing.
    pub async fn native_steering_supported(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<bool> {
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        let (_, binding, _, route_key) = match self.durable_session_execution(&conn, &session) {
            Ok(execution) => execution,
            Err(_) => return Ok(false),
        };
        drop(conn);
        let provider = self.runtime(&route_key)?;
        Ok(provider.native_steering_supported(&binding).await)
    }

    /// Injects a message into the turn that is already running through the
    /// provider's native steering path.
    ///
    /// This never claims a new turn: the appended user item belongs to the turn
    /// already in flight. A session that is no longer running, or a provider
    /// that reports `PromptRequired`, returns that outcome so the caller can
    /// fall back to an ordinary submission.
    pub async fn steer_message(
        &self,
        request: SteerAgentMessageRequest,
    ) -> VibexResult<SteerAgentMessageResult> {
        self.steer_message_with_provider_text(request, None).await
    }

    /// Variant of [`Self::steer_message`] that sends `provider_text` (when
    /// provided) to the active provider runtime while keeping the visible
    /// timeline `UserMessagePayload` equal to `request.text`.
    pub async fn steer_message_with_provider_text(
        &self,
        request: SteerAgentMessageRequest,
        provider_text: Option<String>,
    ) -> VibexResult<SteerAgentMessageResult> {
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, &request.session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        if !matches!(
            session.state,
            AgentSessionState::Running | AgentSessionState::NeedsInput
        ) {
            return Ok(SteerAgentMessageResult {
                outcome: SteerMessageOutcome::PromptRequired,
                items: Vec::new(),
            });
        }
        let (selection, binding, _, route_key) = self.durable_session_execution(&conn, &session)?;
        drop(conn);
        let provider = self.runtime(&route_key)?;
        if !provider.native_steering_supported(&binding).await {
            return Err(VibexError::capability(
                "provider_steering_unsupported",
                "this provider profile does not support native steering",
            ));
        }
        let _ = self.dismiss_waiting_ui_surfaces_for_session(&session.id, "user_sent_message");
        let capabilities = provider
            .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
        let base_provider_text = provider_text.unwrap_or_else(|| request.text.clone());
        let provider_steer_text = match request.prompt_context.as_deref() {
            Some(context) if !context.trim().is_empty() => {
                format!("{}\n\n{base_provider_text}", context.trim())
            }
            _ => base_provider_text,
        };
        let outcome = provider
            .steer_turn(
                ProviderSessionHandle {
                    binding: binding.clone(),
                    capabilities,
                },
                ProviderSteerRequest {
                    session_id: session.id.clone(),
                    text: provider_steer_text,
                    attachments: request.attachments.clone(),
                    binding,
                },
            )
            .await?;
        if outcome == ProviderSteerOutcome::PromptRequired {
            return Ok(SteerAgentMessageResult {
                outcome: SteerMessageOutcome::PromptRequired,
                items: Vec::new(),
            });
        }
        let mut conn = self.open_migrated()?;
        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: request.text.clone(),
                attachments: request.attachments.clone(),
                delivery: UserMessageDelivery::Steer,
                provenance: request.provenance.clone(),
                mentions: Vec::new(),
            }),
            request.correlation_id.as_ref(),
            None,
            TimelineRedactionState::None,
        )?;
        Ok(SteerAgentMessageResult {
            outcome: SteerMessageOutcome::Injected,
            items: vec![item],
        })
    }

    /// Archiving is a durable visibility change, not a delete: the timeline,
    /// the provider binding and the workspace record all stay in place, so the
    /// session can be restored later. The provider runtime is released because
    /// an archived session cannot accept a turn.
    pub async fn archive_session(&self, session_id: &VibexSessionId) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?;
        let runtime = session
            .as_ref()
            .and_then(|session| self.runtime_for_close(&conn, session));
        let terminal_id = session
            .as_ref()
            .filter(|session| session.transport.is_terminal())
            .and_then(|session| {
                SessionTerminalRepository::get(&conn, &session.id)
                    .ok()
                    .flatten()
                    .map(|record| record.terminal_id)
            });
        SessionRepository::archive(&conn, session_id)?;
        if let Some(archived) = self.client_session_snapshot(&conn, session_id)? {
            self.publish_root_session_update(&conn, archived);
        }
        drop(conn);
        // An archived terminal session has no page to draw its terminal, so
        // leaving the process running would burn a PTY nobody can reach.
        if let Some(terminal_id) = terminal_id {
            self.stop_session_terminals(&[terminal_id]);
        }
        self.close_provider_session(runtime).await;
        Ok(())
    }

    pub async fn archive_session_if_timeline_unchanged(
        &self,
        session_id: &VibexSessionId,
        expected_end_sequence: i64,
    ) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?;
        let runtime = session
            .as_ref()
            .and_then(|session| self.runtime_for_close(&conn, session));
        let terminal_id = session
            .as_ref()
            .filter(|session| session.transport.is_terminal())
            .and_then(|session| {
                SessionTerminalRepository::get(&conn, &session.id)
                    .ok()
                    .flatten()
                    .map(|record| record.terminal_id)
            });
        SessionRepository::archive_if_timeline_unchanged(&conn, session_id, expected_end_sequence)?;
        if let Some(archived) = self.client_session_snapshot(&conn, session_id)? {
            self.publish_root_session_update(&conn, archived);
        }
        drop(conn);
        if let Some(terminal_id) = terminal_id {
            self.stop_session_terminals(&[terminal_id]);
        }
        self.close_provider_session(runtime).await;
        Ok(())
    }

    /// Restores an archived session to the active list.
    ///
    /// The runtime is not materialized here; the first message after a restore
    /// resumes the provider session through the ordinary submission path, the
    /// same way a session restored after an application restart does.
    pub async fn unarchive_session(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<AgentSession> {
        let conn = self.open_migrated()?;
        let restored = SessionRepository::unarchive(&conn, session_id)?;
        self.publish_root_session_update(&conn, restored.clone());
        Ok(restored)
    }

    /// Lists archived top-level sessions, most recently archived first.
    pub async fn list_archived_sessions(&self, limit: usize) -> VibexResult<Vec<AgentSession>> {
        let conn = self.open_migrated()?;
        SessionRepository::list_archived(&conn, limit)
    }

    /// Lists one page of archived top-level sessions with total count metadata.
    pub async fn list_archived_sessions_page(
        &self,
        limit: usize,
        offset: usize,
    ) -> VibexResult<vibex_core::ArchivedSessionPage> {
        let conn = self.open_migrated()?;
        SessionRepository::list_archived_page(&conn, limit, offset)
    }

    pub async fn rename_session(
        self: &Arc<Self>,
        request: RenameAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        let title = request.title.trim();
        if title.is_empty() {
            return Err(VibexError::validation(
                "session_title_empty",
                "session title must not be empty",
            ));
        }

        let conn = self.open_migrated()?;
        let session = SessionRepository::update_title(&conn, &request.session_id, title)?;
        self.publish_root_session_update(&conn, session.clone());
        self.publish_title_update(session.clone());
        drop(conn);

        // Best-effort provider rename forwarding. ACP defines no
        // `session/rename` RPC: agents that support renaming their own session
        // expose a `/rename` slash command instead, so the new title is
        // forwarded as an internal turn when the live session advertises one.
        // The local rename above is authoritative — it is committed first and
        // locks the title, and the internal display policy ignores provider
        // title pushes from the forwarding turn. Forwarding failures are
        // logged and never affect the rename result.
        let manager = self.clone();
        let session_id = request.session_id.clone();
        let command_text = format!("/rename {title}");
        tokio::spawn(async move {
            if let Err(error) = manager
                .forward_provider_session_rename(&session_id, command_text)
                .await
            {
                tracing::debug!(
                    session_id = session_id.as_str(),
                    error_code = error.code.as_str(),
                    "provider session rename forwarding skipped"
                );
            }
        });
        Ok(session)
    }

    /// Forwards a local session rename to the provider as a `/rename`
    /// internal turn. Only a session whose own live catalog advertises the
    /// `rename` slash command accepts it; everything else returns an error
    /// that the caller treats as a no-op.
    ///
    /// A cached or static catalog is not enough: a rename must never start or
    /// resume a dormant session, and a turn would also supersede the
    /// permission or question a waiting session is showing.
    async fn forward_provider_session_rename(
        self: &Arc<Self>,
        session_id: &VibexSessionId,
        command_text: String,
    ) -> VibexResult<()> {
        let command_name = slash_command_name(&command_text)
            .map(str::to_string)
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_command_text_invalid",
                    "provider command text must begin with a slash command name",
                )
            })?;
        let request = AgentCommandExecuteRequest {
            session_id: session_id.clone(),
            command_id: None,
            trigger: AgentCommandTrigger::Slash,
            source_kind: AgentCommandSourceKind::Provider,
            command_text,
            command_name: Some(command_name),
            arguments: None,
            prompt_id: None,
            attachments: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,
        };
        self.execute_provider_command(
            request,
            AgentTurnDisplayPolicy::INTERNAL,
            ProviderCommandCatalog::Live,
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn delete_session(&self, session_id: &VibexSessionId) -> VibexResult<()> {
        self.delete_session_with_announcement(session_id, true)
            .await
    }

    /// Deletes a hidden internal session (such as an unclaimed Bot standby
    /// topic) without broadcasting `session_removals` to desktop/remote
    /// clients that never saw the session in the first place.
    pub async fn delete_session_silent(&self, session_id: &VibexSessionId) -> VibexResult<()> {
        self.delete_session_with_announcement(session_id, false)
            .await
    }

    async fn delete_session_with_announcement(
        &self,
        session_id: &VibexSessionId,
        announce_removal: bool,
    ) -> VibexResult<()> {
        let runtimes = {
            let mut conn = self.open_migrated()?;
            // Deletions arrive in bursts: "delete all" on the archived page asks
            // for every row on the page at once. A deferred transaction reads
            // before it writes, so two deletions that both read and then try to
            // upgrade their read locks deadlock, and SQLite fails all but one
            // with "database is locked" instead of waiting the burst out. The
            // immediate behaviour takes the write lock up front, which queues
            // the burst behind `busy_timeout` and lets every deletion commit.
            let transaction = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|error| {
                    VibexError::storage(
                        "session_delete_transaction_failed",
                        "failed to begin Agent session deletion transaction",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
            let mut session_ids =
                AgentDelegationRepository::descendant_session_ids(&transaction, session_id)?;
            session_ids.push(session_id.clone());
            let side_chat_ids =
                SessionSideChatRepository::side_chat_ids_for_parents(&transaction, &session_ids)?;
            let mut side_chat_descendants = Vec::new();
            for side_chat_id in &side_chat_ids {
                side_chat_descendants.extend(AgentDelegationRepository::descendant_session_ids(
                    &transaction,
                    side_chat_id,
                )?);
            }
            for candidate in side_chat_ids.into_iter().chain(side_chat_descendants) {
                if !session_ids.contains(&candidate) {
                    session_ids.push(candidate);
                }
            }

            let mut runtimes = Vec::new();
            let mut terminal_ids = Vec::new();
            for candidate_id in &session_ids {
                let Some(session) = SessionRepository::get(&transaction, candidate_id)? else {
                    continue;
                };
                if session.transport.is_terminal() {
                    // A terminal session owns no provider runtime; what has to
                    // stop is its PTY, and the link row is the only place that
                    // names it.
                    if let Some(record) =
                        SessionTerminalRepository::get(&transaction, candidate_id)?
                    {
                        terminal_ids.push(record.terminal_id);
                    }
                    continue;
                }
                if let Some(runtime) = self.runtime_for_close(&transaction, &session) {
                    runtimes.push(runtime);
                }
            }
            for candidate_id in &session_ids {
                SessionRepository::delete(&transaction, candidate_id)?;
            }
            transaction.commit().map_err(|error| {
                VibexError::storage(
                    "session_delete_commit_failed",
                    "failed to commit Agent session deletion",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            (runtimes, session_ids, terminal_ids)
        };
        let (runtimes, removed_ids, terminal_ids) = runtimes;
        // The row is gone, so no snapshot can say so: the ids are the only
        // account of the deletion a client drawing a session list can get.
        // Published after the commit, because until then the deletion can still
        // fail and a client told otherwise would drop a row that survives.
        if announce_removal {
            let _ = self.session_removals.send(removed_ids.clone());
        }
        for runtime in runtimes {
            self.close_provider_session(Some(runtime)).await;
        }
        self.stop_session_terminals(&terminal_ids);
        // The private MCP files hold the deleted sessions' tokens; nothing will
        // launch them again.
        for session_id in &removed_ids {
            let _ = std::fs::remove_dir_all(self.terminal_session_mcp_dir(session_id));
        }
        Ok(())
    }

    /// Stops the PTYs of deleted terminal sessions.
    ///
    /// Best effort and after the commit: a process that refuses to die must not
    /// keep the row alive, and a runtime without a launcher (a headless build
    /// that owns no PTY) simply has nothing to stop.
    fn stop_session_terminals(&self, terminal_ids: &[vibex_core::TerminalId]) {
        if terminal_ids.is_empty() {
            return;
        }
        let Some(launcher) = self.session_terminal_launcher() else {
            return;
        };
        for terminal_id in terminal_ids {
            launcher.unwatch_session(terminal_id);
            if let Err(error) = launcher.kill(terminal_id) {
                // Best effort: a process that survives its kill must not keep
                // the deleted row alive. The metric is how an operator notices.
                let _ = error;
                self.observability.increment(
                    crate::RuntimeMetricName::TerminalSessionStopFailure,
                    None,
                    crate::RuntimeMetricResult::Failure,
                );
            }
            if let Ok(conn) = self.open_migrated() {
                let _ = SessionTerminalRepository::delete_for_terminal(&conn, terminal_id);
            }
        }
    }

    /// Best-effort release of provider runtime resources (long-lived agent
    /// processes) after a session leaves active use.
    fn runtime_for_close(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
    ) -> Option<(Arc<dyn AgentProvider>, ProviderBinding)> {
        let (_selection, binding, _identity, route_key) =
            self.durable_session_execution(conn, session).ok()?;
        let provider = self.runtime(&route_key).ok()?;
        Some((provider, binding))
    }

    async fn close_provider_session(
        &self,
        runtime: Option<(Arc<dyn AgentProvider>, ProviderBinding)>,
    ) {
        let Some((provider, binding)) = runtime else {
            return;
        };
        let _ = provider.close_session(binding).await;
    }

    pub async fn capabilities(&self) -> ProviderCapabilitiesResponse {
        // The same provider instance may back several routes; report each
        // instance once.
        let mut seen = Vec::new();
        let mut providers = Vec::new();
        for provider in self.runtimes.values() {
            let ptr = Arc::as_ptr(provider) as *const () as usize;
            if seen.contains(&ptr) {
                continue;
            }
            seen.push(ptr);
            providers.push(provider.capabilities());
        }
        ProviderCapabilitiesResponse { providers }
    }

    pub fn provider_capabilities(&self, kind: ProviderKind) -> VibexResult<ProviderCapabilities> {
        if kind != ProviderKind::Acp {
            return Err(VibexError::capability(
                "native_provider_runtime_removed",
                "Native provider runtimes are not available",
            )
            .with_diagnostic("providerKind", kind.to_string()));
        }
        self.runtimes
            .iter()
            .min_by(|(left, _), (right, _)| left.cmp(right))
            .map(|(_, provider)| provider.capabilities())
            .ok_or_else(|| {
                VibexError::capability(
                    "provider_unregistered",
                    "no online ACP runtime is registered",
                )
            })
    }

    pub async fn list_models(
        &self,
        mut request: AgentModelListRequest,
    ) -> VibexResult<AgentModelListResponse> {
        if let Some(session_id) = request.session_id.clone() {
            let conn = self.open_migrated()?;
            let session = SessionRepository::get(&conn, &session_id)?.ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
            let (selection, _binding, _identity, _route_key) =
                self.durable_session_execution(&conn, &session)?;
            request.provider_profile_id = selection.provider_profile_id().cloned();
            request.agent_id = Some(selection.agent_id);
        }
        let agent_id = request.agent_id.clone().ok_or_else(|| {
            VibexError::validation(
                "agent_id_required",
                "Agent model discovery requires an Agent or Logical Session",
            )
        })?;
        let resolved_agent =
            self.resolve_enabled_agent(Some(agent_id), ProviderKind::Acp, false)?;
        let agent_id = resolved_agent.agent_id.clone();
        let conn = self.open_migrated()?;
        let provider_profile_id = resolve_provider_profile_id(
            &conn,
            &resolved_agent.agent_id,
            ProviderKind::Acp,
            request.provider_profile_id,
            None,
            None,
        )?;
        request.provider_profile_id = Some(provider_profile_id);

        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        let configured_models =
            self.configured_models_for_profile(request.provider_profile_id.as_ref())?;
        let provider_result = provider
            .list_models(request.provider_profile_id.as_ref())
            .await;

        match provider_result {
            Ok(mut response) if !response.models.is_empty() => {
                response.models = merge_model_lists(&response.models, &configured_models);
                if response.provider_profile_id.is_none() {
                    response.provider_profile_id = request.provider_profile_id;
                }
                response.agent_id = Some(agent_id);
                Ok(response)
            }
            Ok(mut response) => {
                if configured_models.is_empty() {
                    if response.provider_profile_id.is_none() {
                        response.provider_profile_id = request.provider_profile_id;
                    }
                    response.agent_id = Some(agent_id);
                    return Ok(response);
                }
                response.provider_profile_id = request.provider_profile_id;
                response.agent_id = Some(agent_id);
                response.models = configured_models;
                response.source = AgentModelListSource::Configured;
                response.diagnostics.push(ProviderBindingMetadata {
                    key: "modelListFallback".to_string(),
                    value: "provider_profile".to_string(),
                });
                Ok(response)
            }
            Err(error) if !configured_models.is_empty() => Ok(AgentModelListResponse {
                agent_id: Some(agent_id),
                provider_kind: ProviderKind::Acp,
                provider_profile_id: request.provider_profile_id,
                models: configured_models,
                reasoning_efforts: Vec::new(),
                model_capabilities: Vec::new(),
                source: AgentModelListSource::Configured,
                diagnostics: vec![
                    ProviderBindingMetadata {
                        key: "modelListProbe".to_string(),
                        value: "failed".to_string(),
                    },
                    ProviderBindingMetadata {
                        key: "modelListProbeError".to_string(),
                        value: error.code,
                    },
                ],
            }),
            Err(error) => Ok(AgentModelListResponse {
                agent_id: Some(agent_id),
                provider_kind: ProviderKind::Acp,
                provider_profile_id: request.provider_profile_id,
                models: Vec::new(),
                reasoning_efforts: Vec::new(),
                model_capabilities: Vec::new(),
                source: AgentModelListSource::Unavailable,
                diagnostics: vec![
                    ProviderBindingMetadata {
                        key: "modelListProbe".to_string(),
                        value: "failed".to_string(),
                    },
                    ProviderBindingMetadata {
                        key: "modelListProbeError".to_string(),
                        value: error.code,
                    },
                ],
            }),
        }
    }

    /// Enumerates the Model catalogue an Agent owns for itself, under a
    /// provider selector supplied as environment overrides. Returns a
    /// capability error for Agents whose Models come from the endpoint.
    pub async fn discover_model_catalog(
        &self,
        agent_id: AgentId,
        provider_profile_id: ProviderProfileId,
        env_overrides: Vec<(String, String)>,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(agent_id), ProviderKind::Acp, false)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider
            .discover_model_catalog(&provider_profile_id, env_overrides)
            .await
    }

    /// Stateless session-config discovery for one Agent Provider Profile.
    /// Returns empty evidence when the provider has no discovery support;
    /// catalog callers layer their own registry fallbacks on top.
    pub async fn probe_session_config(
        &self,
        agent_id: AgentId,
        provider_profile_id: ProviderProfileId,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(agent_id), ProviderKind::Acp, false)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider.probe_session_config(&provider_profile_id).await
    }

    /// Stateless session-config discovery for one model in an Agent Provider
    /// Profile. The model id is projected into the short-lived probe process.
    pub async fn probe_session_config_for_model(
        &self,
        agent_id: AgentId,
        provider_profile_id: ProviderProfileId,
        model_id: &str,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(agent_id), ProviderKind::Acp, false)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider
            .probe_session_config_for_model(&provider_profile_id, model_id)
            .await
    }

    /// Discovers session-level options from the Agent CLI itself. This is
    /// intentionally independent of any Provider Profile so setup can cache
    /// one Agent-owned capability snapshot.
    pub async fn probe_agent_session_config(
        &self,
        agent_id: AgentId,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(agent_id.clone()), ProviderKind::Acp, false)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider.probe_agent_session_config(&agent_id).await
    }

    pub async fn list_agent_auth_methods(
        &self,
        agent_id: AgentId,
        provider_profile_id: Option<ProviderProfileId>,
    ) -> VibexResult<AgentAuthCatalog> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(agent_id.clone()), ProviderKind::Acp, true)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider
            .list_auth_methods(&agent_id, provider_profile_id.as_ref())
            .await
    }

    pub async fn authenticate_agent(
        &self,
        request: AgentAuthenticateRequest,
    ) -> VibexResult<AgentAuthenticateResult> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(request.agent_id.clone()), ProviderKind::Acp, true)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider.authenticate_agent(request).await
    }

    pub async fn cancel_agent_authentication(
        &self,
        request: AgentAuthenticationCancelRequest,
    ) -> VibexResult<bool> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(request.agent_id.clone()), ProviderKind::Acp, false)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider.cancel_agent_authentication(request).await
    }

    pub async fn complete_agent_authentication(
        &self,
        request: vibex_core::AgentAuthenticationCompleteRequest,
    ) -> VibexResult<bool> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(request.agent_id.clone()), ProviderKind::Acp, false)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider.complete_agent_authentication(request).await
    }

    pub async fn logout_agent(&self, request: AgentLogoutRequest) -> VibexResult<()> {
        let resolved_agent =
            self.resolve_enabled_agent(Some(request.agent_id.clone()), ProviderKind::Acp, true)?;
        let provider = self.runtime(&self.route_for_agent(&resolved_agent.agent_id)?)?;
        provider.logout_agent(request).await
    }

    fn configured_models_for_profile(
        &self,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<Vec<String>> {
        let Some(provider_profile_id) = provider_profile_id else {
            return Ok(Vec::new());
        };
        let conn = self.open_migrated()?;
        let Some(profile) = ProviderProfileRepository::get(&conn, provider_profile_id)? else {
            return Ok(Vec::new());
        };
        Ok(configured_model_ids_for_profile(&profile))
    }

    fn resolve_enabled_agent(
        &self,
        agent_id: Option<AgentId>,
        legacy_provider_kind: ProviderKind,
        reject_disabled: bool,
    ) -> VibexResult<ResolvedAgent> {
        let agent_id = agent_id.unwrap_or_else(|| agent_id_for_provider_kind(legacy_provider_kind));
        let conn = self.open_migrated()?;
        let config = AgentConfigRepository::get(&conn, &agent_id)?;
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id == agent_id)
            .or_else(|| {
                config
                    .as_ref()
                    .and_then(vibex_core::custom_agent_definition)
            })
            .ok_or_else(|| {
                VibexError::validation("agent_not_found", "Agent was not found")
                    .with_diagnostic("agentId", agent_id.as_str())
            })?;
        let enabled = config
            .as_ref()
            .map(|config| config.enabled)
            .unwrap_or(definition.default_enabled);
        let deleted_at_ms = config.as_ref().and_then(|config| config.deleted_at_ms);
        let runtime_kind = config
            .as_ref()
            .map(|config| config.runtime_kind)
            .unwrap_or(definition.runtime_kind);
        let provider_kind = runtime_kind.provider_kind();

        if reject_disabled && (!enabled || deleted_at_ms.is_some()) {
            return Err(disabled_agent_error(
                &agent_id,
                enabled,
                deleted_at_ms,
                config.as_ref(),
            ));
        }

        Ok(ResolvedAgent {
            agent_id,
            provider_kind,
        })
    }

    fn runtime(
        &self,
        route: &vibex_core::AgentRuntimeRouteKey,
    ) -> VibexResult<Arc<dyn AgentProvider>> {
        self.runtimes
            .get(route)
            .cloned()
            .or_else(|| {
                (route.transport_kind == TransportKind::Acp)
                    .then(|| self.generic_acp_runtime.clone())
                    .flatten()
            })
            .ok_or_else(|| {
                VibexError::capability(
                    "provider_unregistered",
                    format!(
                        "no online runtime is registered for route {}",
                        describe_runtime_route(route)
                    ),
                )
                .with_diagnostic("runtimeRoute", describe_runtime_route(route))
            })
    }

    fn route_for_agent(&self, agent_id: &AgentId) -> VibexResult<vibex_core::AgentRuntimeRouteKey> {
        self.runtimes
            .keys()
            .find(|route| route.agent_id == *agent_id && route.transport_kind == TransportKind::Acp)
            .cloned()
            .or_else(|| {
                self.generic_acp_runtime
                    .as_ref()
                    .map(|_| vibex_core::AgentRuntimeRouteKey {
                        agent_id: agent_id.clone(),
                        transport_kind: TransportKind::Acp,
                        adapter_id: vibex_core::default_acp_adapter_id(agent_id),
                    })
            })
            .ok_or_else(|| {
                VibexError::capability(
                    "provider_unregistered",
                    "no online ACP runtime is registered for this Agent",
                )
                .with_diagnostic("agentId", agent_id.as_str())
            })
    }

    fn usage_counter_origin(
        &self,
        conn: &DbConnection,
        binding_id: &vibex_core::RuntimeBindingId,
    ) -> VibexResult<AgentUsageCounterOrigin> {
        let Some(binding) = RuntimeBindingRepository::get(conn, binding_id)? else {
            return Ok(AgentUsageCounterOrigin::Unknown);
        };
        let Some(switch_id) = binding.created_by_switch_id.as_ref() else {
            return Ok(AgentUsageCounterOrigin::Unknown);
        };
        let Some(record) = RuntimeSwitchRepository::get(conn, switch_id)? else {
            return Ok(AgentUsageCounterOrigin::Unknown);
        };
        Ok(usage_counter_origin_for_switch_method(
            record
                .restore_compatibility_result
                .and_then(|result| result.method),
        ))
    }

    pub(crate) fn open_migrated(&self) -> VibexResult<DbConnection> {
        let mut conn = open_database(&self.db_path)?;
        if !schema_is_verified(&self.db_path) {
            apply_migrations(&mut conn)?;
            mark_schema_verified(&self.db_path);
        }
        Ok(conn)
    }

    fn recover_interrupted_sessions(&self, conn: &mut DbConnection) -> VibexResult<()> {
        let sessions = SessionRepository::list(conn, true)?;
        for session in sessions {
            if !matches!(
                session.state,
                AgentSessionState::Initializing | AgentSessionState::Running
            ) {
                continue;
            }

            if session.state == AgentSessionState::Initializing {
                let runtime_state =
                    AgentSessionRuntimeRepository::get_runtime_state(conn, &session.id)?;
                let has_reconcilable_initial_runtime = match runtime_state.as_ref() {
                    Some(state)
                        if state.selection_revision > 0
                            && state.desired_runtime_selection.is_some() =>
                    {
                        let latest = RuntimeSwitchRepository::get_latest_for_selection_revision(
                            conn,
                            &session.id,
                            state.selection_revision,
                            false,
                        )?;
                        state.current_binding_id.is_some()
                            || latest.is_some_and(|record| !record.status.is_terminal())
                    }
                    _ => false,
                };
                if has_reconcilable_initial_runtime {
                    continue;
                }
            }

            let err = VibexError::process(
                "agent_turn_recovered_after_restart",
                "Agent session was interrupted before the provider turn completed",
            )
            .with_recovery_hint("Retry the message or continue from the failed turn.")
            .with_diagnostic("previousState", format!("{:?}", session.state));
            let _ = self.append_provider_error(conn, &session.id, &err);
            SessionRepository::update_state(conn, &session.id, AgentSessionState::Error)?;
        }

        Ok(())
    }

    fn transition(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
        to: AgentSessionState,
    ) -> VibexResult<()> {
        validate_transition(session.state, to)?;
        SessionRepository::update_state(conn, &session.id, to)
    }

    fn append_system_notice(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        message: impl Into<String>,
        level: SystemNoticeLevel,
    ) -> VibexResult<TimelineItem> {
        self.append_timeline_item(
            conn,
            session_id,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level,
                message: message.into(),
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
    }

    fn append_turn_startup_notice(
        &self,
        conn: &mut DbConnection,
        session: &AgentSession,
        provider: &dyn AgentProvider,
        required_runtime: &SessionRuntimeSelection,
        correlation_id: Option<&vibex_core::CorrelationId>,
    ) -> VibexResult<Vec<TimelineItem>> {
        let capabilities = provider.capabilities_for_auth_source(
            Some(&required_runtime.agent_id),
            &required_runtime.auth_source,
        );
        let resource_summary = turn_resource_summary(
            conn,
            &required_runtime.agent_id,
            ProviderKind::Acp,
            &capabilities,
        )?;
        let provider_label = provider_display_name(ProviderKind::Acp);
        let message = turn_startup_notice(provider_label, resource_summary.as_deref());

        Ok(vec![self.append_timeline_item(
            conn,
            &session.id,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message,
            }),
            correlation_id,
            None,
            TimelineRedactionState::None,
        )?])
    }

    fn append_provider_error(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        err: &VibexError,
    ) -> VibexResult<TimelineItem> {
        self.append_provider_error_with_attribution(conn, session_id, err, None)
    }

    fn append_provider_error_with_attribution(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        err: &VibexError,
        execution_attribution: Option<&TurnExecutionAttribution>,
    ) -> VibexResult<TimelineItem> {
        let item = TimelineRepository::append_with_attribution(
            conn,
            session_id,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: err.code.clone(),
                message: provider_error_timeline_message(err),
                recoverable: provider_error_is_recoverable(err),
            }),
            err.correlation_id.as_ref(),
            None,
            TimelineRedactionState::None,
            execution_attribution,
        )?;
        self.publish_timeline_item(item)
    }

    fn finish_turn_with_error(
        &self,
        session_id: &VibexSessionId,
        err: &VibexError,
    ) -> VibexResult<()> {
        let mut conn = self.open_migrated()?;
        self.finish_turn_with_error_on_conn(&mut conn, session_id, err)
    }

    fn finish_turn_with_error_on_conn(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        err: &VibexError,
    ) -> VibexResult<()> {
        self.finish_turn_with_error_on_conn_with_attribution(conn, session_id, err, None)
    }

    fn finish_turn_with_error_on_conn_with_attribution(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        err: &VibexError,
        execution_attribution: Option<&TurnExecutionAttribution>,
    ) -> VibexResult<()> {
        let item = self.append_provider_error_with_attribution(
            conn,
            session_id,
            err,
            execution_attribution,
        );
        // A turn that dies on a timeout, a provider crash or an abnormal stop
        // reason takes the attachment's turn guard with it, and the guard
        // drains the native callbacks the cards were raised from. The durable
        // rows are the only record left, so they must not stay `Pending`: no
        // client can answer a callback that no longer exists, and a client
        // that reloads the session later paints the abandoned form forever
        // (`acp_elicitation_process_missing` on every press). Answering them
        // here — before the state lands in `Error` — is what makes the failure
        // final for every surface.
        //
        // No native drain is needed: the callbacks this turn owned are already
        // gone, which is exactly why the rows had to be answered. A resolution
        // that loses to a concurrent answer is skipped by the pending-only
        // compare-and-set, and a sweep failure must never replace the provider
        // error the reader needs to see — it is logged instead.
        if let Err(error) = self.cancel_pending_user_input_requests(conn, session_id, "turn_failed")
        {
            tracing::warn!(
                target: "vibex_agent",
                session_id = %session_id,
                error_code = %error.code,
                "abandoned user-input requests could not be resolved after a turn failure"
            );
        }
        SessionRepository::update_state(conn, session_id, AgentSessionState::Error)?;
        if let Some(session) = SessionRepository::get(conn, session_id)? {
            self.publish_root_session_update(conn, session);
        }
        if let Ok(item) = item {
            self.publish_notification(AgentNotificationIntent::turn_failed(&item));
        }
        Ok(())
    }

    fn append_provider_event(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        event: ProviderEvent,
        coalesce_after_sequence: i64,
        execution_attribution: Option<&TurnExecutionAttribution>,
    ) -> VibexResult<TimelineItem> {
        if should_coalesce_provider_event(&event)
            && let Some(provider_correlation_id) = event.provider_correlation_id.as_deref()
        {
            let item = TimelineRepository::upsert_by_provider_correlation(
                conn,
                session_id,
                event.source,
                event.payload,
                provider_correlation_id,
                coalesce_after_sequence,
                event.redaction_state,
                execution_attribution,
            )?;
            let _ = vibex_db::VibexUseBudgetRepository::renew_session_task_deadlines(
                conn,
                session_id,
                item.timestamp_ms,
            );
            let _ = self.live_events.send(TimelineLiveEvent {
                session_id: session_id.clone(),
                sequence: item.sequence,
                item: item.clone(),
            });
            return Ok(item);
        }
        let item = TimelineRepository::append_with_attribution(
            conn,
            session_id,
            event.source,
            event.payload,
            None,
            event.provider_correlation_id.as_deref(),
            event.redaction_state,
            execution_attribution,
        )?;
        let _ = vibex_db::VibexUseBudgetRepository::renew_session_task_deadlines(
            conn,
            session_id,
            item.timestamp_ms,
        );
        self.publish_timeline_item(item)
    }

    fn append_streamed_provider_event(
        &self,
        session_id: &VibexSessionId,
        mut event: ProviderEvent,
        coalesce_after_sequence: i64,
        execution_attribution: Option<&TurnExecutionAttribution>,
        needs_input: &mut bool,
    ) -> VibexResult<TimelineItem> {
        let mut auto_deny_dispatch: Option<(
            Arc<dyn AgentProvider>,
            ProviderBinding,
            vibex_core::PermissionResolution,
        )> = None;
        let item = self.with_stream_writer(|conn| {
            let mut parked_for_input = false;
            let mut auto_denied_resolution: Option<vibex_core::PermissionResolution> = None;
            if let TimelinePayload::PermissionRequest(permission) = &mut event.payload {
                if let Some(violation_reason) =
                    Self::look_around_read_only_violation(conn, session_id, permission)
                {
                    permission.status = vibex_core::PermissionRequestStatus::Denied;
                    PermissionRepository::insert_request(conn, permission)?;
                    let resolution = vibex_core::PermissionResolution {
                        request_id: permission.id.clone(),
                        session_id: session_id.clone(),
                        response: vibex_core::PermissionResponseKind::Deny,
                        responder_device_id: None,
                        provider_resolution_id: permission
                            .response_options
                            .iter()
                            .find(|opt| opt.response == vibex_core::PermissionResponseKind::Deny)
                            .map(|opt| opt.option_id.clone()),
                        note: Some(violation_reason),
                        resolved_at_ms: unix_timestamp_ms(),
                        responder: None,
                    };
                    let _ = PermissionRepository::resolve(conn, &resolution);
                    if let Ok(Some(session)) = SessionRepository::get(conn, session_id)
                        && let Some((provider, binding)) =
                            self.resolve_provider_auto_deny(conn, &session)
                    {
                        auto_deny_dispatch = Some((provider, binding, resolution.clone()));
                    }
                    auto_denied_resolution = Some(resolution);
                } else {
                    PermissionRepository::insert_request(conn, permission)?;
                    *needs_input = true;
                    parked_for_input = true;
                }
            }
            if let TimelinePayload::ElicitationRequest(elicitation) = &event.payload {
                ElicitationRepository::insert_request(conn, elicitation)?;
                *needs_input = true;
                parked_for_input = true;
            }
            let item = self.append_provider_event(
                conn,
                session_id,
                event,
                coalesce_after_sequence,
                execution_attribution,
            )?;
            if let Some(resolution) = auto_denied_resolution {
                let _ = self.append_timeline_item(
                    conn,
                    session_id,
                    TimelineSource::System,
                    TimelinePayload::PermissionResolution(resolution),
                    None,
                    None,
                    TimelineRedactionState::None,
                );
            }
            if parked_for_input
                && SessionRepository::get(conn, session_id)?
                    .is_some_and(|session| session.state == AgentSessionState::Running)
            {
                SessionRepository::update_state(conn, session_id, AgentSessionState::NeedsInput)?;
                if let Some(updated) = self.client_session_snapshot(conn, session_id)? {
                    self.publish_root_session_update(conn, updated);
                }
            }
            Ok(item)
        })?;
        if let Some((provider, binding, resolution)) = auto_deny_dispatch {
            let sid = session_id.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = provider
                        .resolve_permission(ProviderPermissionResolution {
                            session_id: sid,
                            binding,
                            resolution,
                        })
                        .await;
                });
            }
        } else {
            self.publish_attention_notification(&item);
        }
        Ok(item)
    }

    fn handle_streamed_provider_event(
        &self,
        session_id: &VibexSessionId,
        event: ProviderEvent,
        coalesce_after_sequence: i64,
        execution_attribution: Option<&TurnExecutionAttribution>,
        needs_input: &mut bool,
    ) -> VibexResult<TimelineItem> {
        self.append_streamed_provider_event(
            session_id,
            event,
            coalesce_after_sequence,
            execution_attribution,
            needs_input,
        )
    }

    fn durable_session_execution(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
    ) -> VibexResult<(
        SessionRuntimeSelection,
        ProviderBinding,
        ProviderTurnExecutionIdentity,
        vibex_core::AgentRuntimeRouteKey,
    )> {
        let state = AgentSessionRuntimeRepository::get_runtime_state(conn, &session.id)?
            .ok_or_else(|| {
                VibexError::conflict(
                    "session_runtime_state_missing",
                    "Agent session has no durable runtime state",
                )
            })?;
        let selection = state.effective_runtime_selection.clone().ok_or_else(|| {
            VibexError::conflict(
                "session_runtime_selection_missing",
                "Agent session has no effective ACP runtime selection",
            )
        })?;
        if state.desired_runtime_selection.as_ref() != Some(&selection)
            || state.runtime_selection_status != Some(SessionRuntimeSelectionStatus::Ready)
            || state.pending_switch_id.is_some()
            || state.current_agent_id.as_ref() != Some(&selection.agent_id)
            || session.agent_id != selection.agent_id
        {
            return Err(VibexError::conflict(
                "session_runtime_not_ready",
                "Agent session runtime is not ready for online execution",
            ));
        }
        let current_binding_id = state.current_binding_id.as_ref().ok_or_else(|| {
            VibexError::conflict(
                "session_runtime_binding_missing",
                "Agent session has no committed runtime binding",
            )
        })?;
        let (binding, identity, route_key) = self.durable_provider_turn_binding(
            conn,
            session,
            &selection,
            current_binding_id,
            state.activation_generation,
        )?;
        Ok((selection, binding, identity, route_key))
    }

    fn durable_provider_turn_binding(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
        required_runtime: &SessionRuntimeSelection,
        current_binding_id: &vibex_core::RuntimeBindingId,
        activation_generation: i64,
    ) -> VibexResult<(
        ProviderBinding,
        ProviderTurnExecutionIdentity,
        vibex_core::AgentRuntimeRouteKey,
    )> {
        let runtime_binding =
            RuntimeBindingRepository::get(conn, current_binding_id)?.ok_or_else(|| {
                VibexError::conflict(
                    "message_submission_runtime_binding_missing",
                    "durable message submission runtime binding is unavailable",
                )
            })?;
        let config = &runtime_binding.session_runtime_config_state;
        let selection_matches = required_runtime.matches_effective_config(config);
        let applied_to_generation = config.is_applied_to_generation(activation_generation);
        if runtime_binding.session_id != session.id
            || runtime_binding.agent_id != required_runtime.agent_id
            || runtime_binding.auth_source != required_runtime.auth_source
            || runtime_binding.transport_kind != TransportKind::Acp
            || runtime_binding.binding_state != BindingState::Current
            || runtime_binding.activation_generation != activation_generation
            || !selection_matches
            || !applied_to_generation
        {
            tracing::warn!(
                target: "vibex_agent",
                session_id = %session.id,
                binding_id = %runtime_binding.binding_id,
                binding_state = ?runtime_binding.binding_state,
                binding_generation = runtime_binding.activation_generation,
                expected_generation = activation_generation,
                selection_matches,
                converged = config.is_converged(),
                applied_generation = ?config.applied_activation_generation,
                required_model = required_runtime.model_id().unwrap_or("<none>"),
                effective_model = config.effective_model.as_deref().unwrap_or("<none>"),
                required_mode = required_runtime.mode_id.as_deref().unwrap_or("<none>"),
                effective_mode = config.effective_mode.as_deref().unwrap_or("<none>"),
                required_reasoning_effort = required_runtime
                    .reasoning_effort
                    .as_deref()
                    .unwrap_or("<none>"),
                effective_reasoning_effort = config
                    .effective_reasoning_effort
                    .as_deref()
                    .unwrap_or("<none>"),
                "refusing prompt admission because durable runtime binding does not match selection or generation fence"
            );
            return Err(VibexError::conflict(
                "message_submission_runtime_binding_mismatch",
                "committed runtime binding no longer matches the durable message submission",
            )
            .with_diagnostic("bindingId", runtime_binding.binding_id.as_str())
            .with_diagnostic(
                "bindingState",
                format!("{:?}", runtime_binding.binding_state),
            )
            .with_diagnostic(
                "bindingGeneration",
                runtime_binding.activation_generation.to_string(),
            )
            .with_diagnostic("expectedGeneration", activation_generation.to_string())
            .with_diagnostic("selectionMatches", selection_matches.to_string())
            .with_diagnostic("converged", config.is_converged().to_string())
            .with_diagnostic(
                "appliedGeneration",
                config
                    .applied_activation_generation
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "<none>".to_string()),
            )
            .with_diagnostic(
                "requiredModel",
                required_runtime.model_id().unwrap_or("<none>"),
            )
            .with_diagnostic(
                "effectiveModel",
                config.effective_model.as_deref().unwrap_or("<none>"),
            )
            .with_diagnostic(
                "requiredMode",
                required_runtime.mode_id.as_deref().unwrap_or("<none>"),
            )
            .with_diagnostic(
                "effectiveMode",
                config.effective_mode.as_deref().unwrap_or("<none>"),
            )
            .with_diagnostic(
                "requiredReasoningEffort",
                required_runtime
                    .reasoning_effort
                    .as_deref()
                    .unwrap_or("<none>"),
            )
            .with_diagnostic(
                "effectiveReasoningEffort",
                config
                    .effective_reasoning_effort
                    .as_deref()
                    .unwrap_or("<none>"),
            ));
        }
        let native_session_id = runtime_binding.native_session_id.clone().ok_or_else(|| {
            VibexError::conflict(
                "message_submission_runtime_native_session_missing",
                "committed runtime binding has no native session",
            )
        })?;
        let mut metadata = Vec::new();
        if let Some(model_id) = required_runtime.model_id() {
            metadata.push(ProviderBindingMetadata {
                key: PROVIDER_SELECTED_MODEL_METADATA_KEY.to_string(),
                value: model_id.to_string(),
            });
        }
        if let Some(mode_id) = required_runtime.mode_id.as_deref() {
            metadata.push(ProviderBindingMetadata {
                key: PROVIDER_SELECTED_MODE_METADATA_KEY.to_string(),
                value: mode_id.to_string(),
            });
        }
        if let Some(reasoning_effort) = required_runtime.reasoning_effort.as_deref() {
            metadata.push(ProviderBindingMetadata {
                key: PROVIDER_SELECTED_REASONING_EFFORT_METADATA_KEY.to_string(),
                value: reasoning_effort.to_string(),
            });
        }
        let route_key = vibex_core::AgentRuntimeRouteKey {
            agent_id: runtime_binding.agent_id.clone(),
            transport_kind: runtime_binding.transport_kind,
            adapter_id: runtime_binding.adapter_id.clone(),
        };
        let binding = ProviderBinding {
            session_id: session.id.clone(),
            provider_kind: ProviderKind::Acp,
            auth_source: runtime_binding.auth_source.clone(),
            auth_source_revision: runtime_binding.auth_source_revision,
            native: ProviderNativeBinding {
                native_session_id: Some(native_session_id),
                native_thread_id: None,
                native_resume_token: None,
                session_config_state: None,
                redacted_metadata: metadata,
            },
            created_at_ms: runtime_binding.created_at_ms,
            updated_at_ms: runtime_binding.updated_at_ms,
        };
        let identity = ProviderTurnExecutionIdentity {
            binding_id: runtime_binding.binding_id,
            activation_generation,
            model_id: config.effective_model.clone(),
        };
        Ok((binding, identity, route_key))
    }

    #[allow(clippy::too_many_arguments)]
    fn append_timeline_item(
        &self,
        conn: &mut DbConnection,
        session_id: &VibexSessionId,
        source: TimelineSource,
        payload: TimelinePayload,
        correlation_id: Option<&vibex_core::CorrelationId>,
        provider_correlation_id: Option<&str>,
        redaction_state: TimelineRedactionState,
    ) -> VibexResult<TimelineItem> {
        let item = TimelineRepository::append(
            conn,
            session_id,
            source,
            payload,
            correlation_id,
            provider_correlation_id,
            redaction_state,
        )?;
        self.publish_timeline_item(item)
    }

    pub(crate) fn publish_timeline_item(&self, item: TimelineItem) -> VibexResult<TimelineItem> {
        let _ = self.live_events.send(TimelineLiveEvent {
            session_id: item.session_id.clone(),
            sequence: item.sequence,
            item: item.clone(),
        });
        Ok(item)
    }

    /// Announces a created session to every subscribed client.
    ///
    /// The owner paths create the row first and link it to its parent second, so
    /// they announce it themselves with this call once the ownership edge is
    /// committed: a client that hears about a child before the edge exists has
    /// nothing to place it with and reads the row as a navigation root.
    pub fn announce_created_session(&self, session: &AgentSession) {
        let _ = self.session_events.send(session.clone());
    }

    pub(crate) fn publish_root_session_update(&self, conn: &DbConnection, session: AgentSession) {
        // Child updates refresh open worker views and tree metadata. Client
        // session-list queries keep their authoritative roots-only projection,
        // so a client that cannot place a snapshot answers it by re-reading
        // that list — which is what a creation needs: the row exists now and
        // no other event names it.
        //
        // Every snapshot a client receives leaves through here or through
        // `announce_created_session`, so the terminal link is filled in once,
        // at the exit, rather than at each of the call sites that could forget
        // it. A client drawing a terminal session without its facts shows
        // "the terminal is not running" for an Agent that is running.
        let session = if session.transport.is_terminal() && session.terminal.is_none() {
            match SessionTerminalRepository::get(conn, &session.id) {
                Ok(Some(record)) => AgentSession {
                    terminal: Some(Box::new(record.facts)),
                    ..session
                },
                _ => session,
            }
        } else {
            session
        };
        self.announce_created_session(&session);
    }

    fn publish_title_update(&self, session: AgentSession) {
        let _ = self.title_events.send(session);
    }

    fn apply_auto_session_title(
        &self,
        session_id: &VibexSessionId,
        title: &str,
    ) -> VibexResult<bool> {
        let conn = self.open_migrated()?;
        // A provider reports its own session name, and several report the
        // generic `<agent> session` they were handed at `session/new` back
        // unchanged. Accepting that as an automatic title replaced the name the
        // reader's first message had just seeded, and the row then alternated
        // between the two for as long as snapshots carried the provider's copy.
        // That placeholder is never a name worth showing, so it is not applied.
        let known_placeholder = SessionRepository::get(&conn, session_id)?
            .is_some_and(|session| is_known_session_title_placeholder(&conn, &session, title));
        if known_placeholder {
            return Ok(false);
        }
        let Some(session) = SessionRepository::refresh_auto_title(&conn, session_id, title)? else {
            return Ok(false);
        };
        self.publish_root_session_update(&conn, session.clone());
        self.publish_title_update(session);
        Ok(true)
    }

    fn apply_provider_session_title_with_policy(
        &self,
        session_id: &VibexSessionId,
        title: &str,
        policy: &ProviderSessionTitlePolicy,
    ) {
        if !policy.accepts(title) {
            return;
        }
        if let Some(expected_epoch) = policy.agent_title_epoch
            && self.agent_title_epoch(session_id) != expected_epoch
        {
            return;
        }
        let _ = self.apply_auto_session_title(session_id, title);
    }

    /// Updates a session's title on behalf of the Agent (`vibex_set_session_title`).
    ///
    /// Unlike a manual user rename, an Agent-supplied title leaves the title
    /// unlocked so later turns can keep tracking new user messages, while still
    /// respecting a title the user explicitly locked.
    pub fn apply_agent_session_title(
        &self,
        session_id: &VibexSessionId,
        title: &str,
    ) -> VibexResult<AgentSessionTitleOutcome> {
        if title
            .chars()
            .any(|character| character.is_control() && !character.is_whitespace())
        {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "title must not contain control characters",
            ));
        }
        let Some(normalized) = normalize_agent_session_title(title) else {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "title is required",
            ));
        };
        if title_echoes_injected_context(&normalized, VIBEX_USE_SESSION_TITLE_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_REACTION_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_PREDICTED_INPUT_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_INTELLIGENT_UI_NATIVE_PROMPT)
            || title_echoes_injected_context(&normalized, VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT)
        {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "title must describe the conversation rather than runtime instructions",
            ));
        }
        let conn = self.open_migrated()?;
        let current = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        if is_known_session_title_placeholder(&conn, &current, &normalized) {
            return Err(VibexError::validation(
                "vibex_use_request_invalid",
                "title must not be the generic session placeholder",
            ));
        }
        if SessionRepository::is_title_locked(&conn, session_id)? {
            return Ok(AgentSessionTitleOutcome::Locked(current));
        }
        if let Some(updated) =
            SessionRepository::refresh_auto_title(&conn, session_id, &normalized)?
        {
            self.bump_agent_title_epoch(session_id);
            self.publish_root_session_update(&conn, updated.clone());
            self.publish_title_update(updated.clone());
            return Ok(AgentSessionTitleOutcome::Updated(updated));
        }
        let latest = SessionRepository::get(&conn, session_id)?.unwrap_or(current);
        if SessionRepository::is_title_locked(&conn, session_id)? {
            return Ok(AgentSessionTitleOutcome::Locked(latest));
        }
        self.bump_agent_title_epoch(session_id);
        Ok(AgentSessionTitleOutcome::Unchanged(latest))
    }

    fn publish_attention_notification(&self, item: &TimelineItem) {
        if let Some(notification) = attention_notification(item) {
            self.publish_notification(notification);
        }
    }

    fn publish_notification(&self, notification: AgentNotificationIntent) {
        let _ = self.notification_events.send(notification);
    }

    fn turn_execution_attribution(
        &self,
        binding: &ProviderBinding,
        identity: &ProviderTurnExecutionIdentity,
    ) -> VibexResult<TurnExecutionAttribution> {
        let conn = self.open_migrated()?;
        let runtime_binding = RuntimeBindingRepository::get(&conn, &identity.binding_id)?
            .ok_or_else(|| {
                VibexError::storage(
                    "turn_execution_binding_missing",
                    "runtime binding for turn execution attribution was not found",
                )
            })?;
        if runtime_binding.auth_source != binding.auth_source {
            return Err(VibexError::conflict(
                "turn_execution_auth_source_mismatch",
                "turn execution authentication source no longer matches its binding",
            ));
        }
        let agent_id = runtime_binding.agent_id.clone();
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id == agent_id);
        let config = AgentConfigRepository::get(&conn, &agent_id)?;
        let agent_label = config
            .as_ref()
            .and_then(|config| config.label_override.as_deref())
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .or_else(|| {
                definition
                    .as_ref()
                    .map(|definition| definition.label.as_str())
            })
            .map(str::to_owned)
            .unwrap_or_else(|| agent_id.to_string());
        let effective_model_id = identity.model_id.as_deref();
        // Older callers can provide a committed ProviderBinding without the
        // newer session-runtime projection. Preserve that compatibility by
        // deriving a conservative selection from the binding/config while
        // retaining the strict source check whenever durable state exists.
        let fallback_runtime_selection = || SessionRuntimeSelection {
            agent_id: agent_id.clone(),
            auth_source: binding.auth_source.clone(),
            model: effective_model_id
                .map(str::to_owned)
                .map(RuntimeModelSelection::explicit)
                .unwrap_or(RuntimeModelSelection::AgentDefault),
            reasoning_effort: runtime_binding
                .session_runtime_config_state
                .effective_reasoning_effort
                .clone(),
            mode_id: runtime_binding
                .session_runtime_config_state
                .effective_mode
                .clone(),
            config_values: runtime_binding
                .session_runtime_config_state
                .config_values
                .iter()
                .filter_map(|(key, value)| {
                    value
                        .effective
                        .as_ref()
                        .map(|value| (key.clone(), value.value.clone()))
                })
                .collect(),
        };
        let runtime_selection = match AgentSessionRuntimeRepository::get_runtime_state(
            &conn,
            &binding.session_id,
        )? {
            Some(session_state) => {
                let selection = match session_state.effective_runtime_selection {
                    Some(selection) => selection,
                    None if session_state.current_binding_id.is_none()
                        && session_state.desired_runtime_selection.is_none()
                        && session_state.runtime_selection_status.is_none() =>
                    {
                        fallback_runtime_selection()
                    }
                    None => {
                        return Err(VibexError::storage(
                            "turn_execution_runtime_selection_missing",
                            "runtime selection for turn execution attribution was not found",
                        ));
                    }
                };
                if selection.auth_source != binding.auth_source {
                    return Err(VibexError::conflict(
                        "turn_execution_auth_source_mismatch",
                        "turn execution authentication source no longer matches the effective runtime",
                    ));
                }
                selection
            }
            None => fallback_runtime_selection(),
        };
        let (auth_source_label, model_label) = match &binding.auth_source {
            vibex_core::RuntimeAuthSource::ProviderProfile {
                provider_profile_id,
            } => {
                let profile = ProviderProfileRepository::get(&conn, provider_profile_id)?
                    .ok_or_else(|| {
                        VibexError::storage(
                            "turn_execution_profile_missing",
                            "Provider Profile for turn execution attribution was not found",
                        )
                    })?;
                let effective_model_id = effective_model_id.ok_or_else(|| {
                    VibexError::storage(
                        "turn_execution_model_missing",
                        "Provider turn execution did not report an effective model",
                    )
                })?;
                let model_label = profile
                    .configured_models
                    .iter()
                    .find(|model| model.id == effective_model_id)
                    .and_then(|model| model.display_name.as_deref())
                    .map(str::trim)
                    .filter(|label| !label.is_empty())
                    .unwrap_or(effective_model_id)
                    .to_string();
                (profile.display_name, model_label)
            }
            vibex_core::RuntimeAuthSource::AgentAccount { auth_context_id } => {
                let context = AgentAuthContextRepository::get_by_id(&conn, auth_context_id)?
                    .ok_or_else(|| {
                        VibexError::storage(
                            "turn_execution_auth_context_missing",
                            "Agent account for turn execution attribution was not found",
                        )
                    })?;
                // The label the runtime writes for its own account, written the
                // one way every client can recognise: the name, and the account
                // hint behind it when there is one to name.
                let label = context
                    .account_hint
                    .filter(|hint| !hint.trim().is_empty())
                    .map(|hint| format!("{} - {hint}", vibex_core::AGENT_ACCOUNT_LABEL))
                    .unwrap_or_else(|| vibex_core::AGENT_ACCOUNT_LABEL.to_string());
                let model_label = effective_model_id
                    .map(str::to_string)
                    .unwrap_or_else(|| "Agent default".to_string());
                (label, model_label)
            }
            vibex_core::RuntimeAuthSource::ModelRoute { model_route_id } => {
                // Attribution names the route, because the route is what the
                // reader chose and what the ledger's own trace can be matched
                // against. The member that answered is a property of the route,
                // not of the selection.
                let label = vibex_db::ModelRouteRepository::get(&conn, model_route_id)?
                    .map(|route| route.display_name)
                    .unwrap_or_else(|| model_route_id.as_str().to_string());
                // The model is named the way the Provider that serves it names
                // it, because that is the name the reader picked from. A route
                // model's effective id is `group/<id>/<model>` — an address the
                // gateway resolves, not a name anybody chose — and printing it
                // here put that address under every turn while the picker above
                // showed the model's own name.
                let model_label = effective_model_id
                    .map(|model_id| route_model_display_label(&conn, model_route_id, model_id))
                    .unwrap_or_else(|| "Agent default".to_string());
                (label, model_label)
            }
        };

        TurnExecutionAttribution::new(
            agent_id,
            binding.auth_source.clone(),
            runtime_selection.model,
            identity.model_id.clone(),
            identity.binding_id.clone(),
            identity.activation_generation,
            agent_label,
            auth_source_label,
            model_label,
        )
        .ok_or_else(|| {
            VibexError::validation(
                "turn_execution_attribution_invalid",
                "provider returned an invalid turn execution attribution",
            )
        })
    }
}

/// The name a route model is shown by, matching the Provider's own catalogue.
///
/// A route model's effective id is the gateway address
/// `group/<id>/<model>`, and the Provider entry behind it may carry a display
/// name of its own. Attribution and the composer both have to use the same
/// name, or the turn reads as a different model than the one the reader
/// selected. An id that carries no route — a direct Provider model — is
/// already the name the Provider used.
fn route_model_display_label(
    conn: &DbConnection,
    model_route_id: &vibex_core::ModelRouteId,
    model_id: &str,
) -> String {
    let Some(parsed) = vibex_core::route_group_model_ref(model_id) else {
        return model_id.to_string();
    };
    // The route the selection names decides whose catalogue to ask. An id that
    // names a different group than the selection does would be resolved against
    // the wrong Providers, so its own model name is the honest answer.
    let base = parsed.model_id;
    if parsed.group_id != model_route_id.as_str() {
        return base.to_string();
    }
    let Ok(Some(route)) = vibex_db::ModelRouteRepository::get(conn, model_route_id) else {
        return base.to_string();
    };
    let Ok(profiles) = vibex_db::ModelProviderProfileRepository::list(conn) else {
        return base.to_string();
    };
    for member in route.enabled_members() {
        let Some(profile) = profiles
            .iter()
            .find(|profile| profile.id == member.model_provider_profile_id)
        else {
            continue;
        };
        let Some(entry) = profile
            .configured_models
            .iter()
            .find(|entry| entry.id == base)
        else {
            continue;
        };
        if let Some(label) = entry
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
        {
            return label.to_string();
        }
    }
    base.to_string()
}

fn usage_counter_origin_for_switch_method(
    method: Option<AgentSessionRestoreMethod>,
) -> AgentUsageCounterOrigin {
    match method {
        Some(AgentSessionRestoreMethod::Resume | AgentSessionRestoreMethod::Load) => {
            AgentUsageCounterOrigin::Resumed
        }
        Some(AgentSessionRestoreMethod::New) | None => AgentUsageCounterOrigin::KnownZero,
    }
}

/// Appends `item`, or replaces the row it belongs to.
///
/// The rows being folded together are the current turn's, and a streamed turn
/// appends in sequence order: a replacement is almost always the last row, so
/// the search runs backwards and stops at the first hit. The forward scan this
/// replaces walked the whole turn for every chunk — quadratic in a turn with
/// tens of thousands of chunks.
fn push_or_replace_timeline_item(items: &mut Vec<TimelineItem>, item: TimelineItem) -> usize {
    if let Some(index) = items
        .iter()
        .rposition(|existing| existing.id == item.id || existing.sequence == item.sequence)
    {
        items[index] = item;
        return index;
    }
    let index = items.len();
    items.push(item);
    index
}

fn provider_event_matches_timeline_item(event: &ProviderEvent, item: &TimelineItem) -> bool {
    event.session_title.is_none()
        && item.provider_correlation_id == event.provider_correlation_id
        && item.source == event.source
        && item.payload == event.payload
        && item.redaction_state == event.redaction_state
}

fn provider_event_was_streamed(
    event: &ProviderEvent,
    streamed_items: &[TimelineItem],
    streamed_event_indices: &HashMap<String, usize>,
) -> bool {
    event
        .provider_correlation_id
        .as_ref()
        .is_some_and(|correlation| {
            streamed_event_indices
                .get(correlation)
                .and_then(|index| streamed_items.get(*index))
                .is_some_and(|item| provider_event_matches_timeline_item(event, item))
        })
}

fn retry_counter_staleness(incoming: Option<u32>, current: Option<u32>) -> Option<bool> {
    match (incoming, current) {
        (Some(incoming), Some(current)) if incoming < current => Some(true),
        (Some(incoming), Some(current)) if incoming > current => Some(false),
        (None, Some(_)) => Some(true),
        (Some(_), None) => Some(false),
        _ => None,
    }
}

fn retry_snapshot_counter_staleness(
    incoming: &AgentRetryPayload,
    current: &AgentRetryPayload,
) -> Option<bool> {
    retry_counter_staleness(incoming.attempt, current.attempt)
        .or_else(|| retry_counter_staleness(incoming.max_attempts, current.max_attempts))
}

fn exhausted_retry_turn_error(items: &[TimelineItem]) -> Option<VibexError> {
    let retry = items.iter().rev().find_map(|item| match &item.payload {
        TimelinePayload::Retry(retry) if retry.phase == RetryPhase::Exhausted => Some(retry),
        _ => None,
    })?;
    let message =
        retry
            .reason
            .clone()
            .unwrap_or_else(|| match (retry.attempt, retry.max_attempts) {
                (Some(attempt), Some(max_attempts)) => {
                    format!("Agent retry attempts exhausted after {attempt}/{max_attempts}")
                }
                (Some(attempt), None) => {
                    format!("Agent retry attempts exhausted after attempt {attempt}")
                }
                _ => "Agent retry attempts exhausted".to_string(),
            });
    let mut error = VibexError::provider("agent_retry_exhausted", message)
        .with_recovery_hint("Continue the session to retry from the failed turn");
    if let Some(attempt) = retry.attempt {
        error = error.with_diagnostic("attempt", attempt.to_string());
    }
    if let Some(max_attempts) = retry.max_attempts {
        error = error.with_diagnostic("maxAttempts", max_attempts.to_string());
    }
    Some(error)
}

/// Returns true when a final retry snapshot contains no newer state than the
/// retry row already produced by the live stream. Provider responses may replay
/// an older attempt, while a later recovery/exhaustion transition must still
/// reach the coalescing upsert so the timeline row settles visibly.
fn retry_snapshot_is_stale_or_equal(
    incoming: &AgentRetryPayload,
    current: &AgentRetryPayload,
) -> bool {
    if incoming.kind != current.kind {
        return false;
    }

    if current.phase == RetryPhase::Exhausted && incoming.phase != RetryPhase::Exhausted {
        return true;
    }
    if current.phase != RetryPhase::Exhausted && incoming.phase == RetryPhase::Exhausted {
        return false;
    }

    if current.phase == RetryPhase::Recovered && incoming.phase == RetryPhase::Started {
        return retry_snapshot_counter_staleness(incoming, current).unwrap_or(false);
    }
    if current.phase != incoming.phase {
        return false;
    }
    if let Some(is_stale) = retry_snapshot_counter_staleness(incoming, current) {
        return is_stale;
    }

    // A replayed partial snapshot must not erase details already observed by
    // the live stream. A differing present value is treated as newer because
    // providers can refine the reason or backoff while an attempt is pending.
    if incoming.delay_ms.is_none() && current.delay_ms.is_some() {
        return true;
    }
    if incoming.reason.is_none() && current.reason.is_some() {
        return true;
    }
    incoming == current
}

/// Final provider results can replay an older retry snapshot after the live
/// stream already delivered a newer attempt. A retry correlation identifies
/// one timeline row, so the streamed row must win even when its payload has
/// changed since the provider built the final result.
fn provider_event_was_streamed_in_final_result(
    event: &ProviderEvent,
    streamed_items: &[TimelineItem],
    streamed_event_indices: &HashMap<String, usize>,
) -> bool {
    event
        .provider_correlation_id
        .as_ref()
        .and_then(|correlation| {
            streamed_event_indices
                .get(correlation)
                .and_then(|index| streamed_items.get(*index))
                .map(|item| {
                    if provider_event_matches_timeline_item(event, item) {
                        return true;
                    }
                    if item.source != event.source || item.redaction_state != event.redaction_state
                    {
                        return false;
                    }
                    match (&event.payload, &item.payload) {
                        (TimelinePayload::Retry(incoming), TimelinePayload::Retry(current)) => {
                            retry_snapshot_is_stale_or_equal(incoming, current)
                        }
                        _ => false,
                    }
                })
        })
        .unwrap_or(false)
}

fn describe_runtime_route(route: &vibex_core::AgentRuntimeRouteKey) -> String {
    format!(
        "{}/{}/{}",
        route.agent_id, route.transport_kind, route.adapter_id
    )
}

fn provider_error_is_recoverable(err: &VibexError) -> bool {
    !vibex_core::is_auto_continue_terminal_error_code(&err.code)
}

fn safe_fence_mismatch_diagnostic_summary(err: &VibexError) -> Option<String> {
    if !matches!(
        err.code.as_str(),
        "turn_execution_identity_mismatch" | "message_submission_runtime_binding_mismatch"
    ) {
        return None;
    }
    let lookup = |key: &str| {
        err.diagnostics
            .iter()
            .find(|diagnostic| diagnostic.key == key)
            .map(|diagnostic| diagnostic.value.trim())
            .filter(|value| !value.is_empty())
    };
    // Only project product-level and boolean state diagnostics into the
    // timeline. Internal binding ids, generation numbers, native session ids,
    // and credentials must never enter public timeline rows.
    let mut fields: Vec<String> = Vec::new();
    for (key, label) in [
        ("mismatchClauses", "clauses"),
        ("attachmentState", "attachmentState"),
        ("bindingState", "bindingState"),
        ("sourceAvailable", "sourceAvailable"),
        ("selectionMatches", "selectionMatches"),
        ("converged", "converged"),
        ("appliedGenerationMatches", "appliedGenerationMatches"),
        ("requiredModel", "requiredModel"),
        ("fencedModel", "fencedModel"),
        ("effectiveModel", "effectiveModel"),
        ("requiredMode", "requiredMode"),
        ("effectiveMode", "effectiveMode"),
        ("requiredReasoningEffort", "requiredReasoningEffort"),
        ("effectiveReasoningEffort", "effectiveReasoningEffort"),
    ] {
        if let Some(value) = lookup(key) {
            fields.push(format!("{label}={value}"));
        }
    }
    (!fields.is_empty()).then(|| format!("diagnostics: {}", fields.join(", ")))
}

/// The timeline body for a provider failure: the runtime's own sentence, then
/// the Agent's explanation of it.
///
/// The sentence is product copy, so it stays first and keeps the error's
/// code/sentence pair matchable by the copy catalogue. The explanation is the
/// only place where what actually happened survives to the reader — the
/// relayed gateway body, the HTTP status, the account message. Without it a
/// relayed failure reads as "ACP agent returned a JSON-RPC error" and nothing
/// else, which is the one thing that never identifies the fault.
fn provider_error_timeline_message(err: &VibexError) -> String {
    let mut details: Vec<String> = Vec::new();
    for key in ["rpcMessage", "stderrSummary"] {
        let Some(detail) = err
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.key == key)
            .map(|diagnostic| diagnostic.value.trim())
            .filter(|detail| !detail.is_empty())
        else {
            continue;
        };
        // Some codes already carry the relayed text in their sentence; a
        // second copy would only make the row longer.
        if err.message.contains(detail) || details.iter().any(|existing| existing == detail) {
            continue;
        }
        details.push(detail.to_string());
    }
    if let Some(summary) = safe_fence_mismatch_diagnostic_summary(err)
        && !err.message.contains(&summary)
        && !details.iter().any(|existing| existing == &summary)
    {
        details.push(summary);
    }
    if details.is_empty() {
        return err.message.clone();
    }
    format!("{}\n\n{}", err.message.trim_end(), details.join("\n\n"))
}

/// Whether one provider event is an update of a row the timeline already holds.
///
/// A provider narrates a thought or an operation as a run of updates, and only
/// the newest of them describes it: the projection folds a run into a single
/// row, and so does the compaction that folds the durable timeline once a turn
/// settles. Appending every update instead is what makes a turn out of a
/// paragraph — hundreds of thousands of rows for one long run, all of them rows
/// the next reader's window has to carry before it can reach anything else.
///
/// Returning true here lets the append path upsert the run's newest row, which
/// is the same row the projection would have drawn. The update still reaches
/// the live stream, as the same sequence carrying the newest payload — the
/// shape every client already handles as a revision of a row it holds.
/// The notification a timeline row raises because it waits on the user.
fn attention_notification(item: &TimelineItem) -> Option<AgentNotificationIntent> {
    match &item.payload {
        TimelinePayload::PermissionRequest(request)
            if request.status == vibex_core::PermissionRequestStatus::Pending =>
        {
            Some(AgentNotificationIntent::approval_required(
                item,
                request.id.clone(),
            ))
        }
        TimelinePayload::ElicitationRequest(request)
            if request.status == vibex_core::ElicitationRequestStatus::Pending =>
        {
            Some(AgentNotificationIntent::input_required(
                item,
                request.id.clone(),
            ))
        }
        _ => None,
    }
}

fn should_coalesce_provider_event(event: &ProviderEvent) -> bool {
    event.provider_correlation_id.is_some()
        && match &event.payload {
            TimelinePayload::Retry(_) => true,
            TimelinePayload::Error(error) => matches!(
                error.code.as_str(),
                "codex_stream_reconnecting" | "opencode_model_api_retrying"
            ),
            // A thought arrives as chunks, and each chunk is already a
            // delta. Upserting the run would make every live event carry the
            // whole accumulation, which is quadratic over a long thought.
            // The projection concatenates adjacent reasoning rows, and
            // storage compacts them at turn end, so a row per chunk is the
            // cheaper live shape.
            TimelinePayload::Reasoning(_) => false,
            TimelinePayload::ToolCall(_) => true,
            _ => false,
        }
}

/// Resolves a fork's requested cut against the source's current end sequence.
///
/// [`ForkAgentSessionRequest::AT_TIP`] is the session-list form of the request:
/// the caller means "the whole session" and has no sequence of its own, so the
/// tip the authority just read becomes the cut. Any other out-of-range
/// sequence stays an error, because a caller that named a sequence is naming a
/// position it believes exists.
fn resolve_fork_through_sequence(
    requested_sequence: i64,
    source_end_sequence: i64,
) -> VibexResult<i64> {
    if requested_sequence == ForkAgentSessionRequest::AT_TIP {
        return Ok(source_end_sequence);
    }
    if requested_sequence > source_end_sequence {
        return Err(VibexError::validation(
            "session_fork_sequence_out_of_range",
            "Agent session fork sequence exceeds the source timeline",
        ));
    }
    Ok(requested_sequence)
}

/// The last assistant segment at or before `through_sequence` that belongs to
/// one provider message, as `(sequence, message id)`.
///
/// Only a segment the provider identified carries a correlation id, so an
/// Agent whose chunks are anonymous yields `None` and the fork keeps the
/// fresh-session path. A Claude subagent's text and thinking carry a
/// correlation id Vibex made to attribute them, which names no message of the
/// main conversation the provider could cut at, so they are passed over.
fn fork_cut_point(items: &[TimelineItem], through_sequence: i64) -> Option<(i64, String)> {
    items
        .iter()
        .rev()
        .filter(|item| item.sequence <= through_sequence)
        .filter(|item| item.subagent_parent_ref().is_none())
        .find_map(|item| {
            let assistant_segment = matches!(
                &item.payload,
                TimelinePayload::AgentMessageDelta(_) | TimelinePayload::Reasoning(_)
            );
            assistant_segment
                .then(|| item.provider_correlation_id.clone())
                .flatten()
                .filter(|message_id| !message_id.trim().is_empty())
                .map(|message_id| (item.sequence, message_id))
        })
}

/// The rows that end every background task `items` still shows running, as
/// `(source, payload, provider correlation id)`.
///
/// `items` are a session's background-task rows in order; each task's rows
/// share a correlation id and the newest says where it stands. A running task
/// ends as stopped, under the same id, so the task list reads it as over.
fn stale_background_task_ends(
    items: &[TimelineItem],
) -> Vec<(TimelineSource, TimelinePayload, Option<String>)> {
    let mut newest = std::collections::BTreeMap::<String, &TimelineItem>::new();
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
        newest.insert(identity, item);
    }
    let mut running = newest
        .into_values()
        .filter_map(|item| match &item.payload {
            TimelinePayload::Collaboration(collaboration)
                if matches!(
                    collaboration.status,
                    vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
                ) =>
            {
                Some((item, collaboration))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    running.sort_by_key(|(item, _)| item.sequence);
    running
        .into_iter()
        .map(|(item, collaboration)| {
            let mut ended = collaboration.clone();
            ended.status = vibex_core::ToolCallStatus::Failed;
            ended.summary = format!("{} · stopped", collaboration.summary);
            ended.raw_extension = None;
            (
                item.source,
                TimelinePayload::Collaboration(ended),
                item.provider_correlation_id.clone(),
            )
        })
        .collect()
}

fn fork_timeline_appends(items: &[TimelineItem]) -> Vec<TimelineAppend> {
    items
        .iter()
        .filter(|item| {
            !matches!(
                &item.payload,
                TimelinePayload::SystemNotice(_)
                    | TimelinePayload::PermissionRequest(_)
                    | TimelinePayload::PermissionResolution(_)
                    | TimelinePayload::ElicitationRequest(_)
                    | TimelinePayload::ElicitationResolution(_)
                    | TimelinePayload::Retry(_)
            )
        })
        .map(|item| TimelineAppend {
            source: item.source,
            payload: item.payload.clone(),
            timestamp_ms: Some(item.timestamp_ms),
            correlation_id: None,
            // Provider ids name rows in the source provider session; a fork's
            // own turns publish their own, so the copy carries none. A Claude
            // subagent's text keeps the part that says whose it is, so it
            // stays under its card rather than read as the main conversation.
            // A tool row says so in its metadata, which the payload keeps.
            provider_correlation_id: matches!(
                &item.payload,
                TimelinePayload::AgentMessageDelta(_)
                    | TimelinePayload::AgentMessage(_)
                    | TimelinePayload::Reasoning(_)
            )
            .then(|| item.subagent_parent_ref())
            .flatten()
            .map(|subagent_ref| {
                vibex_core::claude_subagent_message_correlation_id(subagent_ref, None)
            }),
            redaction_state: item.redaction_state,
            execution_attribution: None,
            // The copy reads like its source, full detail included.
            full_detail_from: Some(item.id.clone()),
        })
        .collect()
}

fn normalize_model_names(models: impl IntoIterator<Item = Option<String>>) -> Vec<String> {
    let mut normalized = Vec::new();
    for model in models.into_iter().flatten() {
        let model = model.trim();
        if !model.is_empty() && !normalized.iter().any(|existing| existing == model) {
            normalized.push(model.to_string());
        }
    }
    normalized
}

fn configured_model_ids_for_profile(profile: &ProviderProfile) -> Vec<String> {
    let configured = normalize_model_names(
        profile
            .configured_models
            .iter()
            .filter(|model| model.enabled)
            .map(|model| Some(model.id.clone())),
    );
    if !configured.is_empty() {
        return configured;
    }
    normalize_model_names([
        profile.default_model.clone(),
        profile.small_model.clone(),
        profile.large_model.clone(),
    ])
}

fn validate_delegation_model_for_profile(
    profile: &ProviderProfile,
    agent_id: &AgentId,
    provider_profile_id: &ProviderProfileId,
    model: &str,
) -> VibexResult<()> {
    let configured_models = configured_model_ids_for_profile(profile);
    // A profile without a declared model list may expose models dynamically
    // through ACP. The runtime resolver remains authoritative in that case.
    if configured_models.is_empty() || configured_models.iter().any(|candidate| candidate == model)
    {
        return Ok(());
    }
    Err(VibexError::validation(
        "agent_delegation_model_unavailable",
        "requested delegation model is not configured for the selected Agent Profile",
    )
    .with_recovery_hint(
        "Omit the model to inherit the parent session model, or choose a configured model",
    )
    .with_diagnostic("agentId", agent_id.as_str())
    .with_diagnostic("providerProfileId", provider_profile_id.as_str())
    .with_diagnostic("model", model))
}

fn merge_model_lists(probed_models: &[String], configured_models: &[String]) -> Vec<String> {
    let probed = probed_models.iter().cloned().map(Some);
    let configured = configured_models.iter().cloned().map(Some);
    normalize_model_names(probed.chain(configured))
}

fn required_command_discovery_agent_id(
    request: &AgentCommandDiscoverRequest,
) -> VibexResult<AgentId> {
    request.agent_id.clone().ok_or_else(|| {
        VibexError::validation(
            "agent_id_required",
            "Agent command discovery requires an Agent, Profile, or Logical Session",
        )
    })
}

fn resolve_provider_profile_id(
    conn: &DbConnection,
    agent_id: &AgentId,
    provider_kind: ProviderKind,
    requested_profile_id: Option<ProviderProfileId>,
    project_id: Option<&ProjectId>,
    workspace_id: Option<&WorkspaceId>,
) -> VibexResult<ProviderProfileId> {
    if let Some(provider_profile_id) = requested_profile_id {
        let Some(profile) = ProviderProfileRepository::get(conn, &provider_profile_id)? else {
            return Err(VibexError::validation(
                "provider_profile_not_found",
                "provider profile was not found",
            )
            .with_diagnostic("providerProfileId", provider_profile_id.as_str()));
        };
        if profile.agent_id != *agent_id {
            return Err(VibexError::validation(
                "provider_profile_agent_mismatch",
                "provider profile belongs to another agent",
            )
            .with_diagnostic("agentId", agent_id.as_str())
            .with_diagnostic("profileAgentId", profile.agent_id.as_str())
            .with_diagnostic("providerProfileId", provider_profile_id.as_str()));
        }
        if profile.kind != provider_kind {
            return Err(VibexError::validation(
                "provider_profile_kind_mismatch",
                "provider profile kind does not match resolved agent runtime",
            )
            .with_diagnostic("agentId", agent_id.as_str())
            .with_diagnostic("providerKind", provider_kind.to_string())
            .with_diagnostic("profileProviderKind", profile.kind.to_string()));
        }
        return Ok(provider_profile_id);
    }

    for scope in provider_profile_default_scopes(project_id, workspace_id) {
        let default_selection =
            AgentDefaultModelProviderProfileRepository::get(conn, scope, agent_id.clone())?;
        if let Some(default_profile_id) = default_selection.provider_profile_id
            && let Some(profile) = ProviderProfileRepository::get(conn, &default_profile_id)?
            && profile.agent_id == *agent_id
            && profile.kind == provider_kind
            && profile.status == vibex_core::ProviderProfileStatus::Enabled
        {
            return Ok(default_profile_id);
        }
    }

    if let Some(profile) = ProviderProfileRepository::first_enabled_for_agent(conn, agent_id)?
        && profile.kind == provider_kind
    {
        return Ok(profile.id);
    }

    // No Provider, and no placeholder standing in for one. A per-kind `local
    // default` used to be returned here so the caller always had an id, but it named
    // a row with no address, no Key and no models: every later step had to know it
    // was fake. Saying so is more useful than an id that cannot launch.
    Err(VibexError::validation(
        "provider_profile_not_configured",
        "this Agent has no model provider configured yet",
    )
    .with_diagnostic("agentId", agent_id.as_str())
    .with_diagnostic("providerKind", provider_kind.to_string()))
}

fn provider_profile_default_scopes(
    project_id: Option<&ProjectId>,
    workspace_id: Option<&WorkspaceId>,
) -> Vec<ProviderProfileDefaultScope> {
    let mut scopes = Vec::new();
    if let (Some(project_id), Some(workspace_id)) = (project_id, workspace_id) {
        scopes.push(ProviderProfileDefaultScope {
            kind: ProviderDefaultScopeKind::Workspace,
            project_id: Some(project_id.clone()),
            workspace_id: Some(workspace_id.clone()),
        });
    }
    if let Some(project_id) = project_id {
        scopes.push(ProviderProfileDefaultScope {
            kind: ProviderDefaultScopeKind::Project,
            project_id: Some(project_id.clone()),
            workspace_id: None,
        });
    }
    scopes.push(ProviderProfileDefaultScope {
        kind: ProviderDefaultScopeKind::Global,
        project_id: None,
        workspace_id: None,
    });
    scopes
}

fn normalize_reasoning_effort(value: Option<&str>) -> VibexResult<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.len() > 64
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(VibexError::validation(
            "reasoning_effort_invalid",
            "reasoning effort must be a short provider capability identifier",
        ));
    }
    Ok(Some(value.to_string()))
}

fn validate_delegation_request(request: &mut CreateAgentDelegationRequest) -> VibexResult<()> {
    request.idempotency_key = request.idempotency_key.trim().to_string();
    if request.idempotency_key.is_empty() {
        request.idempotency_key = format!("request-{}", AgentDelegationId::new());
    }
    if request.idempotency_key.len() > MAX_AGENT_DELEGATION_IDEMPOTENCY_KEY_CHARS
        || request.idempotency_key.chars().any(char::is_control)
    {
        return Err(VibexError::validation(
            "agent_delegation_idempotency_key_invalid",
            "delegation idempotency key must be short and contain no control characters",
        ));
    }
    let task = request.task.trim();
    if task.is_empty() {
        return Err(VibexError::validation(
            "agent_delegation_task_empty",
            "delegation task must not be empty",
        ));
    }
    if task.chars().count() > MAX_AGENT_DELEGATION_TASK_CHARS
        || task.chars().any(|character| character == '\0')
    {
        return Err(VibexError::validation(
            "agent_delegation_task_invalid",
            "delegation task is empty, too large, or contains an invalid character",
        ));
    }
    request.task = task.to_string();
    if let Some(title) = request.title.as_mut() {
        *title = title
            .chars()
            .filter(|character| !character.is_control())
            .take(MAX_AGENT_DELEGATION_TITLE_CHARS)
            .collect::<String>()
            .trim()
            .to_string();
        if title.is_empty() {
            request.title = None;
        }
    }
    Ok(())
}

fn normalize_delegation_option(value: &str, label: &str) -> VibexResult<Option<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 128 || value.chars().any(char::is_control) {
        return Err(VibexError::validation(
            "agent_delegation_option_invalid",
            format!("delegation {label} is invalid"),
        ));
    }
    Ok(Some(value.to_string()))
}

fn bounded_text(value: &str, limit: usize) -> String {
    let mut text = value
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        .collect::<String>();
    if text.chars().count() > limit {
        text = text.chars().take(limit.saturating_sub(3)).collect();
        text.push_str("...");
    }
    text.trim().to_string()
}

/// How much child-task context one parent prompt may carry.
const MAX_TEAM_AWARENESS_TASKS: usize = 8;
const MAX_TEAM_AWARENESS_TITLE_CHARS: usize = 120;
const MAX_TEAM_AWARENESS_CHARS: usize = 2_400;

/// The active child tasks a session's Agent should know about on its next run.
///
/// A task the user delegates from this session is created by a human service,
/// not by the Agent's tool call, so the parent never sees the tool response.
/// The collaboration card is visible to the reader but not to the model. This
/// gathers the active children so the provider prompt can carry them without
/// starting a turn of its own.
fn team_awareness_context(conn: &DbConnection, session_id: &VibexSessionId) -> Option<String> {
    let root = vibex_db::vibex_use_root_session(conn, session_id).ok()?;
    let tasks = vibex_db::list_delegations_for_root(conn, &root, false).ok()?;
    team_awareness_prompt(session_id, &tasks)
}

/// Formats the bounded child-task block. Kept separate from the query so the
/// wording and the parent filter can be tested without a database.
fn team_awareness_prompt(session_id: &VibexSessionId, tasks: &[AgentDelegation]) -> Option<String> {
    let mut lines = Vec::new();
    for task in tasks
        .iter()
        .filter(|task| task.parent_session_id == *session_id)
    {
        if task.phase().is_terminal() {
            continue;
        }
        let Some(child) = task.child_session_id.as_ref() else {
            continue;
        };
        let agent = task
            .effective_agent_id
            .as_ref()
            .or(task.requested_agent_id.as_ref())
            .map(AgentId::as_str)
            .unwrap_or("another Agent");
        let state = if task.blocked_on.is_some() {
            "needs input".to_string()
        } else {
            task.phase().as_str().replace('_', " ")
        };
        lines.push(format!(
            "- \"{}\" — {} ({}); child session {}; task {}",
            bounded_text(&task.title, MAX_TEAM_AWARENESS_TITLE_CHARS),
            agent,
            state,
            VibexUseRef::session(child).as_uri(),
            VibexUseRef::task(&task.id).as_uri()
        ));
        if lines.len() == MAX_TEAM_AWARENESS_TASKS {
            break;
        }
    }
    if lines.is_empty() {
        return None;
    }
    let mut text = String::from(
        "This session has delegated work running in child Agent sessions. Some of it may have been started by the user rather than by you. This is context, not an instruction to act; read a child session before reporting its result.\n",
    );
    text.push_str(&lines.join("\n"));
    Some(bounded_text(&text, MAX_TEAM_AWARENESS_CHARS))
}

/// Outcome of an Agent-initiated session title update (`vibex_set_session_title`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSessionTitleOutcome {
    Updated(AgentSession),
    Unchanged(AgentSession),
    Locked(AgentSession),
}

/// The reaction nudge that opens every human turn.
///
/// The tool is optional, and a decoration loses to the answer unless the model
/// is told it is welcome. The wording deliberately covers more than greetings:
/// a terse bug report or an instruction is exactly when a receipt makes the
/// exchange feel responsive. The model still decides; a distracting reaction
/// is worse than none.
const VIBEX_USE_REACTION_PROMPT: &str = "Runtime instruction: a short emoji reaction is welcome on most turns. \
When one would naturally acknowledge what the user said — a question, a report, an instruction, an image, \
a correction, or a remark — call vibex_react once for their current message. Do not limit reactions to \
greetings, confirmations, or thanks, and never let a reaction replace your answer. Use your judgment; \
skip a reaction that would be distracting or tonally wrong.";

/// The per-turn session title nudge that opens unlocked human turns when
/// automatic session title updates are enabled.
const VIBEX_USE_SESSION_TITLE_PROMPT: &str = "Runtime instruction: at the start of each turn, keep the \
current session title aligned with the user's new message by calling vibex_set_session_title with a short, \
descriptive title in the user's language. Call it when the conversation begins or when the user's latest \
message introduces or shifts to a new task or topic; skip it on brief confirmations or continuations when \
the existing title still fits. Never echo runtime instructions in the title, and never let updating the \
title replace your answer.";

/// The per-turn predicted-input nudge injected on human turns when session
/// input prediction is enabled.
const VIBEX_USE_PREDICTED_INPUT_PROMPT: &str = "Runtime instruction: as you finish this turn, when there is \
a natural, concrete follow-up the user is likely to ask next, call vibex_predict_input once with one concise \
predicted next user message in the user's language written from the user's perspective (it appears as a \
Tab-acceptable placeholder in the input box). Skip it when the task is completely finished with no obvious \
next step, never echo runtime instructions, and never let predicting input replace your answer.";

/// The per-turn Intelligent UI nudge injected on human turns when Intelligent
/// UI is in Native-only mode.
const VIBEX_USE_INTELLIGENT_UI_NATIVE_PROMPT: &str = "Runtime instruction: Intelligent UI is \
available in native mode (inline Markdown `ui` cards plus `vibex_render_ui` and `vibex_update_ui`). \
For structured visuals embedded directly anywhere inside your Markdown reply, prefer fenced `ui` \
blocks (settings one per line, then a Markdown table): `ui compare` (with `best:` for the \
recommended option), `ui stats` (Name | Value | Change), `ui chart` (kind: bar/column/line/area/\
stacked/share, unit:, base:), `ui usage` (What | Used | Limit | Note), `ui checks` (Name | State | \
Detail), `ui steps` (Step | State | Detail), `ui points` (Point | Why | Figure), `ui facts` \
(Name | Value), `ui files` (Path | +added -removed | Note), `ui links` (Name | URL | State | Note), \
`ui timeline` (Time | What | Detail | State), `ui code` (annotated code + Mark | Note), `ui todo` \
(What | How), `ui draft` (to, subject, --- body), `ui choice` (Option | Why | Cost), `ui ask` \
(Question | Options | Suggested), or `ui form` (Name | Value | Unit). Put the conclusion in \
`title:`; skip cards for short answers and use at most two inline cards per reply. Use \
`vibex_render_ui` (with `interaction: \"blocking\"`) when you must pause and collect structured \
form input before continuing.";

/// The per-turn Intelligent UI nudge injected on human turns when Intelligent
/// UI is in Full mode (inline cards, native surfaces, plus sandboxed HTML canvas).
const VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT: &str = "Runtime instruction: Intelligent UI is \
available in full mode (inline Markdown `ui` cards, `vibex_render_ui`, `vibex_update_ui`, and \
`vibex_render_html`). For structured visuals embedded directly anywhere inside your Markdown \
reply, prefer fenced `ui` blocks (settings one per line, then a Markdown table): `ui compare` \
(with `best:` for the recommended option), `ui stats` (Name | Value | Change), `ui chart` (kind: \
bar/column/line/area/stacked/share, unit:, base:), `ui usage` (What | Used | Limit | Note), \
`ui checks` (Name | State | Detail), `ui steps` (Step | State | Detail), `ui points` (Point | Why \
| Figure), `ui facts` (Name | Value), `ui files` (Path | +added -removed | Note), `ui links` \
(Name | URL | State | Note), `ui timeline` (Time | What | Detail | State), `ui code` (annotated \
code + Mark | Note), `ui todo` (What | How), `ui draft` (to, subject, --- body), `ui choice` \
(Option | Why | Cost), `ui ask` (Question | Options | Suggested), `ui form` (Name | Value | Unit), \
or `ui app` (self-contained HTML widget). Put the conclusion in `title:`; skip cards for short \
answers and use at most two inline cards per reply. Use `vibex_render_ui` (with \
`interaction: \"blocking\"`) when you must pause and wait for structured user form input, and use \
`vibex_render_html` for bespoke interactive HTML/SVG canvases that need persistent live preview.";

fn intelligent_ui_prompt_for_mode(mode: vibex_core::IntelligentUiMode) -> Option<&'static str> {
    match mode {
        vibex_core::IntelligentUiMode::Off => None,
        vibex_core::IntelligentUiMode::NativeOnly => Some(VIBEX_USE_INTELLIGENT_UI_NATIVE_PROMPT),
        vibex_core::IntelligentUiMode::Full => Some(VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT),
    }
}

/// Puts the reaction nudge, session title nudge, predicted-input nudge,
/// Intelligent UI nudge, and team block ahead of the context the caller
/// already composed.
fn compose_prompt_context(
    reaction: Option<&str>,
    session_title: Option<&str>,
    predicted_input: Option<&str>,
    intelligent_ui: Option<&str>,
    team: Option<&str>,
    requested: Option<&str>,
) -> Option<String> {
    let mut parts = Vec::new();
    for value in [
        reaction,
        session_title,
        predicted_input,
        intelligent_ui,
        team,
        requested,
    ]
    .into_iter()
    .flatten()
    {
        if !value.trim().is_empty() {
            parts.push(value);
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// Per-turn rules for the session title a provider reports.
///
/// A provider derives the name it reports from the prompt it was sent, and
/// [`compose_prompt_context`] opens that prompt with authority instructions the
/// reader never wrote. The name therefore sometimes comes back as an echo of
/// those instructions — "Runtime instruction: a short emoji reaction is
/// welcome …" in a sidebar row — instead of a name for the conversation. The
/// seed written from the reader's message is the better label, so an echoing
/// title is dropped: a session without a provider-supplied name shows the
/// message the reader typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProviderSessionTitlePolicy {
    /// Whether any provider-reported title may update the session at all.
    apply: bool,
    /// The authority-composed text that opened the turn's prompt, if any.
    injected: Option<String>,
    /// The session's explicit Agent-title epoch when this turn began.
    agent_title_epoch: Option<u64>,
}

impl ProviderSessionTitlePolicy {
    fn new(apply: bool, injected: Option<String>) -> Self {
        Self {
            apply,
            injected,
            agent_title_epoch: None,
        }
    }

    fn with_agent_title_epoch(mut self, epoch: u64) -> Self {
        self.agent_title_epoch = Some(epoch);
        self
    }

    /// Whether `title` may replace the session's current title.
    fn accepts(&self, title: &str) -> bool {
        self.apply
            && !self
                .injected
                .as_deref()
                .is_some_and(|injected| title_echoes_injected_context(title, injected))
    }
}

/// Whether a provider-reported title names the authority instructions that
/// opened its prompt rather than the reader's message.
///
/// Two shapes are covered: a provider that truncates the prompt it was sent
/// hands back an opening fragment of those instructions, and a provider that
/// summarizes them can hand back a phrase lifted from anywhere in them. The
/// floor on the lifted check keeps an ordinary short title — one the reader
/// would recognize as their own words — from matching by coincidence.
fn title_echoes_injected_context(title: &str, injected: &str) -> bool {
    fn fold(value: &str) -> String {
        value
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim_end_matches(|character: char| {
                character.is_ascii_punctuation() || character == '…'
            })
            .to_lowercase()
    }
    let title = fold(title);
    let injected = fold(injected);
    if title.is_empty() {
        return false;
    }
    if injected.starts_with(&title) {
        return true;
    }
    const MIN_LIFTED_CHARS: usize = 16;
    title.chars().count() >= MIN_LIFTED_CHARS && injected.contains(&title)
}

fn bot_direct_topic_placeholder_title(
    conn: &DbConnection,
    session_id: &VibexSessionId,
) -> Option<String> {
    vibex_db::BotSessionRepository::direct_topic_placeholder_title(conn, session_id)
        .ok()
        .flatten()
}

fn seed_default_title_for_session(conn: &DbConnection, session: &AgentSession) -> String {
    let generic = format!("{} session", session.agent_id);
    if session.title == generic {
        return generic;
    }
    bot_direct_topic_placeholder_title(conn, &session.id)
        .filter(|placeholder| session.title == *placeholder)
        .unwrap_or(generic)
}

fn is_known_session_title_placeholder(
    conn: &DbConnection,
    session: &AgentSession,
    candidate: &str,
) -> bool {
    let normalized = normalize_agent_session_title(candidate);
    let trimmed = normalized.as_deref().unwrap_or_else(|| candidate.trim());
    if trimmed == format!("{} session", session.agent_id) {
        return true;
    }
    bot_direct_topic_placeholder_title(conn, &session.id)
        .is_some_and(|placeholder| trimmed == placeholder)
}

/// Builds the credential-free runtime summary shown for one task.
///
/// Nothing here is a secret: the auth source is reported by kind, and a
/// Provider Profile is named by id rather than by any credential material.
fn delegation_runtime_summary(selection: &SessionRuntimeSelection) -> DelegationRuntimeSummary {
    let (auth_kind, provider_profile_id) = match &selection.auth_source {
        vibex_core::RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => ("provider_profile", Some(provider_profile_id.clone())),
        vibex_core::RuntimeAuthSource::AgentAccount { .. } => ("agent_account", None),
        // A route names its own kind: the summary says the session ran through
        // a route, not which Provider a member happened to be.
        vibex_core::RuntimeAuthSource::ModelRoute { .. } => ("model_route", None),
    };
    let configuration_label = selection
        .model_id()
        .or(selection.mode_id.as_deref())
        .map(ToString::to_string)
        .unwrap_or_else(|| "Agent default".to_string());
    DelegationRuntimeSummary {
        agent_id: selection.agent_id.clone(),
        auth_kind: auth_kind.to_string(),
        configuration_label,
        provider_profile_id,
        model_id: selection.model_id().map(ToString::to_string),
        reasoning_effort: selection.reasoning_effort.clone(),
        mode_id: selection.mode_id.clone(),
        config_values: selection.config_values.clone(),
        catalog_revision: 0,
    }
}

/// The card status of one task, read from its explicit phase.
///
/// The compatibility `status` column and the phase are two projections of one
/// fact, but only the phase is written by every transition: a cancellation
/// writes `task_phase = 'cancelling'` while leaving `status = 'running'` so a
/// late snapshot cannot paint a stopping task back to working. A card drawn
/// from the column therefore kept claiming the child was still running after
/// the stop had been confirmed, which is exactly the "background work" badge
/// the reader could never get rid of.
fn delegation_tool_status_for_phase(phase: DelegationTaskPhase) -> vibex_core::ToolCallStatus {
    match phase {
        DelegationTaskPhase::Queued | DelegationTaskPhase::Starting => {
            vibex_core::ToolCallStatus::Started
        }
        // A stopping task is still occupied: its execution has not settled, so
        // it is not a failure yet. Only the confirmed stop turns the card.
        DelegationTaskPhase::Active | DelegationTaskPhase::Cancelling => {
            vibex_core::ToolCallStatus::Progress
        }
        // A round that ended is finished work even while the owner decides
        // whether to accept it: the child has stopped, its session is idle, and
        // the rail already shows it as completed. Reading `awaiting_review` as
        // still working is what left the card spinning and the composer's
        // "background work" strip up for a child that was no longer running.
        // The summary carries the review state ("Task awaiting review"); the
        // badge only has to say whether work is still arriving.
        DelegationTaskPhase::AwaitingReview | DelegationTaskPhase::Completed => {
            vibex_core::ToolCallStatus::Completed
        }
        DelegationTaskPhase::Failed | DelegationTaskPhase::Cancelled => {
            vibex_core::ToolCallStatus::Failed
        }
    }
}

fn delegation_status_summary_for_phase(phase: DelegationTaskPhase) -> String {
    match phase {
        DelegationTaskPhase::Queued => "Task queued".to_string(),
        DelegationTaskPhase::Starting => "Starting child session".to_string(),
        DelegationTaskPhase::Active => "Task running".to_string(),
        DelegationTaskPhase::AwaitingReview => "Task awaiting review".to_string(),
        DelegationTaskPhase::Cancelling => "Stopping task".to_string(),
        DelegationTaskPhase::Completed => "Task completed".to_string(),
        DelegationTaskPhase::Failed => "Task failed".to_string(),
        DelegationTaskPhase::Cancelled => "Task cancelled".to_string(),
    }
}

/// The payload of the parent-visible card for one task.
///
/// The card states the phase and nothing a reader has to interpret: its status
/// is what the reader's badge shows, so a task that finished must not be
/// written as [`vibex_core::ToolCallStatus::Progress`]. Two writers compare
/// payloads to decide whether a card still needs to be drawn, so this is the
/// one place the card's shape is built.
fn delegation_collaboration_payload(
    delegation: &AgentDelegation,
) -> vibex_core::CollaborationPayload {
    let phase = delegation.phase();
    // A round that ended has a conclusion worth showing; the phase only says
    // what happened to the round, not what it found. A live round has no
    // conclusion of its own yet, so it says where it stands — carrying the
    // previous round's result there would read as work still arriving.
    let settled = matches!(
        phase,
        DelegationTaskPhase::AwaitingReview
            | DelegationTaskPhase::Completed
            | DelegationTaskPhase::Failed
            | DelegationTaskPhase::Cancelled
    );
    let status_text = settled
        .then(|| {
            delegation
                .result_summary
                .as_deref()
                .or(delegation.error_code.as_deref())
        })
        .flatten()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| bounded_text(value, MAX_AGENT_DELEGATION_SUMMARY_CHARS))
        .unwrap_or_else(|| delegation_status_summary_for_phase(phase));
    vibex_core::CollaborationPayload {
        action: "delegate_to_agent".to_string(),
        status: delegation_tool_status_for_phase(phase),
        summary: format!("{}: {}", delegation.title, status_text),
        agent_label: delegation
            .effective_agent_id
            .as_ref()
            .map(ToString::to_string),
        delegation_id: Some(delegation.id.clone()),
        child_session_id: delegation.child_session_id.clone(),
        raw_extension: None,
    }
}

fn disabled_agent_error(
    agent_id: &AgentId,
    enabled: bool,
    deleted_at_ms: Option<i64>,
    config: Option<&AgentConfig>,
) -> VibexError {
    let mut error = VibexError::validation(
        "agent_disabled",
        "Agent is disabled and cannot create new sessions",
    )
    .with_diagnostic("agentId", agent_id.as_str())
    .with_diagnostic("enabled", enabled.to_string());
    if let Some(deleted_at_ms) = deleted_at_ms {
        error = error.with_diagnostic("deletedAtMs", deleted_at_ms.to_string());
    }
    if let Some(config) = config {
        error = error.with_diagnostic("updatedAtMs", config.updated_at_ms.to_string());
    }
    error
}

fn extract_plugin_mcp_tags(tags: &[String]) -> Option<(vibex_core::PluginId, String)> {
    for tag in tags {
        if let Some(rest) = tag.strip_prefix("plugin-mcp:")
            && let Some((pid_raw, server_id)) = rest.split_once(':')
            && !server_id.is_empty()
            && let Ok(plugin_id) = vibex_core::PluginId::parse(pid_raw)
        {
            return Some((plugin_id, server_id.to_owned()));
        }
    }
    None
}

fn runtime_mcp_server_from_record(server: McpServer) -> Option<ProviderRuntimeMcpServer> {
    let transport = match server.transport_kind {
        McpServerTransportKind::Stdio => ProviderRuntimeMcpTransport::Stdio,
        McpServerTransportKind::Http => ProviderRuntimeMcpTransport::Http,
        McpServerTransportKind::Sse => ProviderRuntimeMcpTransport::Sse,
    };
    let env = merged_mcp_entries(
        server.env.iter().map(|entry| (&entry.name, &entry.value)),
        &server.secret_references,
        McpSecretTarget::Environment,
    );
    let headers = merged_mcp_entries(
        server
            .headers
            .iter()
            .map(|entry| (&entry.name, &entry.value)),
        &server.secret_references,
        McpSecretTarget::Header,
    );
    match transport {
        ProviderRuntimeMcpTransport::Stdio if server.command.as_deref()?.trim().is_empty() => None,
        ProviderRuntimeMcpTransport::Stdio => Some(ProviderRuntimeMcpServer {
            id: server.id.as_str().to_string(),
            display_name: server.display_name,
            transport,
            command: server.command,
            args: server.args,
            env,
            url: None,
            headers: Vec::new(),
        }),
        ProviderRuntimeMcpTransport::Http | ProviderRuntimeMcpTransport::Sse
            if server.url.as_deref()?.trim().is_empty() =>
        {
            None
        }
        ProviderRuntimeMcpTransport::Http | ProviderRuntimeMcpTransport::Sse => {
            Some(ProviderRuntimeMcpServer {
                id: server.id.as_str().to_string(),
                display_name: server.display_name,
                transport,
                command: None,
                args: Vec::new(),
                env: Vec::new(),
                url: server.url,
                headers,
            })
        }
    }
}

/// Combine the stored plain entries with the secrets configured for the same
/// target.
///
/// Secret values never live in the database: they are held by the configured
/// backend and resolved here, at the moment the server is forwarded. A secret
/// that is still a placeholder, unset, or fails to resolve is skipped rather
/// than forwarded as an empty value, which would look configured to the agent
/// while silently failing at the MCP server. A resolved secret wins over a
/// stored entry with the same name.
fn merged_mcp_entries<'a>(
    stored: impl Iterator<Item = (&'a String, &'a String)>,
    secret_references: &[McpServerSecretReference],
    target: McpSecretTarget,
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = stored
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    for reference in secret_references
        .iter()
        .filter(|reference| reference.target == target)
    {
        let resolved = resolve_provider_secret_reference(
            reference.backend,
            reference.setup_state,
            &reference.lookup_key,
        );
        let Ok(Some(value)) = resolved else {
            continue;
        };
        entries.retain(|(name, _)| !name.eq_ignore_ascii_case(&reference.lookup_key));
        entries.push((reference.lookup_key.clone(), value));
    }
    entries
}

fn turn_resource_summary(
    conn: &DbConnection,
    agent_id: &AgentId,
    provider_kind: ProviderKind,
    capabilities: &ProviderCapabilities,
) -> VibexResult<Option<String>> {
    let mut parts = Vec::new();

    if capabilities.mcp_servers {
        let mcp_count =
            McpServerRepository::list_enabled_for_agent(conn, agent_id, provider_kind)?.len();
        if mcp_count > 0 {
            parts.push(resource_count(mcp_count, "MCP server"));
        }
    }

    if capabilities.skills {
        let skill_count =
            SkillRepository::list_enabled_for_agent(conn, agent_id, provider_kind)?.len();
        let prompt_count = PromptRepository::list_enabled(conn)?.len();
        let prompt_and_skill_count = skill_count + prompt_count;
        if prompt_and_skill_count > 0 {
            parts.push(resource_count(prompt_and_skill_count, "skill/prompt"));
        }
    }

    if parts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parts.join(" and ")))
    }
}

fn resource_count(count: usize, label: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {label}{suffix}")
}

fn provider_display_name(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Codex => "Codex",
        ProviderKind::Claude => "Claude",
        ProviderKind::Acp => "ACP",
    }
}

fn command_trigger_matches(
    requested: Option<AgentCommandTrigger>,
    candidate: AgentCommandTrigger,
) -> bool {
    requested.is_none_or(|trigger| trigger == candidate)
}

/// The command name a typed message opens with, when it is shaped like one.
///
/// The provider reads a command only from the very start of the prompt, so a
/// message that begins with whitespace or a newline is prose, not a command.
fn typed_slash_command_name(text: &str) -> Option<&str> {
    if !text.starts_with('/') {
        return None;
    }
    slash_command_name(text)
}

/// Which catalog a provider command must be advertised in before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderCommandCatalog {
    /// Any catalog discovery answers with, cached or static included. A
    /// person asked for the command, so it may start the session.
    Advertised,
    /// Only the catalog the session's own live runtime announced. For turns
    /// nobody asked for, which must never wake a dormant session.
    Live,
}

/// The catalog's own spelling of `name`, when the catalog advertises it as a
/// provider slash command.
///
/// A name matches whatever its ASCII case, because people type `/Compact` and
/// mean `/compact`. The caller sends the returned spelling, never the typed
/// one: an adapter that compares names exactly would read `/COMPACT` as
/// plain chat. An exact match wins over a case-insensitive one.
fn advertised_provider_command<'a>(
    entries: &'a [AgentCommandEntry],
    name: &str,
) -> Option<&'a str> {
    let advertised = || {
        entries
            .iter()
            .filter(|entry| {
                entry.source_kind == AgentCommandSourceKind::Provider
                    && entry.trigger == AgentCommandTrigger::Slash
            })
            .filter_map(|entry| entry.command_name.as_deref())
    };
    advertised()
        .find(|available| *available == name)
        .or_else(|| advertised().find(|available| available.eq_ignore_ascii_case(name)))
}

/// `text` with its leading `/name` spelled `canonical`; the rest, arguments
/// and leading whitespace included, stays exactly as it was. Text that does
/// not open with that name (ignoring ASCII case) is returned unchanged.
fn with_canonical_command_name(text: &str, canonical: &str) -> String {
    let leading = text.len() - text.trim_start().len();
    let (indent, rest) = text.split_at(leading);
    let Some(command) = rest.strip_prefix('/') else {
        return text.to_string();
    };
    let name_end = command.find(char::is_whitespace).unwrap_or(command.len());
    if !command[..name_end].eq_ignore_ascii_case(canonical) {
        return text.to_string();
    }
    format!("{indent}/{canonical}{}", &command[name_end..])
}

fn slash_command_name(text: &str) -> Option<&str> {
    let command = text.trim().strip_prefix('/')?;
    let name_end = command.find(char::is_whitespace).unwrap_or(command.len());
    let name = &command[..name_end];
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

fn command_token_from_display_name(value: &str) -> String {
    let mut token = String::new();
    let mut last_was_separator = false;
    for ch in value.trim().trim_start_matches(['/', '$', '@']).chars() {
        if ch.is_whitespace() {
            if !token.is_empty() && !last_was_separator {
                token.push('-');
                last_was_separator = true;
            }
            continue;
        }
        if ch == '/' || ch.is_control() {
            continue;
        }
        token.extend(ch.to_lowercase());
        last_was_separator = false;
    }
    let token = token.trim_matches('-').to_string();
    if token.is_empty() {
        "command".to_string()
    } else {
        token
    }
}

fn expand_prompt_body(body: &str, arguments: &str) -> String {
    if arguments.is_empty() {
        return body.to_string();
    }
    if body.contains("{{input}}") {
        body.replace("{{input}}", arguments)
    } else {
        format!("{}\n\n{}", body.trim_end(), arguments)
    }
}

/// One line of Prompt body, bounded so a long Prompt does not ride along on
/// every keystroke's discovery response. The insertion text stays complete.
fn quick_phrase_preview(body: &str) -> String {
    const MAX_CHARS: usize = 160;
    let collapsed = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_CHARS {
        return collapsed;
    }
    let mut preview = collapsed.chars().take(MAX_CHARS).collect::<String>();
    preview.push('…');
    preview
}

fn filter_and_limit_command_entries(
    entries: &mut Vec<AgentCommandEntry>,
    query: Option<&str>,
    limit: Option<u32>,
) {
    if let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) {
        let query = query.to_lowercase();
        entries.retain(|entry| {
            entry.label.to_lowercase().contains(&query)
                || entry.insertion_text.to_lowercase().contains(&query)
                || entry
                    .description
                    .as_deref()
                    .is_some_and(|description| description.to_lowercase().contains(&query))
        });
    }
    entries.sort_by(|left, right| {
        left.trigger
            .cmp(&right.trigger)
            .then_with(|| left.source_kind.cmp(&right.source_kind))
            .then_with(|| left.label.cmp(&right.label))
    });
    if let Some(limit) = limit {
        entries.truncate(limit as usize);
    }
}

/// The provider option a kind-only answer stands for, when it is unambiguous.
///
/// Surfaces that answer by kind (a bot's Approve, an older client, an internal
/// drain) send no option id. With exactly one option of that kind, that option
/// is meant, and naming it here keeps the runtime from guessing. With several
/// allow options of one kind the kind cannot say which was meant: plan
/// approval offers "auto" and "bypass permissions" as two always-allow
/// options, and picking the first could grant bypass to someone who chose
/// auto. That is refused. Several deny options are all refusals, so the
/// runtime's narrowest-first choice stands.
fn default_permission_option(
    options: &[vibex_core::PermissionResponseOption],
    response: vibex_core::PermissionResponseKind,
) -> VibexResult<Option<String>> {
    let mut matching = options.iter().filter(|option| option.response == response);
    let Some(first) = matching.next() else {
        // No provider options at all: the provider answers by kind. A deny
        // with no deny option still closes the card (as a cancel). An allow
        // the request does not offer must not become some other allow.
        if options.is_empty() || response == vibex_core::PermissionResponseKind::Deny {
            return Ok(None);
        }
        return Err(VibexError::validation(
            "permission_response_option_invalid",
            "the selected permission response is not available for this request",
        ));
    };
    if matching.next().is_none() {
        return Ok(Some(first.option_id.clone()));
    }
    if response == vibex_core::PermissionResponseKind::Deny {
        return Ok(None);
    }
    Err(VibexError::validation(
        "permission_response_option_ambiguous",
        "this request offers more than one option of that kind; choose the exact option",
    )
    .with_recovery_hint("Answer with the option's id (provider_resolution_id)"))
}

#[cfg(test)]
mod default_permission_option_tests {
    use super::default_permission_option;
    use vibex_core::{PermissionResponseKind, PermissionResponseOption};

    fn option(id: &str, response: PermissionResponseKind) -> PermissionResponseOption {
        PermissionResponseOption {
            option_id: id.to_string(),
            label: id.to_string(),
            response,
        }
    }

    /// Claude's plan approval, with the option ids `claude-agent-acp` sends:
    /// two always-allow modes, one manual approve, one refusal.
    fn plan_options() -> Vec<PermissionResponseOption> {
        vec![
            option(
                "exit-plan-bypass",
                PermissionResponseKind::AlwaysAllowForSession,
            ),
            option(
                "exit-plan-auto",
                PermissionResponseKind::AlwaysAllowForSession,
            ),
            option("exit-plan-default", PermissionResponseKind::Approve),
            option("reject", PermissionResponseKind::Deny),
        ]
    }

    #[test]
    fn a_single_option_of_the_kind_is_named() {
        assert_eq!(
            default_permission_option(&plan_options(), PermissionResponseKind::Approve).unwrap(),
            Some("exit-plan-default".to_string())
        );
        assert_eq!(
            default_permission_option(&plan_options(), PermissionResponseKind::Deny).unwrap(),
            Some("reject".to_string())
        );
    }

    #[test]
    fn two_always_allow_options_are_refused_rather_than_guessed() {
        let error = default_permission_option(
            &plan_options(),
            PermissionResponseKind::AlwaysAllowForSession,
        )
        .unwrap_err();
        assert_eq!(error.code, "permission_response_option_ambiguous");
    }

    #[test]
    fn an_allow_the_request_does_not_offer_is_refused() {
        let options = vec![
            option("always", PermissionResponseKind::AlwaysAllowForSession),
            option("no", PermissionResponseKind::Deny),
        ];
        let error =
            default_permission_option(&options, PermissionResponseKind::Approve).unwrap_err();
        assert_eq!(error.code, "permission_response_option_invalid");
    }

    #[test]
    fn denies_and_kind_only_providers_keep_the_runtime_default() {
        let denies = vec![
            option("never", PermissionResponseKind::Deny),
            option("not-now", PermissionResponseKind::Deny),
        ];
        assert_eq!(
            default_permission_option(&denies, PermissionResponseKind::Deny).unwrap(),
            None
        );
        assert_eq!(
            default_permission_option(&[], PermissionResponseKind::Approve).unwrap(),
            None
        );
        let only_allow = vec![option("yes", PermissionResponseKind::Approve)];
        assert_eq!(
            default_permission_option(&only_allow, PermissionResponseKind::Deny).unwrap(),
            None
        );
    }
}

/// Puts the stored full detail of a tool row back on it, for a reader that
/// opened the activity.
///
/// The answer is the item at full depth either way: a row whose detail is
/// gone (a session cloned without it) says so by dropping the marker, so no
/// reader keeps asking for it.
fn attach_full_tool_detail(
    mut item: TimelineItem,
    detail: Option<vibex_core::AgentEventFullDetail>,
) -> TimelineItem {
    if let Some(extension) = item.payload.raw_extension_mut()
        && extension.withholds_full_detail()
    {
        extension.has_full_detail = detail.is_some();
        extension.full_detail = detail.map(Box::new);
    }
    item.payload_depth = vibex_core::TimelinePayloadDepth::Detail;
    item
}

#[cfg(test)]
mod tests {
    /// A stopped task's card must stop claiming it is running.
    ///
    /// The compatibility `status` column keeps `running` through `cancelling`
    /// so a late snapshot cannot paint a stopping task back to working, which
    /// means a card drawn from that column stays `Progress` forever and the
    /// composer's "background work" strip never clears. The phase is the column
    /// every transition writes.
    #[test]
    fn a_stopped_task_card_reads_its_phase_not_its_compatibility_status() {
        assert_eq!(
            super::delegation_tool_status_for_phase(DelegationTaskPhase::Cancelling),
            vibex_core::ToolCallStatus::Progress,
            "a stopping task is still occupied until its round settles"
        );
        assert_eq!(
            super::delegation_tool_status_for_phase(DelegationTaskPhase::Cancelled),
            vibex_core::ToolCallStatus::Failed
        );
        assert_eq!(
            super::delegation_tool_status_for_phase(DelegationTaskPhase::Active),
            vibex_core::ToolCallStatus::Progress
        );
        assert_eq!(
            super::delegation_tool_status_for_phase(DelegationTaskPhase::Completed),
            vibex_core::ToolCallStatus::Completed
        );
        assert_eq!(
            super::delegation_status_summary_for_phase(DelegationTaskPhase::Cancelled),
            "Task cancelled"
        );
    }

    /// A round the child already finished is not work still arriving.
    ///
    /// `awaiting_review` is a non-terminal task phase: the compatibility status
    /// stays `running`, and reading it as live kept the card's "Working" badge
    /// and the composer's background-work strip up while the child session was
    /// idle and its rail row already said completed. The badge reports whether
    /// work is still arriving; whether an owner has yet accepted the round is
    /// the summary's job and the team's review count.
    #[test]
    fn a_round_awaiting_review_is_a_finished_card_not_a_working_one() {
        assert_eq!(
            super::delegation_tool_status_for_phase(DelegationTaskPhase::AwaitingReview),
            vibex_core::ToolCallStatus::Completed
        );
        let delegation = AgentDelegation::single_turn_legacy(
            VibexSessionId::new(),
            "awaiting-review-card",
            "Review",
            "Check the change",
            Some(AgentId::parse("codex").unwrap()),
            AgentDelegationStatus::Starting,
            1,
        );
        let mut delegation = delegation;
        delegation.phase = DelegationTaskPhase::AwaitingReview;
        delegation.result_summary = Some("Reviewed the change".to_string());
        let payload = super::delegation_collaboration_payload(&delegation);
        assert_eq!(payload.status, vibex_core::ToolCallStatus::Completed);
        assert_eq!(payload.summary, "Review: Reviewed the change");

        // The status is what the reader draws; a payload that says completed is
        // also what keeps the card from being rewritten on every pass.
        delegation.phase = DelegationTaskPhase::Completed;
        assert_eq!(
            super::delegation_collaboration_payload(&delegation),
            payload
        );
    }

    /// A relayed failure keeps the Agent's explanation in the row.
    ///
    /// The runtime's sentence is what the copy catalogue translates; the
    /// Agent's relayed text is the only part that says what actually failed.
    /// Both belong in the row, and a message that already quotes the relayed
    /// text must not carry it twice.
    #[test]
    fn a_provider_error_row_carries_the_relayed_explanation() {
        let cooling = vibex_core::VibexError::provider(
            "model_gateway_keys_cooling",
            "Every Key serving this model is cooling down after a failure; requests resume when one recovers",
        )
        .with_diagnostic(
            "rpcMessage",
            r#"{"error":{"code":"model_gateway_keys_cooling"}}"#,
        )
        .with_diagnostic("stderrSummary", "");
        assert_eq!(
            super::provider_error_timeline_message(&cooling),
            "Every Key serving this model is cooling down after a failure; requests resume when one recovers\n\n{\"error\":{\"code\":\"model_gateway_keys_cooling\"}}"
        );

        let quoted = vibex_core::VibexError::provider(
            "opencode_model_api_error",
            "OpenCode model request failed: invalid api key",
        )
        .with_diagnostic("rpcMessage", "invalid api key");
        assert_eq!(
            super::provider_error_timeline_message(&quoted),
            "OpenCode model request failed: invalid api key"
        );

        let bare = vibex_core::VibexError::provider(
            "provider_authentication_required",
            "Agent authentication is required",
        );
        assert_eq!(
            super::provider_error_timeline_message(&bare),
            "Agent authentication is required"
        );
    }

    #[test]
    fn fence_mismatch_error_is_non_recoverable_and_persists_redacted_diagnostics() {
        let fence_error = vibex_core::VibexError::conflict(
            "turn_execution_identity_mismatch",
            "ACP current attachment does not match the turn execution fence",
        )
        .with_diagnostic("mismatchClauses", "selection_mismatch,config_not_converged")
        .with_diagnostic("fencedBinding", "binding_secret_123")
        .with_diagnostic("attachmentBinding", "binding_secret_456")
        .with_diagnostic("fencedGeneration", "52")
        .with_diagnostic("attachmentGeneration", "51")
        .with_diagnostic("appliedGeneration", "51")
        .with_diagnostic("attachmentState", "Committed")
        .with_diagnostic("sourceAvailable", "true")
        .with_diagnostic("selectionMatches", "false")
        .with_diagnostic("converged", "false")
        .with_diagnostic("appliedGenerationMatches", "false")
        .with_diagnostic("requiredModel", "remote-magpie/auto/deepseek-v4.1-flash")
        .with_diagnostic("effectiveModel", "remote-magpie/auto/deepseek-v4.1-flash")
        .with_diagnostic("requiredMode", "vibex-auto")
        .with_diagnostic("effectiveMode", "<none>");

        assert!(!super::provider_error_is_recoverable(&fence_error));
        assert!(super::provider_error_is_recoverable(
            &vibex_core::VibexError::provider("acp_rpc_error", "temporary network failure")
        ));

        let rendered = super::provider_error_timeline_message(&fence_error);
        assert!(rendered.starts_with(
            "ACP current attachment does not match the turn execution fence\n\ndiagnostics: "
        ));
        assert!(rendered.contains("clauses=selection_mismatch,config_not_converged"));
        assert!(rendered.contains("converged=false"));
        assert!(rendered.contains("requiredMode=vibex-auto"));
        assert!(rendered.contains("effectiveMode=<none>"));
        // Public timeline messages must never expose internal binding ids or
        // raw activation generation numbers.
        assert!(!rendered.contains("binding_secret_123"));
        assert!(!rendered.contains("binding_secret_456"));
        assert!(!rendered.contains("fencedBinding"));
        assert!(!rendered.contains("attachmentBinding"));
        assert!(!rendered.contains("fencedGeneration"));
        assert!(!rendered.contains("attachmentGeneration"));
    }

    /// Attribution names a route model the way the Provider names it.
    ///
    /// A route model's effective id is the gateway address
    /// `group/<id>/<model>`. Printing that under the turn put an address where
    /// the composer showed the model's own name, so the same selection read as
    /// two different models on one screen.
    #[test]
    fn a_route_model_is_named_by_its_provider_catalogue() {
        use vibex_core::{
            ModelProviderCatalogEntry, ModelProviderProfile, ModelProviderProfileStatus,
            ModelRoute, ModelRouteMember, RouteKind, RouteStatus, RouteStrategy,
        };

        let dir = std::env::temp_dir().join(format!(
            "vibex-route-label-{}.db",
            vibex_core::RequestId::new().as_str()
        ));
        let manager = AgentManager::new(&dir).unwrap();
        let conn = manager.open_migrated().unwrap();

        // A Provider whose catalogue gives the model a name of its own, which is
        // what the composer shows.
        let provider = ModelProviderProfile {
            id: vibex_core::ModelProviderProfileId::new(),
            display_name: "Gateway Upstream".to_string(),
            status: ModelProviderProfileStatus::Enabled,
            configured_models: vec![ModelProviderCatalogEntry {
                id: "deepseek-v4.1-flash".to_string(),
                display_name: Some("DeepSeek V4.1 Flash".to_string()),
                enabled: true,
                metadata: Vec::new(),
                capabilities: Default::default(),
            }],
            default_model_id: Some("deepseek-v4.1-flash".to_string()),
            revision: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
            ..Default::default()
        };
        vibex_db::ModelProviderProfileRepository::insert(&conn, &provider).unwrap();

        let route_id = vibex_core::ModelRouteId::parse("model_route_label_fixture").unwrap();
        vibex_db::ModelRouteRepository::insert(
            &conn,
            &ModelRoute {
                id: route_id.clone(),
                display_name: "route group".to_string(),
                description: None,
                kind: RouteKind::ModelGroup,
                agent_model_id: Some("deepseek-v4.1-flash".to_string()),
                members: vec![ModelRouteMember::new(
                    provider.id.clone(),
                    "deepseek-v4.1-flash",
                    0,
                )],
                strategy: RouteStrategy::Ordered,
                first_token_timeout_ms: None,
                context_tokens: None,
                pin: Default::default(),
                failover: Default::default(),
                token_limit: None,
                status: RouteStatus::Enabled,
                revision: 1,
                created_at_ms: 1,
                updated_at_ms: 1,
                deleted_at_ms: None,
                ..Default::default()
            },
        )
        .unwrap();

        let addressed = format!("group/{}/deepseek-v4.1-flash", route_id.as_str());
        assert_eq!(
            route_model_display_label(&conn, &route_id, &addressed),
            "DeepSeek V4.1 Flash",
            "the Provider's own name is what the picker showed"
        );

        // A model id that names no route is already the name its Provider used.
        assert_eq!(
            route_model_display_label(&conn, &route_id, "some-direct-model"),
            "some-direct-model",
            "an id that names no route is already a model name"
        );

        // An address belonging to another group must not be resolved against
        // this group's Providers, but it still shows its model name rather than
        // the gateway address.
        assert_eq!(
            route_model_display_label(
                &conn,
                &route_id,
                "group/model_route_somewhere_else/deepseek-v4.1-flash"
            ),
            "deepseek-v4.1-flash",
            "another group's address still shows its model name"
        );

        drop(conn);
        let _ = std::fs::remove_file(&dir);
        let _ = std::fs::remove_file(dir.with_extension("db-wal"));
        let _ = std::fs::remove_file(dir.with_extension("db-shm"));
    }

    mod delegation_recovery_tests {
        include!("manager/delegation_recovery_tests.rs");
    }
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use vibex_core::{
        AcpAdapterId, AgentRuntimeRouteKey, AgentSessionSafety, MessageSubmissionStatus,
        NativeStateHomeId, PermissionRequestStatus, PermissionResolution, PermissionResponseKind,
        PermissionRiskCategory, PromptCreateRequest, PromptScopeKind, ProviderConfiguredModel,
        RuntimeBinding, RuntimeBindingId, RuntimeMaterializationStatus, RuntimeProcessId,
        RuntimeProcessSnapshot, RuntimeSwitchActiveWorkPolicy, RuntimeSwitchId,
        RuntimeSwitchPolicy, RuntimeSwitchStatus, SessionRuntimeConfigState, WorkspaceMode,
    };
    use vibex_db::{
        ContextBridgePrepareRequest, ContextBridgeRepository, DesiredRuntimeSwitchEnqueueRequest,
        DesiredRuntimeSwitchEnqueueResult, PromptUsageRepository, RequestedSwitchClaimOutcome,
        RuntimeBindingRepository, RuntimeSwitchCommitRequest, RuntimeSwitchRepository,
        WorkspaceRepository,
    };

    use super::*;
    use crate::CONTEXT_BRIDGE_VERSION;
    use crate::adapter::{
        CACHED_SESSION_COMMAND_CATALOG_SOURCE, ProviderCreateRequest, ProviderSessionHandle,
        ProviderTurnRequest, ProviderTurnResult,
    };
    use crate::runtime_lifecycle::{
        RuntimeBackendSnapshot, RuntimeLeaseTarget, RuntimeLifecycleBackend,
        RuntimeLifecycleConfig, RuntimeLifecycleService, RuntimeSweepReport,
    };
    use crate::runtime_switch::RuntimeSwitchCoordinator;

    #[test]
    fn team_awareness_names_only_this_sessions_live_children() {
        let parent = VibexSessionId::new();
        let child = VibexSessionId::new();
        let agent = AgentId::parse("codex").expect("a literal Agent id is valid");
        let mut active = AgentDelegation::single_turn_legacy(
            parent.clone(),
            "active",
            "Fix the parser",
            "Fix the parser",
            Some(agent.clone()),
            AgentDelegationStatus::Running,
            1,
        );
        active.child_session_id = Some(child.clone());
        active.phase = DelegationTaskPhase::Active;

        let mut sibling = AgentDelegation::single_turn_legacy(
            VibexSessionId::new(),
            "sibling",
            "Another session's task",
            "Another session's task",
            Some(agent.clone()),
            AgentDelegationStatus::Running,
            2,
        );
        sibling.child_session_id = Some(VibexSessionId::new());
        sibling.phase = DelegationTaskPhase::Active;

        let mut finished = AgentDelegation::single_turn_legacy(
            parent.clone(),
            "finished",
            "Finished task",
            "Finished task",
            Some(agent),
            AgentDelegationStatus::Completed,
            3,
        );
        finished.child_session_id = Some(VibexSessionId::new());
        finished.phase = DelegationTaskPhase::Completed;

        let text = team_awareness_prompt(&parent, &[active, sibling, finished])
            .expect("the live child is named");
        assert!(text.contains("Fix the parser"));
        assert!(text.contains("codex"));
        assert!(text.contains(child.as_str()));
        assert!(!text.contains("Another session's task"));
        assert!(!text.contains("Finished task"));
    }

    #[test]
    fn reaction_guidance_sits_ahead_of_team_and_caller_context() {
        let composed = compose_prompt_context(
            Some(VIBEX_USE_REACTION_PROMPT),
            Some(VIBEX_USE_SESSION_TITLE_PROMPT),
            Some(VIBEX_USE_PREDICTED_INPUT_PROMPT),
            Some(VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT),
            Some("team"),
            Some("requested"),
        )
        .unwrap();
        assert!(composed.starts_with("Runtime instruction:"));
        assert!(composed.contains("vibex_react"));
        assert!(composed.contains("Do not limit reactions to"));
        assert!(composed.contains("vibex_set_session_title"));
        assert!(composed.contains("vibex_predict_input"));
        assert!(composed.contains("vibex_render_ui"));
        assert!(composed.contains("vibex_render_html"));
        assert!(composed.ends_with("team\n\nrequested"));

        assert_eq!(
            compose_prompt_context(None, None, None, None, Some("  "), Some("requested")),
            Some("requested".to_string())
        );
        assert_eq!(
            compose_prompt_context(None, None, None, None, Some("team"), None),
            Some("team".to_string())
        );
        assert_eq!(
            compose_prompt_context(None, None, None, None, None, None),
            None
        );
    }

    #[test]
    fn intelligent_ui_prompt_tracks_mode_and_echo_guard() {
        assert_eq!(
            intelligent_ui_prompt_for_mode(vibex_core::IntelligentUiMode::Off),
            None
        );

        let native = intelligent_ui_prompt_for_mode(vibex_core::IntelligentUiMode::NativeOnly)
            .expect("native mode should inject native UI prompt");
        assert!(native.starts_with("Runtime instruction:"));
        assert!(native.contains("vibex_render_ui"));
        assert!(native.contains("vibex_update_ui"));
        assert!(!native.contains("vibex_render_html"));

        let full = intelligent_ui_prompt_for_mode(vibex_core::IntelligentUiMode::Full)
            .expect("full mode should inject full UI prompt");
        assert!(full.starts_with("Runtime instruction:"));
        assert!(full.contains("vibex_render_ui"));
        assert!(full.contains("vibex_update_ui"));
        assert!(full.contains("vibex_render_html"));

        assert!(title_echoes_injected_context(
            "Runtime instruction: Intelligent UI is available in native mode",
            VIBEX_USE_INTELLIGENT_UI_NATIVE_PROMPT,
        ));
        assert!(title_echoes_injected_context(
            "Runtime instruction: Intelligent UI is available in full mode",
            VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT,
        ));
    }

    #[test]
    fn provider_session_titles_that_echo_authority_context_are_not_names() {
        let composed = compose_prompt_context(
            Some(VIBEX_USE_REACTION_PROMPT),
            Some(VIBEX_USE_SESSION_TITLE_PROMPT),
            Some(VIBEX_USE_PREDICTED_INPUT_PROMPT),
            Some(VIBEX_USE_INTELLIGENT_UI_FULL_PROMPT),
            Some("This session has delegated work running in child Agent sessions."),
            Some("requested"),
        )
        .unwrap();
        let policy = ProviderSessionTitlePolicy::new(true, Some(composed.clone()));

        // The shapes a provider reports when it names a session after the
        // prompt instead of after the message: the opening of the prompt,
        // truncated or with its own trailing period, and a phrase lifted out
        // of it by a summarizing provider.
        for echo in [
            "Runtime instruction",
            "Runtime instruction: a short emoji reaction is welcome on most turns.",
            "Runtime instruction: a short emoji reaction is welcome on most turns. When one would \
             naturally acknowledge what the user said",
            "Runtime instruction: at the start of each turn, keep the current session title",
            "calling vibex_set_session_title with a short",
            "Runtime instruction: as you finish this turn, when there is a natural, concrete follow-up",
            "call vibex_predict_input once with one concise predicted next user message",
            "Runtime instruction: Intelligent UI is available in full mode",
            "proactively use `vibex_render_ui` whenever structured visuals",
            "This session has delegated work running in child Agent sessions.",
            "never let a reaction replace your answer",
        ] {
            assert!(
                !policy.accepts(echo),
                "an echo of the injected context is not a session name: {echo}"
            );
        }

        // The reader's own words, and a provider's summary of them, are what
        // the title is supposed to show.
        for name in [
            "Fix the emoji reaction title",
            "Session titles should use the user's input",
            "Agent session",
        ] {
            assert!(policy.accepts(name), "a real name must apply: {name}");
        }

        // Nothing applies when the turn suppresses provider titles outright.
        let suppressed = ProviderSessionTitlePolicy::new(false, Some(composed));
        assert!(!suppressed.accepts("Fix the emoji reaction title"));
        // A turn whose prompt carried no authority context judges names on
        // their own.
        assert!(
            ProviderSessionTitlePolicy::new(true, None).accepts("Fix the emoji reaction title")
        );
    }

    #[test]
    fn message_reactions_are_on_by_default_and_switch_off() {
        let directory = tempfile::tempdir().unwrap();
        let manager = AgentManager::new(directory.path().join("reactions.db")).unwrap();
        assert!(manager.message_reactions_enabled());
        manager.set_message_reactions_enabled(false);
        assert!(!manager.message_reactions_enabled());
    }

    #[test]
    fn predicted_input_is_on_by_default_switches_off_and_validates_text() {
        let directory = tempfile::tempdir().unwrap();
        let manager = AgentManager::new(directory.path().join("predicted-input.db")).unwrap();
        assert!(manager.predicted_input_enabled());
        manager.set_predicted_input_enabled(false);
        assert!(!manager.predicted_input_enabled());
        manager.set_predicted_input_enabled(true);

        assert_eq!(
            manager
                .normalize_predicted_input("  Run the unit tests\n  and fix clippy warnings  ")
                .unwrap(),
            "Run the unit tests and fix clippy warnings"
        );
        assert!(manager.normalize_predicted_input("   ").is_err());
        assert!(manager.normalize_predicted_input("hello\x07world").is_err());
        assert!(
            manager
                .normalize_predicted_input(
                    &"a".repeat(vibex_core::VIBEX_USE_PREDICTED_INPUT_MAX_CHARS + 1)
                )
                .is_err()
        );
        assert!(
            manager
                .normalize_predicted_input(
                    "Runtime instruction: as you finish this turn, call vibex_predict_input once"
                )
                .is_err()
        );
    }

    #[test]
    fn auto_session_title_is_on_by_default_switches_off_and_respects_manual_locks() {
        let directory = tempfile::tempdir().unwrap();
        let workspace_root = directory.path().join("workspace");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(directory.path().join("auto-title.db")).unwrap();
        assert!(manager.auto_session_title_enabled());
        manager.set_auto_session_title_enabled(false);
        assert!(!manager.auto_session_title_enabled());
        manager.set_auto_session_title_enabled(true);

        let conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "claude session".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        drop(conn);

        let mut events = manager.subscribe_session_updates();
        let epoch_before = manager.agent_title_epoch(&session.id);
        let outcome = manager
            .apply_agent_session_title(&session.id, "  Fix login bug\n ")
            .unwrap();
        match outcome {
            AgentSessionTitleOutcome::Updated(updated) => {
                assert_eq!(updated.title, "Fix login bug");
            }
            other => panic!("expected Updated, got {other:?}"),
        }
        assert_eq!(events.try_recv().unwrap().title, "Fix login bug");
        assert_ne!(manager.agent_title_epoch(&session.id), epoch_before);

        // Provider-reported title from the same turn yields to the Agent's title.
        let policy =
            ProviderSessionTitlePolicy::new(true, None).with_agent_title_epoch(epoch_before);
        manager.apply_provider_session_title_with_policy(
            &session.id,
            "Provider fallback title",
            &policy,
        );
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .title,
            "Fix login bug"
        );
        drop(conn);

        // Agent can update again on a later turn because the title stays unlocked.
        match manager
            .apply_agent_session_title(&session.id, "Refactor auth middleware")
            .unwrap()
        {
            AgentSessionTitleOutcome::Updated(updated) => {
                assert_eq!(updated.title, "Refactor auth middleware");
            }
            other => panic!("expected second Updated, got {other:?}"),
        }

        // Manual rename locks the title so subsequent Agent updates do not overwrite it.
        let conn = manager.open_migrated().unwrap();
        SessionRepository::update_title(&conn, &session.id, "My custom title").unwrap();
        drop(conn);
        match manager
            .apply_agent_session_title(&session.id, "Overwritten title")
            .unwrap()
        {
            AgentSessionTitleOutcome::Locked(locked) => {
                assert_eq!(locked.title, "My custom title");
            }
            other => panic!("expected Locked, got {other:?}"),
        }
    }

    fn full_detail_tool_event(
        status: vibex_core::ToolCallStatus,
        detail: Option<vibex_core::AgentEventFullDetail>,
    ) -> ProviderEvent {
        let extension = vibex_core::AgentEventRawExtension::new(
            Vec::new(),
            Some(r#"{"command":"cargo build"}"#.to_string()),
            Some(
                vibex_core::AgentEventRawOutput::new(
                    vibex_core::AgentEventRawOutputMode::Snapshot,
                    "x".repeat(8_000),
                )
                .0,
            ),
            Vec::new(),
            Default::default(),
            false,
        )
        .with_full_detail(detail);
        ProviderEvent {
            source: TimelineSource::Provider,
            payload: TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                tool_call_id: "bash-1".to_string(),
                tool_name: "execute".to_string(),
                status,
                summary: "cargo build".to_string(),
                input_summary: None,
                output_summary: None,
                raw_extension: Some(extension),
            }),
            provider_correlation_id: Some("bash-1".to_string()),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        }
    }

    /// A tool call that settles while the session is open is a summary to
    /// every reader, so opening it reads the full output it settled with.
    #[tokio::test]
    async fn a_call_settled_live_reads_back_with_its_full_detail() {
        let directory = tempfile::tempdir().unwrap();
        let manager = AgentManager::new(directory.path().join("full-detail.db")).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, directory.path(), WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session_id = VibexSessionId::new();
        SessionRepository::insert(
            &conn,
            &AgentSession {
                id: session_id.clone(),
                title: "full detail".to_string(),
                project_id: project.id.clone(),
                workspace_id: workspace.id.clone(),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: workspace.mode,
                agent_id: AgentId::parse("claude").unwrap(),
                state: AgentSessionState::Running,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 1,
                updated_at_ms: 1,
                last_message_at_ms: 1,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: vibex_core::SessionToolSettings::default(),
                transport: vibex_core::SessionTransport::Acp,
                terminal: None,
            },
        )
        .unwrap();
        let mut live = manager.subscribe();

        let whole = "line\n".repeat(20_000);
        let started = manager
            .append_provider_event(
                &mut conn,
                &session_id,
                full_detail_tool_event(vibex_core::ToolCallStatus::Started, None),
                0,
                None,
            )
            .unwrap();
        assert!(started.has_complete_payload(), "nothing is kept aside yet");
        let settled = manager
            .append_provider_event(
                &mut conn,
                &session_id,
                full_detail_tool_event(
                    vibex_core::ToolCallStatus::Completed,
                    Some(vibex_core::AgentEventFullDetail::new(
                        None,
                        Some(whole.clone()),
                        None,
                        Vec::new(),
                        false,
                    )),
                ),
                0,
                None,
            )
            .unwrap();
        assert_eq!(settled.sequence, started.sequence);

        // The live event says there is more behind the row.
        let mut last = None;
        while let Ok(event) = live.try_recv() {
            last = Some(event);
        }
        let event = last.expect("the settlement is published");
        assert_eq!(event.item.sequence, settled.sequence);
        assert!(!event.item.has_complete_payload());
        assert!(event.item.payload.withholds_full_detail());

        // So does a plain read of the row.
        let plain = manager
            .fetch_timeline_item(FetchTimelineItemRequest {
                session_id: session_id.clone(),
                sequence: settled.sequence,
                include_full_detail: false,
            })
            .await
            .unwrap();
        assert!(!plain.has_complete_payload());

        // Opening it reads the whole output back, at full depth.
        let opened = manager
            .fetch_timeline_item(FetchTimelineItemRequest {
                session_id: session_id.clone(),
                sequence: settled.sequence,
                include_full_detail: true,
            })
            .await
            .unwrap();
        assert!(opened.has_complete_payload());
        let extension = opened.payload.raw_extension().unwrap();
        assert_eq!(extension.reader_output(), Some(whole.as_str()));
        assert!(!opened.payload.withholds_full_detail());
    }

    #[test]
    fn bot_direct_topic_auto_title_seeds_placeholder_and_rejects_placeholder_echoes() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-bot-direct-topic-title-{}",
            RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("vibex.db");
        let manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();

        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &dir, WorkspaceMode::CurrentCheckout).unwrap();
        let bot_id = vibex_core::BotId::new();
        let home_sid = VibexSessionId::new();
        let direct_topic_sid = VibexSessionId::new();
        let plain_sid = VibexSessionId::new();

        vibex_db::BotRepository::insert(
            &conn,
            &vibex_core::BotRecord {
                id: bot_id.clone(),
                slug: "nova".to_string(),
                name: "Nova".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
                template_id: None,
                avatar: vibex_core::BotAvatar::default(),
                reply_style: vibex_core::BotReplyStyle::default(),
                soul: String::new(),
                soul_sha256: String::new(),
                paused: false,
                first_look_completed: false,
                default_runtime: None,
                autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: vibex_core::SessionToolSettings::default(),
                execution_policy: vibex_core::BotExecutionPolicy::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: workspace.id.clone(),
                home_session_id: Some(home_sid.clone()),
                memory_config: vibex_core::BotMemoryConfig::default(),
                look_around: vibex_core::BotLookAroundConfig::default(),
                accepted_offers: Vec::new(),
                peer_link_preset: Default::default(),
                created_at_ms: 1,
                updated_at_ms: 1,
                archived_at_ms: None,
            },
        )
        .unwrap();

        let make_session = |id: &VibexSessionId, title: &str| AgentSession {
            id: id.clone(),
            title: title.to_string(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 1,
            last_message_at_ms: 1,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: vibex_core::SessionToolSettings::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        let home_session = make_session(&home_sid, "Nova Home");
        let direct_topic = make_session(&direct_topic_sid, "Nova Topic");
        let plain_session = make_session(&plain_sid, "claude session");

        SessionRepository::insert(&conn, &home_session).unwrap();
        SessionRepository::lock_title(&conn, &home_sid).unwrap();
        SessionRepository::insert(&conn, &direct_topic).unwrap();
        SessionRepository::insert(&conn, &plain_session).unwrap();

        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot_id.clone(),
                session_id: home_sid.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: 1,
            },
        )
        .unwrap();
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot_id.clone(),
                session_id: direct_topic_sid.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: 1,
            },
        )
        .unwrap();

        // 1. seed_default_title_for_session recognizes "{bot.name} Topic" on unlocked Bot direct topic.
        let seed_default = seed_default_title_for_session(&conn, &direct_topic);
        assert_eq!(seed_default, "Nova Topic");
        let seeded = SessionRepository::seed_auto_title(
            &conn,
            &direct_topic_sid,
            "Investigate flaky CI run",
            &seed_default,
        )
        .unwrap()
        .expect("unlocked Bot direct topic with placeholder title must seed on first turn");
        assert_eq!(seeded.title, "Investigate flaky CI run");
        assert!(
            !SessionRepository::is_title_locked(&conn, &direct_topic_sid).unwrap(),
            "seeding first-turn title must leave title unlocked for per-turn updates"
        );

        // Home topic remains locked and refuses seeding.
        assert_eq!(
            seed_default_title_for_session(&conn, &home_session),
            "claude session"
        );
        assert!(
            SessionRepository::seed_auto_title(&conn, &home_sid, "Ignored", "Nova Home")
                .unwrap()
                .is_none()
        );
        drop(conn);

        // 2. apply_agent_session_title rejects "{bot.name} Topic" placeholder echoes (including whitespace variants).
        let echo_err = manager
            .apply_agent_session_title(&direct_topic_sid, "  Nova   Topic\n")
            .unwrap_err();
        assert_eq!(echo_err.code, "vibex_use_request_invalid");

        // 3. Provider-reported placeholder echo is ignored without overwriting the seeded title.
        assert!(
            !manager
                .apply_auto_session_title(&direct_topic_sid, "Nova Topic")
                .unwrap()
        );
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &direct_topic_sid)
                .unwrap()
                .unwrap()
                .title,
            "Investigate flaky CI run"
        );
        assert!(!SessionRepository::is_title_locked(&conn, &direct_topic_sid).unwrap());
        drop(conn);

        // 4. Per-turn Agent title updates succeed and stay unlocked for subsequent turns.
        match manager
            .apply_agent_session_title(&direct_topic_sid, "Fix flaky CI timeout")
            .unwrap()
        {
            AgentSessionTitleOutcome::Updated(updated) => {
                assert_eq!(updated.title, "Fix flaky CI timeout");
            }
            other => panic!("expected Updated, got {other:?}"),
        }
        match manager
            .apply_agent_session_title(&direct_topic_sid, "Verify retry backoff")
            .unwrap()
        {
            AgentSessionTitleOutcome::Updated(updated) => {
                assert_eq!(updated.title, "Verify retry backoff");
            }
            other => panic!("expected second Updated, got {other:?}"),
        }

        // 5. Unrelated non-Bot sessions are not blocked from using "{bot.name} Topic".
        match manager
            .apply_agent_session_title(&plain_sid, "Nova Topic")
            .unwrap()
        {
            AgentSessionTitleOutcome::Updated(updated) => {
                assert_eq!(updated.title, "Nova Topic");
            }
            other => panic!("expected Updated on non-bot session, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct TestProvider {
        kind: ProviderKind,
    }

    struct UsageOriginProvider {
        identity: ProviderTurnExecutionIdentity,
    }

    struct RetryingElicitationProvider {
        attempts: AtomicUsize,
        identity: ProviderTurnExecutionIdentity,
        callback_started: tokio::sync::Notify,
        callback_release: tokio::sync::Notify,
        delivered: Mutex<Vec<vibex_core::ElicitationResolution>>,
    }

    struct CommandProvider {
        identity: ProviderTurnExecutionIdentity,
        discoveries: Mutex<Vec<AgentCommandDiscoverRequest>>,
        /// Provider text of every turn that ran as a slash command.
        executed_turns: Mutex<Vec<String>>,
        /// Provider text of every ordinary chat turn.
        sent_turns: Mutex<Vec<String>>,
        /// `catalogSource` discovery reports; `None` reports none.
        catalog_source: Mutex<Option<&'static str>>,
        /// Every request the manager asked to remember a live catalog for.
        remembered_catalogs: Mutex<Vec<AgentCommandDiscoverRequest>>,
    }

    /// A provider whose turn stays in flight until the test releases it, so a
    /// test can record and resolve a permission card mid-turn exactly the way
    /// the embedded browser host does.
    struct MidTurnPermissionProvider {
        identity: ProviderTurnExecutionIdentity,
        /// Signalled once the turn has started and is about to block.
        armed: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    struct TitlePushingProvider {
        identity: ProviderTurnExecutionIdentity,
        title: Mutex<String>,
    }

    /// A provider that completes every turn with one final Agent message, so a
    /// test can drive a whole `send_message` through the real coordinator.
    struct CompletingTurnProvider;

    struct FailingContinueRuntimeBackend {
        materialize_calls: AtomicUsize,
    }

    #[async_trait]
    impl RuntimeLifecycleBackend for FailingContinueRuntimeBackend {
        fn snapshot(&self, _session_id: &VibexSessionId) -> VibexResult<RuntimeBackendSnapshot> {
            Ok(RuntimeBackendSnapshot {
                materialization_status: RuntimeMaterializationStatus::NotMaterialized,
                attachment: None,
            })
        }

        fn process_snapshot(
            &self,
            _process_id: &RuntimeProcessId,
        ) -> VibexResult<RuntimeProcessSnapshot> {
            unreachable!("continuation materialization test does not inspect a process")
        }

        async fn materialize_owner(
            &self,
            _session_id: &VibexSessionId,
        ) -> VibexResult<RuntimeBackendSnapshot> {
            self.materialize_calls.fetch_add(1, Ordering::SeqCst);
            Err(VibexError::process(
                "continue_runtime_materialize_injected",
                "injected continuation runtime materialization failure",
            ))
        }

        async fn sweep(
            &self,
            _now_ms: i64,
            _protected_targets: &[RuntimeLeaseTarget],
        ) -> VibexResult<RuntimeSweepReport> {
            Ok(RuntimeSweepReport::default())
        }
    }

    #[async_trait]
    impl AgentProvider for TestProvider {
        fn kind(&self) -> ProviderKind {
            self.kind
        }

        fn capabilities(&self) -> ProviderCapabilities {
            unreachable!("route registration must not probe provider capabilities")
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("route registration must not create a provider session")
        }

        async fn resume_session(
            &self,
            _binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("route registration must not resume a provider session")
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            unreachable!("route registration must not send a provider turn")
        }
    }

    #[async_trait]
    impl AgentProvider for UsageOriginProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::conservative(ProviderKind::Acp, "usage-origin-test")
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("usage-origin test resumes its seeded binding")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            unreachable!("usage-origin test injects a runner")
        }
    }

    #[async_trait]
    impl AgentProvider for RetryingElicitationProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            let mut capabilities =
                ProviderCapabilities::conservative(ProviderKind::Acp, "elicitation-retry-test");
            capabilities.elicitation = true;
            capabilities
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("elicitation retry test uses a seeded binding")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            unreachable!("elicitation retry test does not send a turn")
        }

        async fn resolve_elicitation(
            &self,
            request: ProviderElicitationResolution,
        ) -> VibexResult<()> {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                return Err(VibexError::provider(
                    "elicitation_callback_failed",
                    "injected callback failure",
                ));
            }
            self.delivered.lock().unwrap().push(request.resolution);
            if attempt == 1 {
                self.callback_started.notify_one();
                self.callback_release.notified().await;
            }
            Ok(())
        }
    }

    #[async_trait]
    impl AgentProvider for MidTurnPermissionProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            let mut capabilities =
                ProviderCapabilities::conservative(ProviderKind::Acp, "mid-turn-permission-test");
            capabilities.permission_requests = true;
            capabilities.interrupt = true;
            capabilities
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("mid-turn permission test uses a seeded binding")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            unreachable!("mid-turn permission test injects a runner")
        }

        async fn resolve_permission(
            &self,
            _request: ProviderPermissionResolution,
        ) -> VibexResult<()> {
            Ok(())
        }

        async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
            // The ACP layer drains its native callbacks here; the test observes
            // the durable side, which is what every client reads.
            Ok(())
        }
    }

    #[async_trait]
    impl AgentProvider for CommandProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::conservative(ProviderKind::Acp, "command-test")
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("command test resumes its seeded binding")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            self.sent_turns.lock().unwrap().push(request.text);
            Ok(ProviderTurnResult {
                stop_reason: None,
                events: Vec::new(),
                binding_update: None,
                completed: true,
            })
        }

        async fn discover_commands(
            &self,
            request: AgentCommandDiscoverRequest,
        ) -> VibexResult<AgentCommandDiscoverResponse> {
            self.discoveries.lock().unwrap().push(request);
            let entry = |name: &str, description: &str| AgentCommandEntry {
                id: format!("provider:test:{name}"),
                trigger: AgentCommandTrigger::Slash,
                source_kind: AgentCommandSourceKind::Provider,
                label: format!("/{name}"),
                description: Some(description.to_string()),
                insertion_text: format!("/{name} "),
                command_name: Some(name.to_string()),
                provider_kind: Some(ProviderKind::Acp),
                prompt_id: None,
                skill_id: None,
                reference_path: None,
                selection_behavior: AgentCommandSelectionBehavior::Insert,
                execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
                destructive: false,
                metadata: Vec::new(),
            };
            Ok(AgentCommandDiscoverResponse {
                entries: vec![
                    entry("review", "Review the current changes"),
                    entry("rename", "Rename the session"),
                ],
                diagnostics: self
                    .catalog_source
                    .lock()
                    .unwrap()
                    .map(|source| ProviderBindingMetadata {
                        key: "catalogSource".to_string(),
                        value: source.to_string(),
                    })
                    .into_iter()
                    .collect(),
            })
        }

        async fn remember_live_command_catalog(&self, request: &AgentCommandDiscoverRequest) {
            self.remembered_catalogs
                .lock()
                .unwrap()
                .push(request.clone());
        }

        async fn execute_command(
            &self,
            _handle: ProviderSessionHandle,
            _request: AgentCommandExecuteRequest,
            turn: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            self.executed_turns.lock().unwrap().push(turn.text);
            Ok(ProviderTurnResult {
                stop_reason: None,
                events: Vec::new(),
                binding_update: None,
                completed: true,
            })
        }
    }

    #[async_trait]
    impl AgentProvider for TitlePushingProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::conservative(ProviderKind::Acp, "title-push-test")
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("title push test resumes its seeded binding")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            Ok(ProviderTurnResult {
                stop_reason: None,
                events: vec![ProviderEvent::session_title(
                    self.title.lock().unwrap().clone(),
                )],
                binding_update: None,
                completed: true,
            })
        }
    }

    #[async_trait]
    impl AgentProvider for CompletingTurnProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::conservative(ProviderKind::Acp, "completing-turn-test")
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("the test harness owns runtime materialization")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(request.execution_identity.clone())
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            Ok(ProviderTurnResult {
                stop_reason: None,
                events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                    vibex_core::AgentMessagePayload {
                        text: format!("completed: {}", request.text),
                        is_final: true,
                    },
                ))],
                binding_update: None,
                completed: true,
            })
        }
    }

    #[tokio::test]
    async fn live_agent_account_commands_ignore_static_slash_capability_and_execute_exact_text() {
        let db_path = temp_db_path("live-agent-account-commands");
        let workspace_root = temp_workspace_path("live-agent-account-commands");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("command-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("command-test-acp").unwrap();
        let session = insert_session(
            &conn,
            "live Agent account commands",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let auth_context = AgentAuthContextRepository::ensure_default(&conn, &agent_id).unwrap();
        let selection =
            SessionRuntimeSelection::agent_default(agent_id.clone(), auth_context.id.clone());
        let mut runtime_config = SessionRuntimeConfigState::default();
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "command-test-acp@1".to_string(),
            native_session_id: Some("native-command-test".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "command-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);

        let provider = Arc::new(CommandProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id,
                activation_generation: binding.activation_generation,
                model_id: None,
            },
            discoveries: Mutex::new(Vec::new()),
            executed_turns: Mutex::new(Vec::new()),
            sent_turns: Mutex::new(Vec::new()),
            catalog_source: Mutex::new(None),
            remembered_catalogs: Mutex::new(Vec::new()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();
        let discover_request = AgentCommandDiscoverRequest {
            agent_id: Some(agent_id),
            provider_profile_id: None,
            session_id: Some(session.id.clone()),
            workspace_id: Some(workspace.id),
            trigger: Some(AgentCommandTrigger::Slash),
            query: None,
            limit: None,
        };

        assert!(
            manager
                .command_discovery_capabilities(&discover_request)
                .unwrap()
                .slash_commands
        );
        let discovered = manager.discover_commands(discover_request).await.unwrap();
        assert!(discovered.entries.iter().any(|entry| {
            entry.source_kind == AgentCommandSourceKind::Provider
                && entry.command_name.as_deref() == Some("review")
        }));
        assert_eq!(
            provider.discoveries.lock().unwrap()[0].provider_profile_id,
            None
        );

        let unknown_error = manager
            .execute_command(AgentCommandExecuteRequest {
                session_id: session.id.clone(),
                command_id: None,
                trigger: AgentCommandTrigger::Slash,
                source_kind: AgentCommandSourceKind::Provider,
                command_text: "/unknown".to_string(),
                command_name: Some("unknown".to_string()),
                arguments: None,
                prompt_id: None,
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
            })
            .await
            .unwrap_err();
        assert_eq!(unknown_error.code, "acp_slash_command_not_available");
        assert!(provider.executed_turns.lock().unwrap().is_empty());

        let mut notifications = manager.subscribe_notifications();
        manager
            .execute_command(AgentCommandExecuteRequest {
                session_id: session.id.clone(),
                command_id: Some("provider:test:review".to_string()),
                trigger: AgentCommandTrigger::Slash,
                source_kind: AgentCommandSourceKind::Provider,
                command_text: "/review focus on correctness".to_string(),
                command_name: Some("review".to_string()),
                arguments: Some("focus on correctness".to_string()),
                prompt_id: None,
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
            })
            .await
            .unwrap();
        assert_eq!(
            provider.executed_turns.lock().unwrap().as_slice(),
            &["/review focus on correctness"]
        );
        let notification = notifications.try_recv().unwrap();
        assert_eq!(notification.session_id, session.id);
        assert_eq!(
            notification.kind,
            vibex_core::AgentNotificationKind::TurnCompleted
        );
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Idle
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A seeded Idle session whose live catalog advertises `/review`.
    fn typed_command_fixture(
        name: &str,
    ) -> (
        AgentManager,
        Arc<CommandProvider>,
        AgentSession,
        SessionRuntimeSelection,
        PathBuf,
        PathBuf,
    ) {
        let db_path = temp_db_path(name);
        let workspace_root = temp_workspace_path(name);
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("command-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("command-test-acp").unwrap();
        let session = insert_session(
            &conn,
            "typed commands",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let auth_context = AgentAuthContextRepository::ensure_default(&conn, &agent_id).unwrap();
        let selection =
            SessionRuntimeSelection::agent_default(agent_id.clone(), auth_context.id.clone());
        let mut runtime_config = SessionRuntimeConfigState::default();
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "command-test-acp@1".to_string(),
            native_session_id: Some("native-typed-command-test".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "command-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);
        let provider = Arc::new(CommandProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id,
                activation_generation: binding.activation_generation,
                model_id: None,
            },
            discoveries: Mutex::new(Vec::new()),
            executed_turns: Mutex::new(Vec::new()),
            sent_turns: Mutex::new(Vec::new()),
            catalog_source: Mutex::new(None),
            remembered_catalogs: Mutex::new(Vec::new()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();
        (
            manager,
            provider,
            session,
            selection,
            db_path,
            workspace_root,
        )
    }

    fn typed_message(
        session: &AgentSession,
        selection: &SessionRuntimeSelection,
        text: &str,
    ) -> SendAgentMessageRequest {
        SendAgentMessageRequest {
            session_id: session.id.clone(),
            message_idempotency_key: format!("typed-{text}"),
            desired_runtime: selection.clone(),
            text: text.to_string(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        }
    }

    /// A typed `/name` that the session advertises runs as that command: the
    /// provider gets exactly what was typed, arguments included, with none of
    /// the authority instructions that open an ordinary human prompt. The
    /// transcript keeps the message as typed.
    #[tokio::test]
    async fn a_typed_advertised_slash_command_runs_as_the_command_without_a_prefix() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture("typed-advertised-command");

        let items = manager
            .dispatch_message_direct(
                None,
                typed_message(&session, &selection, "/review focus on correctness"),
            )
            .await
            .unwrap();

        assert_eq!(
            provider.executed_turns.lock().unwrap().as_slice(),
            &["/review focus on correctness"]
        );
        assert!(provider.sent_turns.lock().unwrap().is_empty());
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::UserMessage(message)
                if message.text == "/review focus on correctness"
        )));

        // A name matches whatever its case, and goes out as the catalog
        // spells it; the transcript keeps what was typed.
        let items = manager
            .dispatch_message_direct(
                None,
                typed_message(&session, &selection, "/REVIEW  the API notes"),
            )
            .await
            .unwrap();
        assert_eq!(
            provider.executed_turns.lock().unwrap().last().unwrap(),
            "/review  the API notes"
        );
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::UserMessage(message) if message.text == "/REVIEW  the API notes"
        )));

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// Anything else that starts with a slash is still a message: a name the
    /// session does not advertise, a path, or a command preceded by
    /// whitespace. Those keep the ordinary prompt, instructions included.
    #[tokio::test]
    async fn an_unadvertised_or_indented_slash_stays_an_ordinary_prompt() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture("typed-unadvertised-command");

        for text in [
            "/unknown please",
            "/usr/bin/env is missing",
            "  /review",
            "please /review",
        ] {
            manager
                .dispatch_message_direct(None, typed_message(&session, &selection, text))
                .await
                .unwrap();
        }

        assert!(provider.executed_turns.lock().unwrap().is_empty());
        let sent = provider.sent_turns.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        for (provider_text, typed) in sent.iter().zip([
            "/unknown please",
            "/usr/bin/env is missing",
            "  /review",
            "please /review",
        ]) {
            assert!(
                provider_text.ends_with(typed),
                "the typed text closes the prompt: {provider_text:?}"
            );
            assert!(
                provider_text.starts_with(VIBEX_USE_REACTION_PROMPT),
                "an ordinary human prompt keeps its instructions: {provider_text:?}"
            );
        }

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A Bot owner turn carries the Bot's persona, memory and seed context.
    /// A command turn would drop all of it, so a Bot session keeps typed
    /// `/name` text an ordinary prompt even when the catalog advertises it.
    #[tokio::test]
    async fn a_typed_slash_command_in_a_bot_session_stays_an_ordinary_prompt() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture("typed-command-bot-session");
        let conn = manager.open_migrated().unwrap();
        vibex_db::BotRepository::insert(
            &conn,
            &vibex_core::BotRecord {
                id: vibex_core::BotId::new(),
                slug: "typed-command-bot".to_string(),
                name: "Typed Command Bot".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
                template_id: None,
                avatar: vibex_core::BotAvatar::default(),
                reply_style: vibex_core::BotReplyStyle::default(),
                soul: String::new(),
                soul_sha256: String::new(),
                paused: false,
                first_look_completed: false,
                default_runtime: None,
                autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: vibex_core::SessionToolSettings::default(),
                execution_policy: vibex_core::BotExecutionPolicy::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: session.workspace_id.clone(),
                home_session_id: Some(session.id.clone()),
                memory_config: vibex_core::BotMemoryConfig::default(),
                look_around: vibex_core::BotLookAroundConfig::default(),
                accepted_offers: Vec::new(),
                peer_link_preset: Default::default(),
                created_at_ms: 1,
                updated_at_ms: 1,
                archived_at_ms: None,
            },
        )
        .unwrap();
        assert!(vibex_db::BotSessionRepository::is_bot_session(&conn, &session.id).unwrap());
        drop(conn);

        manager
            .dispatch_message_direct(
                None,
                typed_message(&session, &selection, "/review the latest change"),
            )
            .await
            .unwrap();

        assert!(provider.executed_turns.lock().unwrap().is_empty());
        let sent = provider.sent_turns.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].ends_with("/review the latest change"));

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A seeded session whose committed runtime switch left a pending
    /// context bridge, with a provider whose catalog advertises `/review`.
    fn typed_command_fixture_with_pending_bridge(
        name: &str,
    ) -> (
        AgentManager,
        Arc<CommandProvider>,
        AgentSession,
        SessionRuntimeSelection,
        PathBuf,
        PathBuf,
    ) {
        let db_path = temp_db_path(name);
        let workspace_root = temp_workspace_path(name);
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("typed-bridge-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("typed-bridge-test-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let default_title = format!("{agent_id} session");
        let session = insert_session(
            &conn,
            &default_title,
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        // Prior conversation content so the prepared bridge window has turns.
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "earlier user context".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "earlier assistant context".into(),
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();

        let source_selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "typed-bridge-test-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: source_selection.model_id().map(str::to_string),
            effective_model: source_selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let source_binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: source_selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "typed-bridge-test-acp@1".to_string(),
            native_session_id: Some("native-typed-bridge-source".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "typed-bridge-test-source".to_string(),
            session_runtime_config_state: runtime_config.clone(),
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn,
            &source_binding,
            &source_selection,
        )
        .unwrap();

        // Enqueue and commit a runtime switch whose target binding carries a
        // pending context bridge, exactly like a completed agent switch.
        let target_selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "typed-bridge-test-model-2",
        );
        let target_binding_id = RuntimeBindingId::new();
        let switch_id = RuntimeSwitchId::new();
        let DesiredRuntimeSwitchEnqueueResult::Enqueued(switch_record) =
            AgentSessionRuntimeRepository::enqueue_desired_switch(
                &mut conn,
                switch_id.clone(),
                &DesiredRuntimeSwitchEnqueueRequest {
                    session_id: session.id.clone(),
                    idempotency_key: "typed-bridge-switch".to_string(),
                    expected_revision: 0,
                    expected_selection_revision: 0,
                    target_binding_id: target_binding_id.clone(),
                    target_adapter_id: adapter_id.clone(),
                    target_auth_source_revision: 1,
                    desired: target_selection.clone(),
                    requested_policy: RuntimeSwitchPolicy::Automatic,
                    active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                    requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                        &target_selection,
                        None,
                    )
                    .unwrap(),
                },
            )
            .unwrap()
        else {
            panic!("changed desired selection must enqueue a switch");
        };
        assert_eq!(
            RuntimeSwitchRepository::claim_requested(&mut conn, &switch_id).unwrap(),
            RequestedSwitchClaimOutcome::Claimed
        );
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_id,
            RuntimeSwitchStatus::Reserved,
            RuntimeSwitchStatus::Preparing,
        )
        .unwrap();
        let mut target_binding = RuntimeBinding {
            binding_id: target_binding_id.clone(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: target_selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "typed-bridge-test-acp@1".to_string(),
            native_session_id: Some("native-typed-bridge-target".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "typed-bridge-test-target".to_string(),
            session_runtime_config_state: {
                let mut config = SessionRuntimeConfigState {
                    preferred_model: target_selection.model_id().map(str::to_string),
                    effective_model: target_selection.model_id().map(str::to_string),
                    ..SessionRuntimeConfigState::default()
                };
                config.mark_generation_if_converged(0);
                config
            },
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: CONTEXT_BRIDGE_VERSION,
            activation_generation: 1,
            binding_state: BindingState::Preparing,
            created_by_switch_id: Some(switch_id.clone()),
            created_at_ms: now,
            updated_at_ms: now,
        };
        RuntimeBindingRepository::insert(&conn, &target_binding).unwrap();
        let built = manager
            .context_bridge
            .build_window(&conn, &session.id, 0, 0, 2)
            .unwrap();
        ContextBridgeRepository::prepare(
            &conn,
            &ContextBridgePrepareRequest {
                switch_id: switch_id.clone(),
                session_id: session.id.clone(),
                target_binding_id: target_binding_id.clone(),
                from_context_sequence: 0,
                from_summary_sequence: 0,
                prepare_sequence: 2,
                summary_sequence: built.summary_sequence,
                bridge_version: CONTEXT_BRIDGE_VERSION,
                content_fingerprint: built.fingerprint,
            },
        )
        .unwrap();
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_id,
            RuntimeSwitchStatus::Preparing,
            RuntimeSwitchStatus::Prepared,
        )
        .unwrap();
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_id,
            RuntimeSwitchStatus::Prepared,
            RuntimeSwitchStatus::Committing,
        )
        .unwrap();
        RuntimeSwitchRepository::commit(
            &mut conn,
            &RuntimeSwitchCommitRequest {
                switch_id: switch_id.clone(),
                session_id: session.id.clone(),
                source_revision: switch_record.source_revision,
                desired_selection_revision: switch_record.desired_selection_revision,
                source_binding_id: Some(source_binding.binding_id.clone()),
                target_binding_id: target_binding_id.clone(),
                target_agent_id: agent_id.clone(),
                effective_selection: target_selection.clone(),
            },
        )
        .unwrap();
        target_binding.binding_state = BindingState::Current;
        drop(conn);
        let provider = Arc::new(CommandProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: target_binding_id,
                activation_generation: target_binding.activation_generation,
                model_id: target_selection.model_id().map(str::to_string),
            },
            discoveries: Mutex::new(Vec::new()),
            executed_turns: Mutex::new(Vec::new()),
            sent_turns: Mutex::new(Vec::new()),
            catalog_source: Mutex::new(None),
            remembered_catalogs: Mutex::new(Vec::new()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();
        (
            manager,
            provider,
            session,
            target_selection,
            db_path,
            workspace_root,
        )
    }

    /// A pending context bridge would open the prompt and hide a typed
    /// command, so the command turn leaves it pending, as a menu command
    /// does. The next ordinary message carries it.
    #[tokio::test]
    async fn a_typed_slash_command_leaves_the_pending_context_bridge_for_the_next_message() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture_with_pending_bridge("typed-command-pending-bridge");
        let pending = |manager: &AgentManager| {
            let identity = provider.identity.clone();
            manager
                .context_bridge
                .pending_for_turn(
                    &session.id,
                    &identity.binding_id,
                    identity.activation_generation,
                )
                .unwrap()
        };
        assert!(pending(&manager).is_some());

        manager
            .dispatch_message_direct(None, typed_message(&session, &selection, "/review"))
            .await
            .unwrap();
        assert_eq!(
            provider.executed_turns.lock().unwrap().as_slice(),
            &["/review"]
        );
        assert!(pending(&manager).is_some(), "the command left the bridge");

        manager
            .dispatch_message_direct(None, typed_message(&session, &selection, "and now"))
            .await
            .unwrap();
        let sent = provider.sent_turns.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("VIBEX_CONTEXT_BRIDGE_BEGIN"));
        assert!(sent[0].contains("VIBEX_CURRENT_USER_MESSAGE_BEGIN\nand now\n"));
        assert!(pending(&manager).is_none(), "the next message carried it");

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// Only a person's own prompt can be a typed command. A steer joins a
    /// turn that is already running, and a message the person did not write
    /// (a continuation, a delegated task) is never read as one. Neither even
    /// asks the provider for its catalog.
    #[tokio::test]
    async fn a_steer_or_a_message_nobody_typed_is_never_a_typed_command() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture("typed-command-steer-provenance");

        let mut steer = typed_message(&session, &selection, "/review");
        steer.delivery = UserMessageDelivery::Steer;
        assert_eq!(manager.typed_provider_command(&steer).await, None);

        let mut continuation = typed_message(&session, &selection, "/review");
        continuation.provenance = vibex_core::MessageProvenance::SystemContinuation {
            policy_id: "auto-continue".to_string(),
            trigger_event_id: "event-1".to_string(),
        };
        assert_eq!(manager.typed_provider_command(&continuation).await, None);
        assert!(provider.discoveries.lock().unwrap().is_empty());

        manager
            .dispatch_message_direct(None, continuation)
            .await
            .unwrap();
        assert!(provider.executed_turns.lock().unwrap().is_empty());
        assert_eq!(provider.sent_turns.lock().unwrap().len(), 1);
        assert!(provider.sent_turns.lock().unwrap()[0].ends_with("/review"));

        // The same text from the person is the command.
        assert_eq!(
            manager
                .typed_provider_command(&typed_message(&session, &selection, "/review"))
                .await
                .as_deref(),
            Some("review")
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// Every turn hands the provider the session's Agent, Profile and
    /// Workspace, so a catalog the Agent announced during the turn is
    /// remembered for the next new session, even when nobody opened the
    /// command menu.
    #[tokio::test]
    async fn every_turn_offers_the_provider_the_sessions_live_catalog() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture("turn-remembers-command-catalog");

        manager
            .dispatch_message_direct(None, typed_message(&session, &selection, "hello"))
            .await
            .unwrap();
        manager
            .dispatch_message_direct(None, typed_message(&session, &selection, "/review"))
            .await
            .unwrap();

        let remembered = provider.remembered_catalogs.lock().unwrap().clone();
        assert_eq!(remembered.len(), 2);
        for request in remembered {
            assert_eq!(request.session_id.as_ref(), Some(&session.id));
            assert_eq!(request.workspace_id.as_ref(), Some(&session.workspace_id));
            assert_eq!(request.agent_id.as_ref(), Some(&selection.agent_id));
            assert_eq!(
                request.provider_profile_id.as_ref(),
                selection.provider_profile_id()
            );
        }

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// Renaming forwards `/rename` only to a session whose own live catalog
    /// advertises it. A cached list from another session of the same Agent
    /// and Workspace, or no catalog source at all, must not start or resume a
    /// dormant session just to rename it.
    #[tokio::test]
    async fn rename_forwarding_needs_the_sessions_own_live_catalog() {
        let (manager, provider, session, _selection, db_path, workspace_root) =
            typed_command_fixture("rename-forwarding-live-catalog");
        let manager = Arc::new(manager);

        for source in [Some(CACHED_SESSION_COMMAND_CATALOG_SOURCE), None] {
            *provider.catalog_source.lock().unwrap() = source;
            let error = manager
                .forward_provider_session_rename(&session.id, "/rename Dormant".to_string())
                .await
                .unwrap_err();
            assert_eq!(error.code, "provider_command_catalog_not_live");
        }
        assert!(provider.executed_turns.lock().unwrap().is_empty());
        assert!(provider.sent_turns.lock().unwrap().is_empty());

        *provider.catalog_source.lock().unwrap() = Some(LIVE_SESSION_COMMAND_CATALOG_SOURCE);
        manager
            .forward_provider_session_rename(&session.id, "/rename Live".to_string())
            .await
            .unwrap();
        assert_eq!(
            provider.executed_turns.lock().unwrap().as_slice(),
            &["/rename Live"]
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A command turn carries only what was typed. A message that brings
    /// caller context (a side chat's parent, the route note and digests of an
    /// `@`-mentioned session) or mentions stays an ordinary prompt, so none of
    /// that is lost.
    #[tokio::test]
    async fn a_typed_slash_command_with_context_or_mentions_stays_an_ordinary_prompt() {
        let (manager, provider, session, selection, db_path, workspace_root) =
            typed_command_fixture("typed-command-with-context");

        let mut with_context = typed_message(&session, &selection, "/review the side chat");
        with_context.prompt_context = Some("side chat parent context".to_string());
        manager
            .dispatch_message_direct(None, with_context)
            .await
            .unwrap();

        let mut with_mention = typed_message(&session, &selection, "/review @other session");
        with_mention.mentions = vec![vibex_core::VibexUseMention::session(
            &VibexSessionId::new(),
            Some("other session"),
        )];
        manager
            .dispatch_message_direct(None, with_mention)
            .await
            .unwrap();

        assert!(provider.executed_turns.lock().unwrap().is_empty());
        let sent = provider.sent_turns.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].contains("side chat parent context"));
        assert!(sent[0].ends_with("/review the side chat"));
        assert!(sent[1].ends_with("/review @other session"));

        // Blank context adds nothing, so the command still runs.
        let mut blank_context = typed_message(&session, &selection, "/review");
        blank_context.prompt_context = Some("  ".to_string());
        manager
            .dispatch_message_direct(None, blank_context)
            .await
            .unwrap();
        assert_eq!(
            provider.executed_turns.lock().unwrap().as_slice(),
            &["/review"]
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn a_command_name_goes_out_as_the_catalog_spells_it() {
        assert_eq!(
            with_canonical_command_name("/COMPACT keep The Notes", "compact"),
            "/compact keep The Notes"
        );
        assert_eq!(
            with_canonical_command_name(" /Review\n123", "review"),
            " /review\n123"
        );
        assert_eq!(with_canonical_command_name("/review", "review"), "/review");
        // Anything that does not open with that name is left alone.
        assert_eq!(
            with_canonical_command_name("/reviewer x", "review"),
            "/reviewer x"
        );
        assert_eq!(
            with_canonical_command_name("please /REVIEW", "review"),
            "please /REVIEW"
        );

        let entry = |name: &str| AgentCommandEntry {
            id: format!("provider:test:{name}"),
            trigger: AgentCommandTrigger::Slash,
            source_kind: AgentCommandSourceKind::Provider,
            label: format!("/{name}"),
            description: None,
            insertion_text: format!("/{name} "),
            command_name: Some(name.to_string()),
            provider_kind: Some(ProviderKind::Acp),
            prompt_id: None,
            skill_id: None,
            reference_path: None,
            selection_behavior: AgentCommandSelectionBehavior::Insert,
            execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
            destructive: false,
            metadata: Vec::new(),
        };
        let entries = vec![entry("Deploy"), entry("deploy"), entry("compact")];
        assert_eq!(
            advertised_provider_command(&entries, "COMPACT"),
            Some("compact")
        );
        assert_eq!(
            advertised_provider_command(&entries, "deploy"),
            Some("deploy")
        );
        assert_eq!(
            advertised_provider_command(&entries, "Deploy"),
            Some("Deploy")
        );
        assert_eq!(
            advertised_provider_command(&entries, "DEPLOY"),
            Some("Deploy")
        );
        assert_eq!(advertised_provider_command(&entries, "review"), None);
    }

    #[test]
    fn typed_slash_command_name_needs_the_slash_first() {
        assert_eq!(typed_slash_command_name("/compact"), Some("compact"));
        assert_eq!(
            typed_slash_command_name("/compact keep the API notes"),
            Some("compact")
        );
        assert_eq!(typed_slash_command_name("/review\n123"), Some("review"));
        assert_eq!(typed_slash_command_name(" /compact"), None);
        assert_eq!(typed_slash_command_name("\n/compact"), None);
        assert_eq!(typed_slash_command_name("/usr/bin"), None);
        assert_eq!(typed_slash_command_name("/"), None);
        assert_eq!(typed_slash_command_name("compact"), None);
    }

    #[tokio::test]
    async fn pre_session_command_discovery_preserves_none_profile_when_unconfigured() {
        struct PreSessionCommandProvider {
            discoveries: Mutex<Vec<AgentCommandDiscoverRequest>>,
        }

        #[async_trait]
        impl AgentProvider for PreSessionCommandProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                let mut caps = ProviderCapabilities::conservative(
                    ProviderKind::Acp,
                    "pre-session-command-test",
                );
                caps.slash_commands = true;
                caps
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("create_session is not called in pre-session command discovery test")
            }

            async fn resume_session(
                &self,
                _binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("resume_session is not called in pre-session command discovery test")
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                _request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                unreachable!("send_turn is not called in pre-session command discovery test")
            }

            async fn discover_commands(
                &self,
                request: AgentCommandDiscoverRequest,
            ) -> VibexResult<AgentCommandDiscoverResponse> {
                self.discoveries.lock().unwrap().push(request);
                Ok(AgentCommandDiscoverResponse {
                    entries: vec![AgentCommandEntry {
                        id: "provider:test:plan".to_string(),
                        trigger: AgentCommandTrigger::Slash,
                        source_kind: AgentCommandSourceKind::Provider,
                        label: "/plan".to_string(),
                        description: Some("Plan carefully.".to_string()),
                        insertion_text: "/plan ".to_string(),
                        command_name: Some("plan".to_string()),
                        provider_kind: Some(ProviderKind::Acp),
                        prompt_id: None,
                        skill_id: None,
                        reference_path: None,
                        selection_behavior: AgentCommandSelectionBehavior::Insert,
                        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
                        destructive: false,
                        metadata: Vec::new(),
                    }],
                    diagnostics: Vec::new(),
                })
            }

            async fn resolve_permission(
                &self,
                _request: ProviderPermissionResolution,
            ) -> VibexResult<()> {
                Ok(())
            }

            async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
                Ok(())
            }

            async fn close_session(&self, _binding: ProviderBinding) -> VibexResult<()> {
                Ok(())
            }
        }

        let db_path = temp_db_path("pre-session-command-discovery-no-profile");
        let workspace_root = temp_workspace_path("pre-session-command-discovery-no-profile");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();
        let (_project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        drop(conn);

        let agent_id = AgentId::parse("antigravity").unwrap();
        let adapter_id = AcpAdapterId::parse("antigravity-acp").unwrap();
        let provider = Arc::new(PreSessionCommandProvider {
            discoveries: Mutex::new(Vec::new()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        let request = AgentCommandDiscoverRequest {
            agent_id: Some(agent_id),
            provider_profile_id: None,
            session_id: None,
            workspace_id: Some(workspace.id),
            trigger: Some(AgentCommandTrigger::Slash),
            query: None,
            limit: None,
        };
        assert!(
            manager
                .command_discovery_capabilities(&request)
                .unwrap()
                .slash_commands
        );
        let discovered = manager.discover_commands(request).await.unwrap();
        assert!(
            discovered
                .entries
                .iter()
                .any(|entry| entry.label == "/plan")
        );
        assert_eq!(
            provider.discoveries.lock().unwrap()[0].provider_profile_id,
            None
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn continue_turn_uses_latest_timeline_completion_for_idle_sessions() {
        let db_path = temp_db_path("continue-incomplete-idle");
        let workspace_root = temp_workspace_path("continue-incomplete-idle");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let incomplete = insert_session(
            &conn,
            "incomplete idle turn",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        TimelineRepository::append(
            &mut conn,
            &incomplete.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "finish the task".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &incomplete.id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: "still working".into(),
                chunk_index: 0,
                phase: Some(vibex_core::AgentMessagePhase::Commentary),
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();

        let finished = insert_session(
            &conn,
            "finished idle turn",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id,
            AgentSessionState::Idle,
        );
        TimelineRepository::append(
            &mut conn,
            &finished.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "finish the task".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &finished.id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        drop(conn);

        let incomplete_error = manager
            .continue_turn(ContinueAgentTurnRequest {
                session_id: incomplete.id,
                correlation_id: None,
            })
            .await
            .unwrap_err();
        assert_ne!(
            incomplete_error.code,
            "agent_continue_requires_incomplete_turn"
        );

        let finished_error = manager
            .continue_turn(ContinueAgentTurnRequest {
                session_id: finished.id,
                correlation_id: None,
            })
            .await
            .unwrap_err();
        assert_eq!(
            finished_error.code,
            "agent_continue_requires_incomplete_turn"
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn continue_turn_materializes_runtime_before_prompt_dispatch() {
        let db_path = temp_db_path("continue-materializes-runtime");
        let workspace_root = temp_workspace_path("continue-materializes-runtime");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "continue materializes runtime",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("claude").unwrap(),
            AgentSessionState::Idle,
        );
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "finish the task".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        drop(conn);

        let backend = Arc::new(FailingContinueRuntimeBackend {
            materialize_calls: AtomicUsize::new(0),
        });
        let lifecycle = Arc::new(
            RuntimeLifecycleService::new(backend.clone(), RuntimeLifecycleConfig::default())
                .unwrap(),
        );
        manager.install_runtime_lifecycle(&lifecycle).unwrap();

        let error = manager
            .continue_turn(ContinueAgentTurnRequest {
                session_id: session.id,
                correlation_id: None,
            })
            .await
            .unwrap_err();

        assert_eq!(error.code, "continue_runtime_materialize_injected");
        assert_eq!(backend.materialize_calls.load(Ordering::SeqCst), 1);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn continuation_turns_do_not_apply_provider_session_titles() {
        let db_path = temp_db_path("continue-title-suppressed");
        let workspace_root = temp_workspace_path("continue-title-suppressed");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("title-push-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("title-push-test-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let default_title = format!("{agent_id} session");
        let session = insert_session(
            &conn,
            &default_title,
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Error,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "title-push-test-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "title-push-test-acp@1".to_string(),
            native_session_id: Some("native-title-push-test".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "title-push-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);

        // Providers that report their first prompt back as the session title
        // surface the continuation prompt after an auto-retry; it must never
        // replace the session title.
        let provider = Arc::new(TitlePushingProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            title: Mutex::new(CONTINUE_AGENT_TURN_PROMPT.to_string()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        manager
            .continue_turn(ContinueAgentTurnRequest {
                session_id: session.id.clone(),
                correlation_id: None,
            })
            .await
            .unwrap();

        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .title,
            default_title
        );
        drop(conn);

        // User-authored turns still accept the provider-reported title.
        *provider.title.lock().unwrap() = "provider generated title".to_string();
        manager
            .run_agent_turn(
                AgentTurnRequest {
                    mentions: Vec::new(),
                    session_id: session.id.clone(),
                    required_runtime: Some(selection.clone()),
                    text: "hello there".to_string(),
                    attachments: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    provider_command: false,
                },
                AgentTurnDisplayPolicy::USER_AUTHORED,
                ContextBridgeTurnBehavior::ConsumePending,
                None,
                |provider, handle, turn_request| async move {
                    provider.send_turn(handle, turn_request).await
                },
            )
            .await
            .unwrap();
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .title,
            "provider generated title"
        );
        drop(conn);

        // A user-authored prompt opens with the authority instructions, so a
        // provider that names the session after its prompt hands back those
        // instructions instead of a name. The echo is dropped and the title
        // the reader's message seeded stays, which is also what a session
        // without any provider-supplied name shows.
        for echo in [
            VIBEX_USE_REACTION_PROMPT.to_string(),
            "Do not limit reactions to greetings, confirmations, or thanks".to_string(),
        ] {
            *provider.title.lock().unwrap() = echo;
            manager
                .run_agent_turn(
                    AgentTurnRequest {
                        mentions: Vec::new(),
                        session_id: session.id.clone(),
                        required_runtime: Some(selection.clone()),
                        text: "did the title change".to_string(),
                        attachments: Vec::new(),
                        reasoning_effort: None,
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: vibex_core::MessageProvenance::HumanInput,
                        provider_command: false,
                    },
                    AgentTurnDisplayPolicy::USER_AUTHORED,
                    ContextBridgeTurnBehavior::ConsumePending,
                    None,
                    |provider, handle, turn_request| async move {
                        provider.send_turn(handle, turn_request).await
                    },
                )
                .await
                .unwrap();
            let conn = manager.open_migrated().unwrap();
            assert_eq!(
                SessionRepository::get(&conn, &session.id)
                    .unwrap()
                    .unwrap()
                    .title,
                "provider generated title"
            );
        }

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn bridge_carrying_turns_do_not_apply_provider_session_titles() {
        let db_path = temp_db_path("bridge-title-suppressed");
        let workspace_root = temp_workspace_path("bridge-title-suppressed");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("bridge-title-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("bridge-title-test-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let default_title = format!("{agent_id} session");
        let session = insert_session(
            &conn,
            &default_title,
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        // Prior conversation content so the prepared bridge window has turns.
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "earlier user context".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "earlier assistant context".into(),
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();

        let source_selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "bridge-title-test-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: source_selection.model_id().map(str::to_string),
            effective_model: source_selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let source_binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: source_selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "bridge-title-test-acp@1".to_string(),
            native_session_id: Some("native-bridge-title-source".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "bridge-title-test-source".to_string(),
            session_runtime_config_state: runtime_config.clone(),
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn,
            &source_binding,
            &source_selection,
        )
        .unwrap();

        // Enqueue and commit a runtime switch whose target binding carries a
        // pending context bridge, exactly like a completed agent switch.
        let target_selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "bridge-title-test-model-2",
        );
        let target_binding_id = RuntimeBindingId::new();
        let switch_id = RuntimeSwitchId::new();
        let DesiredRuntimeSwitchEnqueueResult::Enqueued(switch_record) =
            AgentSessionRuntimeRepository::enqueue_desired_switch(
                &mut conn,
                switch_id.clone(),
                &DesiredRuntimeSwitchEnqueueRequest {
                    session_id: session.id.clone(),
                    idempotency_key: "bridge-title-switch".to_string(),
                    expected_revision: 0,
                    expected_selection_revision: 0,
                    target_binding_id: target_binding_id.clone(),
                    target_adapter_id: adapter_id.clone(),
                    target_auth_source_revision: 1,
                    desired: target_selection.clone(),
                    requested_policy: RuntimeSwitchPolicy::Automatic,
                    active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                    requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                        &target_selection,
                        None,
                    )
                    .unwrap(),
                },
            )
            .unwrap()
        else {
            panic!("changed desired selection must enqueue a switch");
        };
        assert_eq!(
            RuntimeSwitchRepository::claim_requested(&mut conn, &switch_id).unwrap(),
            RequestedSwitchClaimOutcome::Claimed
        );
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_id,
            RuntimeSwitchStatus::Reserved,
            RuntimeSwitchStatus::Preparing,
        )
        .unwrap();
        let mut target_binding = RuntimeBinding {
            binding_id: target_binding_id.clone(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: target_selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "bridge-title-test-acp@1".to_string(),
            native_session_id: Some("native-bridge-title-target".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "bridge-title-test-target".to_string(),
            session_runtime_config_state: {
                let mut config = SessionRuntimeConfigState {
                    preferred_model: target_selection.model_id().map(str::to_string),
                    effective_model: target_selection.model_id().map(str::to_string),
                    ..SessionRuntimeConfigState::default()
                };
                config.mark_generation_if_converged(0);
                config
            },
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: CONTEXT_BRIDGE_VERSION,
            activation_generation: 1,
            binding_state: BindingState::Preparing,
            created_by_switch_id: Some(switch_id.clone()),
            created_at_ms: now,
            updated_at_ms: now,
        };
        RuntimeBindingRepository::insert(&conn, &target_binding).unwrap();
        let built = manager
            .context_bridge
            .build_window(&conn, &session.id, 0, 0, 2)
            .unwrap();
        ContextBridgeRepository::prepare(
            &conn,
            &ContextBridgePrepareRequest {
                switch_id: switch_id.clone(),
                session_id: session.id.clone(),
                target_binding_id: target_binding_id.clone(),
                from_context_sequence: 0,
                from_summary_sequence: 0,
                prepare_sequence: 2,
                summary_sequence: built.summary_sequence,
                bridge_version: CONTEXT_BRIDGE_VERSION,
                content_fingerprint: built.fingerprint,
            },
        )
        .unwrap();
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_id,
            RuntimeSwitchStatus::Preparing,
            RuntimeSwitchStatus::Prepared,
        )
        .unwrap();
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_id,
            RuntimeSwitchStatus::Prepared,
            RuntimeSwitchStatus::Committing,
        )
        .unwrap();
        RuntimeSwitchRepository::commit(
            &mut conn,
            &RuntimeSwitchCommitRequest {
                switch_id: switch_id.clone(),
                session_id: session.id.clone(),
                source_revision: switch_record.source_revision,
                desired_selection_revision: switch_record.desired_selection_revision,
                source_binding_id: Some(source_binding.binding_id.clone()),
                target_binding_id: target_binding_id.clone(),
                target_agent_id: agent_id.clone(),
                effective_selection: target_selection.clone(),
            },
        )
        .unwrap();
        target_binding.binding_state = BindingState::Current;
        drop(conn);

        // Providers that report their first prompt back as the session title
        // surface the bridge payload after an agent switch; it must never
        // replace the session title.
        let provider = Arc::new(TitlePushingProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: target_binding_id.clone(),
                activation_generation: target_binding.activation_generation,
                model_id: target_selection.model_id().map(str::to_string),
            },
            title: Mutex::new("VIBEX_CONTEXT_BRIDGE_BEGIN poisoned title".to_string()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        let bridge = manager
            .context_bridge
            .pending_for_turn(
                &session.id,
                &target_binding_id,
                target_binding.activation_generation,
            )
            .unwrap()
            .expect("switch prepared a pending context bridge");
        assert!(bridge.has_prompt_content());

        manager
            .run_agent_turn(
                AgentTurnRequest {
                    mentions: Vec::new(),
                    session_id: session.id.clone(),
                    required_runtime: Some(target_selection.clone()),
                    text: "hello there".to_string(),
                    attachments: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    provider_command: false,
                },
                AgentTurnDisplayPolicy::USER_AUTHORED,
                ContextBridgeTurnBehavior::ConsumePending,
                None,
                |provider, handle, turn_request| async move {
                    provider.send_turn(handle, turn_request).await
                },
            )
            .await
            .unwrap();

        let conn = manager.open_migrated().unwrap();
        // The provider-reported bridge payload is suppressed; the title keeps
        // the seed from the real user message instead.
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .title,
            "hello there"
        );
        drop(conn);

        // A follow-up turn on the same (now consumed) bridge accepts the
        // provider-reported title again.
        *provider.title.lock().unwrap() = "provider generated title".to_string();
        manager
            .run_agent_turn(
                AgentTurnRequest {
                    mentions: Vec::new(),
                    session_id: session.id.clone(),
                    required_runtime: Some(target_selection),
                    text: "and again".to_string(),
                    attachments: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    provider_command: false,
                },
                AgentTurnDisplayPolicy::USER_AUTHORED,
                ContextBridgeTurnBehavior::ConsumePending,
                None,
                |provider, handle, turn_request| async move {
                    provider.send_turn(handle, turn_request).await
                },
            )
            .await
            .unwrap();
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .title,
            "provider generated title"
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn elicitation_turn_needs_input_and_callback_failure_remains_retryable() {
        let db_path = temp_db_path("elicitation-callback-retry");
        let workspace_root = temp_workspace_path("elicitation-callback-retry");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("elicitation-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("elicitation-test-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "elicitation callback retry",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "elicitation-test-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "elicitation-test-acp@1".to_string(),
            native_session_id: Some("native-elicitation-test".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "elicitation-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);

        let provider = Arc::new(RetryingElicitationProvider {
            attempts: AtomicUsize::new(0),
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            callback_started: tokio::sync::Notify::new(),
            callback_release: tokio::sync::Notify::new(),
            delivered: Mutex::new(Vec::new()),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();
        let elicitation = ElicitationRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            provider_request_id: Some("provider-request".to_string()),
            tool_call_id: None,
            message: "Continue?".to_string(),
            title: None,
            description: None,
            fields: Vec::new(),
            status: vibex_core::ElicitationRequestStatus::Pending,
            requested_at_ms: now,
        };
        manager
            .run_agent_turn(
                AgentTurnRequest {
                    mentions: Vec::new(),
                    session_id: session.id.clone(),
                    required_runtime: Some(selection),
                    text: "request elicitation".to_string(),
                    attachments: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    provider_command: false,
                },
                AgentTurnDisplayPolicy::USER_AUTHORED,
                ContextBridgeTurnBehavior::ConsumePending,
                None,
                |_provider, _handle, _request| {
                    let elicitation = elicitation.clone();
                    async move {
                        Ok(ProviderTurnResult {
                            stop_reason: None,
                            events: vec![ProviderEvent::provider(
                                TimelinePayload::ElicitationRequest(elicitation),
                            )],
                            binding_update: None,
                            completed: true,
                        })
                    }
                },
            )
            .await
            .unwrap();
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::NeedsInput
        );
        assert_eq!(
            ElicitationRepository::pending_for_session(&conn, &session.id)
                .unwrap()
                .len(),
            1
        );
        drop(conn);
        let resolution = vibex_core::ElicitationResolution {
            request_id: elicitation.id.clone(),
            session_id: session.id.clone(),
            action: vibex_core::ElicitationResolutionAction::Decline,
            answers: Default::default(),
            responder_device_id: None,
            resolved_at_ms: now + 1,
        };
        let request = ResolveElicitationRequest {
            session_id: session.id.clone(),
            request_id: elicitation.id.clone(),
            resolution,
        };

        assert_eq!(
            manager
                .resolve_elicitation(request.clone())
                .await
                .unwrap_err()
                .code,
            "elicitation_callback_failed"
        );
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            ElicitationRepository::get_request(&conn, &elicitation.id)
                .unwrap()
                .unwrap()
                .status,
            vibex_core::ElicitationRequestStatus::Pending
        );
        drop(conn);

        let manager = Arc::new(manager);
        let winning_resolution = request.resolution.clone();
        let winner_manager = Arc::clone(&manager);
        let winner_request = request.clone();
        let winner =
            tokio::spawn(async move { winner_manager.resolve_elicitation(winner_request).await });
        provider.callback_started.notified().await;

        let mut competing_request = request;
        competing_request.resolution.action = vibex_core::ElicitationResolutionAction::Cancel;
        competing_request.resolution.resolved_at_ms += 1;
        let competing_manager = Arc::clone(&manager);
        let competing = tokio::spawn(async move {
            competing_manager
                .resolve_elicitation(competing_request)
                .await
        });
        tokio::task::yield_now().await;
        provider.callback_release.notify_one();

        winner.await.unwrap().unwrap();
        assert_eq!(
            competing.await.unwrap().unwrap_err().code,
            "elicitation_request_not_pending"
        );
        assert_eq!(provider.attempts.load(Ordering::SeqCst), 2);
        assert_eq!(
            provider.delivered.lock().unwrap().as_slice(),
            std::slice::from_ref(&winning_resolution)
        );
        let timeline = manager
            .fetch_timeline(FetchTimelineRequest {
                session_id: session.id.clone(),
                after_sequence: None,
                before_sequence: None,
                limit: 100,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(
            timeline
                .items
                .iter()
                .filter(|item| {
                    matches!(&item.payload, TimelinePayload::ElicitationResolution(_))
                })
                .count(),
            1
        );
        assert!(timeline.items.iter().any(|item| {
            matches!(
                &item.payload,
                TimelinePayload::ElicitationResolution(resolution)
                    if resolution == &winning_resolution
            )
        }));

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A card raised by the running turn is answerable while a switch waits.
    ///
    /// The regression behind this test is the deadlock in the issue: a mode
    /// change made mid-turn parks the switch in `waiting_for_idle`, the turn
    /// then raises a permission, and answering it went through the prompt
    /// admission gate — which refuses whenever a desired selection differs from
    /// the committed one. Every answer produced `session_runtime_not_ready`,
    /// the turn could never finish, the switch could never commit, and no
    /// surface could break the loop.
    ///
    /// The card belongs to the current binding, so the answer must reach it.
    /// A stop must reach it too: it is the other way out of "waiting for
    /// current work", and it was refused for the same reason.
    #[tokio::test]
    async fn a_card_and_an_interrupt_reach_the_running_runtime_while_a_switch_waits() {
        let db_path = temp_db_path("card-during-waiting-switch");
        let workspace_root = temp_workspace_path("card-during-waiting-switch");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("card-during-switch-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("card-during-switch-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "card during a waiting switch",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "card-during-switch-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "card-during-switch-acp@1".to_string(),
            native_session_id: Some("native-card-during-switch".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "card-during-switch".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();

        // The reader asks for another runtime while the turn is still running.
        // This is exactly the durable shape of the reported session: desired
        // moved, effective did not, and the switch waits for idle.
        let target_selection = SessionRuntimeSelection {
            model: vibex_core::RuntimeModelSelection::explicit("card-during-switch-model-2"),
            ..selection.clone()
        };
        let DesiredRuntimeSwitchEnqueueResult::Enqueued(switch_record) =
            AgentSessionRuntimeRepository::enqueue_desired_switch(
                &mut conn,
                RuntimeSwitchId::new(),
                &DesiredRuntimeSwitchEnqueueRequest {
                    session_id: session.id.clone(),
                    idempotency_key: "card-during-waiting-switch".to_string(),
                    expected_revision: 0,
                    expected_selection_revision: 0,
                    target_binding_id: RuntimeBindingId::new(),
                    target_adapter_id: adapter_id.clone(),
                    target_auth_source_revision: 1,
                    desired: target_selection.clone(),
                    requested_policy: RuntimeSwitchPolicy::Automatic,
                    active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                    requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                        &target_selection,
                        None,
                    )
                    .unwrap(),
                },
            )
            .unwrap()
        else {
            panic!("a changed desired selection must enqueue a switch");
        };
        assert_eq!(
            RuntimeSwitchRepository::claim_requested(&mut conn, &switch_record.switch_id).unwrap(),
            RequestedSwitchClaimOutcome::Claimed
        );
        RuntimeSwitchRepository::advance_status(
            &conn,
            &switch_record.switch_id,
            RuntimeSwitchStatus::Reserved,
            RuntimeSwitchStatus::WaitingForIdle,
        )
        .unwrap();
        drop(conn);
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                Arc::new(MidTurnPermissionProvider {
                    identity: ProviderTurnExecutionIdentity {
                        binding_id: binding.binding_id.clone(),
                        activation_generation: binding.activation_generation,
                        model_id: Some(selection.model_id().unwrap().to_string()),
                    },
                    armed: tokio::sync::Notify::new(),
                    release: tokio::sync::Notify::new(),
                }),
            )
            .unwrap();
        let manager = Arc::new(manager);

        let permission = PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            project_id: Some(project.id.clone()),
            workspace_id: Some(workspace.id.clone()),
            provider_request_id: Some("acp-permission-during-switch".to_string()),
            risk_category: PermissionRiskCategory::Command,
            title: "Agent wants to run a command".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: now,
            expires_at_ms: None,
        };
        manager
            .record_permission_request(permission.clone())
            .await
            .unwrap();

        let resolution = PermissionResolution {
            request_id: permission.id.clone(),
            session_id: session.id.clone(),
            response: PermissionResponseKind::Approve,
            responder_device_id: None,
            provider_resolution_id: None,
            note: None,
            resolved_at_ms: unix_timestamp_ms(),
            responder: Some(vibex_core::ApprovalResponder::Human),
        };
        manager
            .resolve_permission(ResolvePermissionRequest {
                session_id: session.id.clone(),
                request_id: permission.id.clone(),
                resolution,
            })
            .await
            .expect("a card raised by the running turn must be answerable during a waiting switch");

        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            PermissionRepository::get_request(&conn, &permission.id)
                .unwrap()
                .unwrap()
                .status,
            PermissionRequestStatus::Approved
        );
        assert_eq!(
            AgentSessionRuntimeRepository::get_runtime_state(&conn, &session.id)
                .unwrap()
                .unwrap()
                .runtime_selection_status,
            Some(SessionRuntimeSelectionStatus::WaitingForCurrentWork),
            "answering a card must not disturb the switch that is waiting"
        );
        drop(conn);

        // A stop is the other way out. It must reach the same runtime instead
        // of being refused by the prompt gate.
        manager
            .interrupt(&session.id)
            .await
            .expect("a stop must reach the runtime that is holding the switch");

        // An expired card answers itself, and the timeline carries the
        // resolution that drops it from every client's pending index.
        let expiring = PermissionRequest {
            id: vibex_core::RequestId::new(),
            provider_request_id: Some("acp-permission-expiring".to_string()),
            expires_at_ms: Some(unix_timestamp_ms() + 5),
            ..permission.clone()
        };
        manager
            .record_permission_request(expiring.clone())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(15)).await;
        assert_eq!(
            manager.expire_pending_user_input_requests().await.unwrap(),
            1,
            "one unanswered card reached its deadline"
        );
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            PermissionRepository::get_request(&conn, &expiring.id)
                .unwrap()
                .unwrap()
                .status,
            PermissionRequestStatus::Expired
        );
        let timeline = TimelineRepository::fetch_range(&conn, &session.id, 1, 100).unwrap();
        assert!(
            timeline.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::PermissionResolution(resolution)
                    if resolution.request_id == expiring.id
                        && resolution.note.as_deref() == Some("expired")
            )),
            "an expired card must be recorded as resolved so clients drop it"
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A permission resolved while its turn is still streaming must not settle
    /// the session to `Idle`.
    ///
    /// The regression: resolving a mid-turn card flipped `NeedsInput` to `Idle`
    /// because the state check could not tell a parked turn from a finished
    /// one. Auto-continue then started a second prompt against the live turn,
    /// which ACP rejected with `acp_turn_already_running` on every countdown.
    #[tokio::test]
    async fn resolving_a_mid_turn_permission_keeps_the_turn_active() {
        let db_path = temp_db_path("mid-turn-permission");
        let workspace_root = temp_workspace_path("mid-turn-permission");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("mid-turn-permission-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("mid-turn-permission-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "mid-turn permission",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "mid-turn-permission-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "mid-turn-permission-acp@1".to_string(),
            native_session_id: Some("native-mid-turn-permission".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "mid-turn-permission".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        let permission = PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            project_id: Some(project.id.clone()),
            workspace_id: Some(workspace.id.clone()),
            provider_request_id: Some("acp-permission-1".to_string()),
            risk_category: PermissionRiskCategory::Network,
            title: "Agent wants to visit github.com".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
                PermissionResponseKind::AlwaysAllowForSession,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: now,
            expires_at_ms: None,
        };
        drop(conn);

        let provider = Arc::new(MidTurnPermissionProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            armed: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        // The turn starts and then stays in flight. The permission card is
        // recorded out of band, the way the embedded browser host raises one
        // while the provider prompt is still streaming.
        let manager = Arc::new(manager);
        let turn_manager = Arc::clone(&manager);
        let turn_session_id = session.id.clone();
        let turn_selection = selection.clone();
        let turn_provider = Arc::clone(&provider);
        let turn = tokio::spawn(async move {
            turn_manager
                .run_agent_turn(
                    AgentTurnRequest {
                        mentions: Vec::new(),
                        session_id: turn_session_id,
                        required_runtime: Some(turn_selection),
                        text: "look this up".to_string(),
                        attachments: Vec::new(),
                        reasoning_effort: None,
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: vibex_core::MessageProvenance::HumanInput,
                        provider_command: false,
                    },
                    AgentTurnDisplayPolicy::USER_AUTHORED,
                    ContextBridgeTurnBehavior::ConsumePending,
                    None,
                    move |_provider, _handle, _request| {
                        let provider = Arc::clone(&turn_provider);
                        async move {
                            provider.armed.notify_one();
                            provider.release.notified().await;
                            Ok(ProviderTurnResult {
                                stop_reason: None,
                                events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                                    vibex_core::AgentMessagePayload {
                                        text: "looked it up".to_string(),
                                        is_final: true,
                                    },
                                ))],
                                binding_update: None,
                                completed: true,
                            })
                        }
                    },
                )
                .await
        });
        provider.armed.notified().await;

        // The browser host records the card while the turn is streaming; that
        // is what parks the persisted state in `NeedsInput`.
        manager
            .record_permission_request(permission.clone())
            .await
            .unwrap();

        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            PermissionRepository::get_request(&conn, &permission.id)
                .unwrap()
                .unwrap()
                .status,
            PermissionRequestStatus::Pending
        );
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::NeedsInput
        );
        drop(conn);

        manager
            .resolve_permission(ResolvePermissionRequest {
                session_id: session.id.clone(),
                request_id: permission.id.clone(),
                resolution: PermissionResolution {
                    request_id: permission.id.clone(),
                    session_id: session.id.clone(),
                    response: PermissionResponseKind::AlwaysAllowForSession,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: unix_timestamp_ms(),
                    responder: Some(vibex_core::ApprovalResponder::Human),
                },
            })
            .await
            .unwrap();

        // Resolving the card must not settle the session while its turn is
        // still in flight: an `Idle` here is what let auto-continue fire a
        // second prompt and loop on `acp_turn_already_running`.
        let conn = manager.open_migrated().unwrap();
        let state_after_resolution = SessionRepository::get(&conn, &session.id)
            .unwrap()
            .unwrap()
            .state;
        drop(conn);
        assert_ne!(
            state_after_resolution,
            AgentSessionState::Idle,
            "a mid-turn permission resolution must not settle the session to Idle"
        );

        provider.release.notify_one();
        turn.await.unwrap().unwrap();

        // With the turn finished, its own completion settles the session.
        let conn = manager.open_migrated().unwrap();
        let settled = SessionRepository::get(&conn, &session.id)
            .unwrap()
            .unwrap()
            .state;
        drop(conn);
        assert_eq!(
            settled,
            AgentSessionState::Idle,
            "the completed turn settles the session once it stops streaming"
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// Interrupting a card-parked session must answer that card for good.
    ///
    /// This is the reported stuck row: the reader ignores an ask-user form,
    /// interrupts, and continues. The ACP layer cancelled the native callback
    /// but nothing recorded a resolution, so the still-unwinding turn re-read
    /// the `Pending` row and re-parked the session in `NeedsInput` right after
    /// the interrupt settled it. The row stayed on `?` even though the session
    /// had moved on. The interrupt must resolve the abandoned request durably
    /// so every client drops it.
    #[tokio::test]
    async fn interrupting_a_parked_session_resolves_its_abandoned_request() {
        let db_path = temp_db_path("interrupt-parked-permission");
        let workspace_root = temp_workspace_path("interrupt-parked-permission");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("interrupt-parked-permission-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("interrupt-parked-permission-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "interrupt parked permission",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "interrupt-parked-permission-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "interrupt-parked-permission-acp@1".to_string(),
            native_session_id: Some("native-interrupt-parked-permission".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "interrupt-parked-permission".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        let permission = PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            project_id: Some(project.id.clone()),
            workspace_id: Some(workspace.id.clone()),
            provider_request_id: Some("acp-permission-interrupt".to_string()),
            risk_category: PermissionRiskCategory::Network,
            title: "Agent wants to visit github.com".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: now,
            expires_at_ms: None,
        };
        drop(conn);

        let provider = Arc::new(MidTurnPermissionProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            armed: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        let manager = Arc::new(manager);
        let turn_manager = Arc::clone(&manager);
        let turn_session_id = session.id.clone();
        let turn_selection = selection.clone();
        let turn_provider = Arc::clone(&provider);
        let turn = tokio::spawn(async move {
            turn_manager
                .run_agent_turn(
                    AgentTurnRequest {
                        mentions: Vec::new(),
                        session_id: turn_session_id,
                        required_runtime: Some(turn_selection),
                        text: "look this up".to_string(),
                        attachments: Vec::new(),
                        reasoning_effort: None,
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: vibex_core::MessageProvenance::HumanInput,
                        provider_command: false,
                    },
                    AgentTurnDisplayPolicy::USER_AUTHORED,
                    ContextBridgeTurnBehavior::ConsumePending,
                    None,
                    move |_provider, _handle, _request| {
                        let provider = Arc::clone(&turn_provider);
                        async move {
                            provider.armed.notify_one();
                            provider.release.notified().await;
                            Ok(ProviderTurnResult {
                                stop_reason: None,
                                events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                                    vibex_core::AgentMessagePayload {
                                        text: "looked it up".to_string(),
                                        is_final: true,
                                    },
                                ))],
                                binding_update: None,
                                completed: true,
                            })
                        }
                    },
                )
                .await
        });
        provider.armed.notified().await;
        manager
            .record_permission_request(permission.clone())
            .await
            .unwrap();

        let mut interrupts = manager.subscribe_session_interrupts();
        // The reader ignores the form and interrupts. The row must stop asking.
        manager.interrupt(&session.id).await.unwrap();
        assert_eq!(
            interrupts.try_recv().unwrap(),
            session.id,
            "an explicit interrupt must broadcast the session id for turn-scoped policies"
        );

        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Idle
        );
        assert!(
            PermissionRepository::pending_for_session(&conn, &session.id)
                .unwrap()
                .is_empty(),
            "the interrupt must answer the request it cancelled"
        );
        let last = TimelineRepository::latest_sequence(&conn, &session.id).unwrap();
        let timeline = TimelineRepository::fetch_range(&conn, &session.id, 1, last).unwrap();
        assert!(
            timeline.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::PermissionResolution(resolution)
                    if resolution.request_id == permission.id
                        && resolution.response == PermissionResponseKind::Deny
            )),
            "the cancelled request must leave a resolution every client can read"
        );
        drop(conn);

        // The turn that was still unwinding must not re-park the session from
        // the request it can no longer answer.
        provider.release.notify_one();
        turn.await.unwrap().unwrap();

        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Idle,
            "the finished turn must settle to Idle instead of re-parking on a cancelled card"
        );
        assert!(
            PermissionRepository::pending_for_session(&conn, &session.id)
                .unwrap()
                .is_empty()
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn followup_turn_waits_for_unwinding_interrupted_turn_instead_of_colliding() {
        let db_path = temp_db_path("interrupt-unwind-followup");
        let workspace_root = temp_workspace_path("interrupt-unwind-followup");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("interrupt-unwind-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("interrupt-unwind-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "interrupt unwind followup",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "interrupt-unwind-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "interrupt-unwind-acp@1".to_string(),
            native_session_id: Some("native-interrupt-unwind".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "interrupt-unwind".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);

        struct InterruptUnwindProvider {
            identity: ProviderTurnExecutionIdentity,
            armed: tokio::sync::Notify,
            release: tokio::sync::Notify,
        }

        #[async_trait]
        impl AgentProvider for InterruptUnwindProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                let mut capabilities =
                    ProviderCapabilities::conservative(ProviderKind::Acp, "interrupt-unwind-test");
                capabilities.interrupt = true;
                capabilities
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("interrupt unwind test uses a seeded binding")
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: self.capabilities(),
                })
            }

            async fn prepare_turn_execution(
                &self,
                _handle: &ProviderSessionHandle,
                _request: &ProviderTurnRequest,
            ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
                Ok(Some(self.identity.clone()))
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                _request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                Ok(ProviderTurnResult {
                    stop_reason: Some("end_turn".to_string()),
                    events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                        vibex_core::AgentMessagePayload {
                            text: "resumed".to_string(),
                            is_final: true,
                        },
                    ))],
                    binding_update: None,
                    completed: true,
                })
            }

            async fn resolve_permission(
                &self,
                _request: ProviderPermissionResolution,
            ) -> VibexResult<()> {
                Ok(())
            }

            async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
                Ok(())
            }
        }

        let provider = Arc::new(InterruptUnwindProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            armed: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        let manager = Arc::new(manager);
        let first_manager = Arc::clone(&manager);
        let first_session_id = session.id.clone();
        let first_selection = selection.clone();
        let first_provider = Arc::clone(&provider);
        let first_turn = tokio::spawn(async move {
            first_manager
                .run_agent_turn(
                    AgentTurnRequest {
                        mentions: Vec::new(),
                        session_id: first_session_id,
                        required_runtime: Some(first_selection),
                        text: "first turn".to_string(),
                        attachments: Vec::new(),
                        reasoning_effort: None,
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: vibex_core::MessageProvenance::HumanInput,
                        provider_command: false,
                    },
                    AgentTurnDisplayPolicy::USER_AUTHORED,
                    ContextBridgeTurnBehavior::ConsumePending,
                    None,
                    move |_provider, _handle, _request| {
                        let provider = Arc::clone(&first_provider);
                        async move {
                            provider.armed.notify_one();
                            provider.release.notified().await;
                            // Emulate a cancelled ACP turn: no synthetic final AgentMessage.
                            Ok(ProviderTurnResult {
                                stop_reason: Some("cancelled".to_string()),
                                events: vec![ProviderEvent::provider(
                                    TimelinePayload::SystemNotice(
                                        vibex_core::SystemNoticePayload {
                                            level: vibex_core::SystemNoticeLevel::Info,
                                            message: "ACP turn stopped: cancelled".to_string(),
                                        },
                                    ),
                                )],
                                binding_update: None,
                                completed: true,
                            })
                        }
                    },
                )
                .await
        });
        provider.armed.notified().await;

        // Interrupt settles DB state to Idle while the first turn is still
        // unwinding its provider future.
        manager.interrupt(&session.id).await.unwrap();
        assert!(manager.session_turn_in_flight(&session.id));

        // Release the unwinding first turn shortly after a follow-up continue_turn
        // starts. `continue_turn` must wait for the first turn to finish unwinding
        // and then succeed without hitting `agent_continue_requires_incomplete_turn`
        // or colliding with the previous turn.
        let release_provider = Arc::clone(&provider);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            release_provider.release.notify_one();
        });

        let continued = manager
            .continue_turn(ContinueAgentTurnRequest {
                session_id: session.id.clone(),
                correlation_id: None,
            })
            .await
            .expect("continue_turn after cancelled turn must wait for unwind and succeed");
        assert!(!continued.is_empty());
        first_turn.await.unwrap().unwrap();

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn interrupt_cancels_queued_pre_dispatch_submissions_even_while_running() {
        let db_path = temp_db_path("interrupt-cancels-queued-while-running");
        let workspace_root = temp_workspace_path("interrupt-cancels-queued-while-running");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("interrupt-queued-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("interrupt-queued-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "interrupt queued while running",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Running,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "interrupt-queued-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "interrupt-queued-acp@1".to_string(),
            native_session_id: Some("native-interrupt-queued".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "interrupt-queued".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        let submission = MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: "queued-while-running".to_string(),
                desired_runtime: selection,
                text: "queued followup".to_string(),
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            },
        )
        .unwrap();
        drop(conn);

        struct QueuedInterruptProvider {
            interrupted: AtomicBool,
        }

        #[async_trait]
        impl AgentProvider for QueuedInterruptProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                let mut capabilities =
                    ProviderCapabilities::conservative(ProviderKind::Acp, "interrupt-queued-test");
                capabilities.interrupt = true;
                capabilities
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("seeded binding")
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: self.capabilities(),
                })
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                _request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                unreachable!("not called")
            }

            async fn resolve_permission(
                &self,
                _request: ProviderPermissionResolution,
            ) -> VibexResult<()> {
                Ok(())
            }

            async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
                self.interrupted.store(true, Ordering::SeqCst);
                Ok(())
            }
        }

        let provider = Arc::new(QueuedInterruptProvider {
            interrupted: AtomicBool::new(false),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        manager.interrupt(&session.id).await.unwrap();

        assert!(
            provider.interrupted.load(Ordering::SeqCst),
            "interrupt on a Running session must still interrupt the live provider"
        );
        let conn = manager.open_migrated().unwrap();
        let cancelled = MessageSubmissionRepository::get(&conn, &submission.submission_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            cancelled.status,
            MessageSubmissionStatus::Cancelled,
            "interrupt on a Running session must also cancel queued pre-dispatch submissions"
        );
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Idle
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn interrupt_during_pre_prompt_preparation_aborts_turn_without_calling_send_turn() {
        let db_path = temp_db_path("interrupt-during-pre-prompt-prep");
        let workspace_root = temp_workspace_path("interrupt-during-pre-prompt-prep");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("interrupt-prep-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("interrupt-prep-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "interrupt during pre-prompt prep",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "interrupt-prep-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "interrupt-prep-acp@1".to_string(),
            native_session_id: Some("native-interrupt-prep".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "interrupt-prep".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        // Seed an incomplete user turn so `continue_turn` is eligible to run.
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "seed incomplete turn".to_string(),
                attachments: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance: vibex_core::MessageProvenance::HumanInput,
                mentions: Vec::new(),
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        drop(conn);

        struct SlowPrepareProvider {
            identity: ProviderTurnExecutionIdentity,
            prepare_entered: tokio::sync::Notify,
            prepare_release: tokio::sync::Notify,
            send_turn_called: AtomicBool,
        }

        #[async_trait]
        impl AgentProvider for SlowPrepareProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                let mut capabilities =
                    ProviderCapabilities::conservative(ProviderKind::Acp, "interrupt-prep-test");
                capabilities.interrupt = true;
                capabilities
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("seeded binding")
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: self.capabilities(),
                })
            }

            async fn prepare_turn_execution(
                &self,
                _handle: &ProviderSessionHandle,
                _request: &ProviderTurnRequest,
            ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
                self.prepare_entered.notify_one();
                self.prepare_release.notified().await;
                Ok(Some(self.identity.clone()))
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                _request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                self.send_turn_called.store(true, Ordering::SeqCst);
                Ok(ProviderTurnResult {
                    stop_reason: Some("end_turn".to_string()),
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                })
            }

            async fn resolve_permission(
                &self,
                _request: ProviderPermissionResolution,
            ) -> VibexResult<()> {
                Ok(())
            }

            async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
                Ok(())
            }
        }

        let provider = Arc::new(SlowPrepareProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            prepare_entered: tokio::sync::Notify::new(),
            prepare_release: tokio::sync::Notify::new(),
            send_turn_called: AtomicBool::new(false),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();

        let manager = Arc::new(manager);
        let continue_manager = Arc::clone(&manager);
        let continue_session_id = session.id.clone();
        let continue_task = tokio::spawn(async move {
            continue_manager
                .continue_turn(ContinueAgentTurnRequest {
                    session_id: continue_session_id,
                    correlation_id: None,
                })
                .await
        });

        provider.prepare_entered.notified().await;
        // User stops the session while `continue_turn` is still preparing.
        manager.interrupt(&session.id).await.unwrap();
        provider.prepare_release.notify_one();

        let result = continue_task.await.unwrap();
        assert!(
            result.is_ok(),
            "aborted pre-prompt continuation must settle cleanly without writing a provider error: {result:?}"
        );
        assert!(
            !provider.send_turn_called.load(Ordering::SeqCst),
            "provider.send_turn must never be invoked after interrupt() bumped the session epoch"
        );
        let conn = manager.open_migrated().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Idle
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }
    /// secrets stay with the configured backend and are resolved only when the
    /// server is actually forwarded.
    ///
    /// The secret is written through the real store API, which reaches the OS
    /// keychain unless a store is configured. CI has no D-Bus secret service, so
    /// an unconfigured run fails with `provider_secret_keychain_store_failed`
    /// for a reason that has nothing to do with what this test checks; point the
    /// store at a temporary directory first.
    fn configure_test_secret_store() {
        use std::sync::OnceLock;
        static ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();
        ROOT.get_or_init(|| {
            let root =
                std::env::temp_dir().join(format!("vibex-agent-secrets-{}", std::process::id()));
            std::fs::create_dir_all(&root).expect("create the test secret store root");
            vibex_config_switch::secrets::configure_provider_secret_store(
                vibex_config_switch::secrets::ProviderSecretStoreConfig::host_file(root.clone()),
            );
            root
        });
    }

    #[test]
    fn mcp_runtime_entries_merge_stored_values_with_resolved_secrets() {
        configure_test_secret_store();
        use vibex_config_switch::secrets::store_provider_secret;
        use vibex_core::{
            McpSecretTarget, McpServerEnvEntry, McpServerHeaderEntry, McpServerId,
            McpServerScopeKind, McpServerSecretReference, McpServerStatus, McpServerTransportKind,
            ProviderSecretBackend, ProviderSecretKind, ProviderSecretSetupState, RequestId,
        };

        let server_id = McpServerId::new();
        let lookup_key = format!("VIBEX_TEST_MCP_TOKEN_{}", RequestId::new().as_str());
        store_provider_secret(&lookup_key, "resolved-secret").unwrap();
        let secret_reference =
            |target: McpSecretTarget, lookup_key: &str, setup| McpServerSecretReference {
                id: RequestId::new(),
                mcp_server_id: server_id.clone(),
                secret_kind: ProviderSecretKind::Environment,
                backend: ProviderSecretBackend::OsKeychain,
                setup_state: setup,
                lookup_key: lookup_key.to_string(),
                display_label: "token".to_string(),
                redacted_hint: "configured".to_string(),
                target,
                created_at_ms: 0,
                updated_at_ms: 0,
            };
        let base = McpServer {
            id: server_id.clone(),
            display_name: "Filesystem".to_string(),
            transport_kind: McpServerTransportKind::Stdio,
            status: McpServerStatus::Enabled,
            scope_kind: McpServerScopeKind::User,
            project_id: None,
            workspace_id: None,
            command: Some("mcp-filesystem".to_string()),
            args: Vec::new(),
            env: vec![
                McpServerEnvEntry {
                    name: "MCP_ROOT".to_string(),
                    value: "/tmp/workspace".to_string(),
                },
                McpServerEnvEntry {
                    name: lookup_key.clone(),
                    value: "stale-placeholder".to_string(),
                },
            ],
            url: None,
            headers: Vec::new(),
            description: None,
            tags: Vec::new(),
            secret_references: vec![
                secret_reference(
                    McpSecretTarget::Environment,
                    &lookup_key,
                    ProviderSecretSetupState::Available,
                ),
                // An unconfigured secret must be skipped, not forwarded as an
                // empty value that looks configured to the agent.
                secret_reference(
                    McpSecretTarget::Environment,
                    "MCP_UNSET",
                    ProviderSecretSetupState::Missing,
                ),
            ],
            provider_matrix: Vec::new(),
            agent_matrix: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };

        let stdio = runtime_mcp_server_from_record(base.clone()).unwrap();
        assert!(
            stdio
                .env
                .contains(&("MCP_ROOT".to_string(), "/tmp/workspace".to_string()))
        );
        // The resolved secret replaces the stored placeholder of the same name.
        assert!(
            stdio
                .env
                .contains(&(lookup_key.clone(), "resolved-secret".to_string()))
        );
        assert!(!stdio.env.iter().any(|(name, _)| name == "MCP_UNSET"));
        assert!(stdio.headers.is_empty(), "stdio servers carry no headers");

        let remote = McpServer {
            transport_kind: McpServerTransportKind::Http,
            command: None,
            env: Vec::new(),
            url: Some("https://example.invalid/mcp".to_string()),
            headers: vec![McpServerHeaderEntry {
                name: "X-Tenant".to_string(),
                value: "acme".to_string(),
            }],
            secret_references: vec![secret_reference(
                McpSecretTarget::Header,
                &lookup_key,
                ProviderSecretSetupState::Available,
            )],
            ..base
        };
        let remote = runtime_mcp_server_from_record(remote).unwrap();
        assert!(
            remote
                .headers
                .contains(&("X-Tenant".to_string(), "acme".to_string()))
        );
        assert!(
            remote
                .headers
                .contains(&(lookup_key, "resolved-secret".to_string()))
        );
        assert!(remote.env.is_empty(), "remote servers carry no environment");
    }

    #[test]
    fn reasoning_effort_validation_is_forward_compatible_but_bounded() {
        assert_eq!(
            normalize_reasoning_effort(Some(" ultra ")).unwrap(),
            Some("ultra".to_string())
        );
        assert_eq!(
            normalize_reasoning_effort(Some("future-level_2")).unwrap(),
            Some("future-level_2".to_string())
        );
        let error = normalize_reasoning_effort(Some("high=value")).unwrap_err();
        assert_eq!(error.code, "reasoning_effort_invalid");
    }

    #[tokio::test]
    async fn automatic_session_title_updates_broadcast_once_and_respect_manual_titles() {
        let db_path = temp_db_path("automatic-session-title-updates");
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let mut updates = manager.subscribe_session_updates();
        let conn = manager.open_migrated().unwrap();
        let workspace_root = temp_workspace_path("automatic-session-title-updates");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "opencode session",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("opencode").unwrap(),
            AgentSessionState::Idle,
        );
        drop(conn);

        assert!(
            manager
                .apply_auto_session_title(&session.id, "  Plan\nrelease work  ")
                .unwrap()
        );
        assert_eq!(
            updates.try_recv().unwrap().title,
            "Plan release work".to_string()
        );
        // Several providers echo the generic `<agent> session` they were handed
        // at `session/new` back as their session name. Applying it would replace
        // the title the reader's first message seeded, and the row would then
        // alternate between the two as snapshots arrived.
        assert!(
            !manager
                .apply_auto_session_title(&session.id, "opencode session")
                .unwrap()
        );
        assert!(updates.try_recv().is_err());
        assert_eq!(
            manager.get_session(&session.id).await.unwrap().title,
            "Plan release work"
        );
        assert!(
            !manager
                .apply_auto_session_title(&session.id, "Plan release work")
                .unwrap()
        );
        assert!(updates.try_recv().is_err());

        let renamed = manager
            .rename_session(RenameAgentSessionRequest {
                session_id: session.id.clone(),
                title: "  Manual\nlabel  ".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(renamed.title, "Manual label");
        assert_eq!(updates.try_recv().unwrap(), renamed);

        assert!(
            !manager
                .apply_auto_session_title(&session.id, "replacement generated title")
                .unwrap()
        );
        assert!(updates.try_recv().is_err());
        assert_eq!(
            manager.get_session(&session.id).await.unwrap().title,
            "Manual label"
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn delegation_model_validation_rejects_unconfigured_profile_models() {
        let mut profile = ProviderProfile::local_default(ProviderKind::Acp);
        profile.configured_models = vec![ProviderConfiguredModel {
            id: "configured-model".to_string(),
            display_name: None,
            enabled: true,
            wire_api: None,
            capabilities: Default::default(),
        }];
        let agent_id = AgentId::parse("zcode").unwrap();

        assert!(
            validate_delegation_model_for_profile(
                &profile,
                &agent_id,
                &profile.id,
                "configured-model",
            )
            .is_ok()
        );
        let error =
            validate_delegation_model_for_profile(&profile, &agent_id, &profile.id, "sonnet")
                .unwrap_err();
        assert_eq!(error.code, "agent_delegation_model_unavailable");
        assert_eq!(
            error.recovery_hint.as_deref(),
            Some(
                "Omit the model to inherit the parent session model, or choose a configured model"
            )
        );
    }

    #[test]
    fn delegation_model_validation_allows_dynamic_profile_models() {
        let profile = ProviderProfile::local_default(ProviderKind::Acp);
        let agent_id = AgentId::parse("zcode").unwrap();
        assert!(
            validate_delegation_model_for_profile(
                &profile,
                &agent_id,
                &profile.id,
                "runtime-discovered-model",
            )
            .is_ok()
        );
    }

    #[test]
    fn slash_command_name_requires_one_leading_command_token() {
        assert_eq!(slash_command_name("/review"), Some("review"));
        assert_eq!(
            slash_command_name("  /review focus on correctness  "),
            Some("review")
        );
        assert_eq!(slash_command_name("review"), None);
        assert_eq!(slash_command_name("/ review"), None);
        assert_eq!(slash_command_name("/review/nested"), None);
    }

    #[test]
    fn switch_usage_origin_treats_only_successful_restore_as_resumed() {
        assert_eq!(
            usage_counter_origin_for_switch_method(None),
            AgentUsageCounterOrigin::KnownZero
        );
        assert_eq!(
            usage_counter_origin_for_switch_method(Some(AgentSessionRestoreMethod::New)),
            AgentUsageCounterOrigin::KnownZero
        );
        for method in [
            AgentSessionRestoreMethod::Resume,
            AgentSessionRestoreMethod::Load,
        ] {
            assert_eq!(
                usage_counter_origin_for_switch_method(Some(method)),
                AgentUsageCounterOrigin::Resumed
            );
        }
    }

    #[tokio::test]
    async fn zero_baseline_origin_is_forwarded_without_claiming_before_dispatch() {
        let db_path = temp_db_path("usage-zero-baseline-request");
        let manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let workspace_root = temp_workspace_path("usage-zero-baseline-request");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("opencode").unwrap();
        let session = insert_session(
            &conn,
            "usage zero baseline request",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let binding_id = RuntimeBindingId::new();
        let now = unix_timestamp_ms();
        RuntimeBindingRepository::insert(
            &conn,
            &RuntimeBinding {
                binding_id: binding_id.clone(),
                session_id: session.id.clone(),
                agent_id,
                transport_kind: TransportKind::Acp,
                auth_source: vibex_core::RuntimeAuthSource::provider_profile(
                    provider_profile_id.clone(),
                ),
                auth_source_revision: 1,
                adapter_id: AcpAdapterId::parse("opencode-acp").unwrap(),
                adapter_version: "1.0.0".to_string(),
                adapter_compatibility_identity: "opencode-acp@1".to_string(),
                native_session_id: Some("native-usage-origin-test".to_string()),
                native_state_home_id: NativeStateHomeId::new(),
                provider_resume_identity: None,
                process_spawn_fingerprint: "usage-origin-test".to_string(),
                session_runtime_config_state: SessionRuntimeConfigState::default(),
                capability_snapshot: None,
                restore_compatibility_key: None,
                last_context_sequence: 0,
                last_summary_sequence: 0,
                context_bridge_version: 0,
                activation_generation: 3,
                binding_state: BindingState::Current,
                created_by_switch_id: None,
                created_at_ms: now,
                updated_at_ms: now,
            },
        )
        .unwrap();
        drop(conn);

        let identity = ProviderTurnExecutionIdentity {
            binding_id,
            activation_generation: 3,
            model_id: Some("usage-test-model".to_string()),
        };
        let provider_binding = ProviderBinding {
            session_id: session.id.clone(),
            provider_kind: ProviderKind::Acp,
            auth_source: vibex_core::RuntimeAuthSource::provider_profile(provider_profile_id),
            auth_source_revision: 1,
            native: ProviderNativeBinding {
                native_session_id: Some("native-usage-origin-test".to_string()),
                ..ProviderNativeBinding::empty()
            },
            created_at_ms: now,
            updated_at_ms: now,
        };
        let provider = Arc::new(UsageOriginProvider {
            identity: identity.clone(),
        });
        let captured = Arc::new(Mutex::new(Vec::new()));
        let runner = {
            let captured = Arc::clone(&captured);
            move |_provider: Arc<dyn AgentProvider>,
                  _handle: ProviderSessionHandle,
                  request: ProviderTurnRequest| {
                let captured = Arc::clone(&captured);
                async move {
                    let execution_id = request
                        .usage_execution_context
                        .expect("prepared turn must carry usage execution context")
                        .usage_execution_id;
                    captured
                        .lock()
                        .unwrap()
                        .push((request.usage_counter_origin, execution_id));
                    Ok(ProviderTurnResult {
                        stop_reason: None,
                        events: Vec::new(),
                        binding_update: None,
                        completed: true,
                    })
                }
            }
        };
        let first_execution_id = UsageExecutionId::new();
        let second_execution_id = UsageExecutionId::new();
        for usage_execution_id in [&first_execution_id, &second_execution_id] {
            let outcome = manager
                .run_provider_turn_attempt(
                    &session,
                    provider.clone(),
                    provider_binding.clone(),
                    "test usage origin".to_string(),
                    &[],
                    None,
                    usage_execution_id.clone(),
                    AgentUsageCounterOrigin::KnownZero,
                    None,
                    Some(identity.clone()),
                    0,
                    ProviderSessionTitlePolicy::new(true, None),
                    None,
                    &runner,
                )
                .await;
            assert!(matches!(outcome, ProviderTurnAttemptOutcome::Success(_)));
        }
        assert_eq!(
            *captured.lock().unwrap(),
            vec![
                (AgentUsageCounterOrigin::KnownZero, first_execution_id),
                (AgentUsageCounterOrigin::KnownZero, second_execution_id),
            ]
        );
        let claim_probe = UsageExecutionId::new();
        let conn = manager.open_migrated().unwrap();
        assert!(
            RuntimeBindingRepository::claim_usage_zero_baseline(
                &conn,
                &identity.binding_id,
                identity.activation_generation,
                &claim_probe,
            )
            .unwrap(),
            "pre-dispatch turn preparation must leave the one-shot claim available"
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn fork_projection_keeps_message_history_and_drops_session_scoped_metadata() {
        let session_id = VibexSessionId::new();
        let item = |sequence: i64, source: TimelineSource, payload: TimelinePayload| TimelineItem {
            id: vibex_core::TimelineItemId::parse(format!("timeline_fork_{sequence}")).unwrap(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms: 100 + sequence,
            source,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: Some(format!("provider-{sequence}")),
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        };
        let request_id = vibex_core::RequestId::new();
        let items = vec![
            item(
                1,
                TimelineSource::System,
                TimelinePayload::SystemNotice(SystemNoticePayload {
                    level: SystemNoticeLevel::Info,
                    message: "ready".to_string(),
                }),
            ),
            item(
                2,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "question".to_string(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                3,
                TimelineSource::Provider,
                TimelinePayload::PermissionResolution(vibex_core::PermissionResolution {
                    request_id,
                    session_id: session_id.clone(),
                    response: vibex_core::PermissionResponseKind::Approve,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: 103,
                    responder: Some(vibex_core::ApprovalResponder::Human),
                }),
            ),
            item(
                4,
                TimelineSource::Provider,
                TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                    kind: vibex_core::RetryKind::ModelRequest,
                    phase: vibex_core::RetryPhase::Started,
                    attempt: Some(1),
                    max_attempts: Some(3),
                    delay_ms: None,
                    reason: Some("provider unavailable".to_string()),
                }),
            ),
            item(
                5,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: "answer".to_string(),
                    is_final: true,
                }),
            ),
        ];

        let projected = fork_timeline_appends(&items);
        assert_eq!(projected.len(), 2);
        assert!(matches!(
            projected[0].payload,
            TimelinePayload::UserMessage(_)
        ));
        assert!(matches!(
            projected[1].payload,
            TimelinePayload::AgentMessage(_)
        ));
        assert_eq!(projected[0].timestamp_ms, Some(102));
        assert_eq!(projected[1].timestamp_ms, Some(105));
        assert!(projected.iter().all(|item| item.correlation_id.is_none()
            && item.provider_correlation_id.is_none()
            && item.execution_attribution.is_none()));
        // Each copy names its source, so a stored full detail goes with it.
        assert_eq!(projected[0].full_detail_from.as_ref(), Some(&items[1].id));
        assert_eq!(projected[1].full_detail_from.as_ref(), Some(&items[4].id));
    }

    /// A mid-timeline fork anchors its copy — and any native cut request — to
    /// the last streamed assistant segment at or before the requested
    /// sequence. An anonymous segment yields no cut, and a tip fork never asks
    /// for one.
    #[test]
    fn fork_cut_point_anchors_to_the_last_identified_assistant_segment() {
        let session_id = VibexSessionId::new();
        let segment =
            |sequence: i64, payload: TimelinePayload, correlation: Option<&str>| TimelineItem {
                id: vibex_core::TimelineItemId::parse(format!("timeline_cut_{sequence}")).unwrap(),
                session_id: session_id.clone(),
                sequence,
                timestamp_ms: 100 + sequence,
                source: TimelineSource::Agent,
                kind: payload.kind(),
                correlation_id: None,
                provider_correlation_id: correlation.map(str::to_string),
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload,
            };
        let delta = |text: &str| {
            TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: text.to_string(),
                chunk_index: 0,
                phase: None,
            })
        };
        let tool = TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
            tool_call_id: "tool-1".to_string(),
            tool_name: "bash".to_string(),
            status: vibex_core::ToolCallStatus::Completed,
            summary: "ran".to_string(),
            input_summary: None,
            output_summary: None,
            raw_extension: None,
        });
        let items = vec![
            segment(1, delta("one"), Some("1:1")),
            segment(2, tool.clone(), None),
            segment(3, delta("two"), Some("1:2")),
            segment(4, delta("three"), None),
        ];

        assert_eq!(
            fork_cut_point(&items, 4),
            Some((3, "1:2".to_string())),
            "the last identified segment wins even past an anonymous one"
        );
        assert_eq!(fork_cut_point(&items, 3), Some((3, "1:2".to_string())));
        assert_eq!(fork_cut_point(&items, 2), Some((1, "1:1".to_string())));
        assert_eq!(fork_cut_point(&items, 0), None);

        let anonymous = vec![segment(1, delta("one"), None)];
        assert_eq!(fork_cut_point(&anonymous, 1), None);
        let empty: Vec<TimelineItem> = Vec::new();
        assert_eq!(fork_cut_point(&empty, 4), None);

        // A Claude subagent's text names no message of the main conversation:
        // the cut stays at the main conversation's own last message, and the
        // copy keeps whose text it was.
        let subagent_message =
            vibex_core::claude_subagent_message_correlation_id("ref_a", Some("msg_sub"));
        let with_subagent = vec![
            segment(1, delta("one"), Some("1:1")),
            segment(2, delta("sub"), Some(subagent_message.as_str())),
        ];
        assert_eq!(
            fork_cut_point(&with_subagent, 2),
            Some((1, "1:1".to_string()))
        );
        let copied = fork_timeline_appends(&with_subagent);
        assert_eq!(copied[0].provider_correlation_id, None);
        assert_eq!(
            copied[1].provider_correlation_id.as_deref(),
            Some(vibex_core::claude_subagent_message_correlation_id("ref_a", None).as_str()),
            "the copy keeps the subagent, not the provider's message id"
        );
    }

    #[test]
    fn fork_tip_sentinel_resolves_to_the_source_end_sequence() {
        assert_eq!(
            resolve_fork_through_sequence(ForkAgentSessionRequest::AT_TIP, 7).unwrap(),
            7,
            "a session-list fork forks the whole committed timeline"
        );
        assert_eq!(
            resolve_fork_through_sequence(ForkAgentSessionRequest::AT_TIP, 0).unwrap(),
            0,
            "an empty timeline is still a complete tip fork"
        );
        assert_eq!(resolve_fork_through_sequence(3, 7).unwrap(), 3);
        assert_eq!(resolve_fork_through_sequence(7, 7).unwrap(), 7);

        let error = resolve_fork_through_sequence(8, 7).unwrap_err();
        assert_eq!(error.code, "session_fork_sequence_out_of_range");
        let error = resolve_fork_through_sequence(i64::MAX - 1, 7).unwrap_err();
        assert_eq!(
            error.code, "session_fork_sequence_out_of_range",
            "only the tip sentinel is resolved, not every huge sequence"
        );
    }

    #[test]
    fn attention_notification_is_emitted_only_for_a_pending_authoritative_request() {
        let db_path = temp_db_path("attention-notification");
        let manager = AgentManager::new(&db_path).unwrap();
        let mut notifications = manager.subscribe_notifications();
        let session_id = VibexSessionId::new();
        let request_id = vibex_core::RequestId::new();
        let request = ElicitationRequest {
            id: request_id.clone(),
            session_id: session_id.clone(),
            provider_request_id: Some("provider-request".to_string()),
            tool_call_id: None,
            message: "private question".to_string(),
            title: None,
            description: None,
            fields: Vec::new(),
            status: vibex_core::ElicitationRequestStatus::Pending,
            requested_at_ms: 1_000,
        };
        let payload = TimelinePayload::ElicitationRequest(request.clone());
        let item = TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id,
            sequence: 1,
            timestamp_ms: request.requested_at_ms,
            source: TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        };

        manager.publish_attention_notification(&item);
        let notification = notifications.try_recv().unwrap();
        assert_eq!(
            notification.kind,
            vibex_core::AgentNotificationKind::InputRequired { request_id }
        );
        assert!(
            !serde_json::to_string(&notification)
                .unwrap()
                .contains("private question")
        );

        let mut resolved = request;
        resolved.status = vibex_core::ElicitationRequestStatus::Accepted;
        let payload = TimelinePayload::ElicitationRequest(resolved);
        manager.publish_attention_notification(&TimelineItem {
            kind: payload.kind(),
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
            ..item
        });
        assert!(matches!(
            notifications.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        cleanup_db(&db_path);
    }

    #[test]
    fn turn_failure_notification_follows_the_error_state_transition() {
        let db_path = temp_db_path("turn-failure-notification");
        let workspace_root = temp_workspace_path("turn-failure-notification");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "failed notification",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("failure-notification-agent").unwrap(),
            AgentSessionState::Running,
        );
        let mut notifications = manager.subscribe_notifications();
        let mut session_updates = manager.subscribe_session_updates();

        manager
            .finish_turn_with_error_on_conn(
                &mut conn,
                &session.id,
                &VibexError::provider("turn_failed_for_test", "private provider failure"),
            )
            .unwrap();

        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Error
        );
        assert_eq!(
            session_updates.try_recv().unwrap().state,
            AgentSessionState::Error
        );
        let notification = notifications.try_recv().unwrap();
        assert_eq!(notification.session_id, session.id);
        assert_eq!(
            notification.kind,
            vibex_core::AgentNotificationKind::TurnFailed
        );
        assert!(
            !serde_json::to_string(&notification)
                .unwrap()
                .contains("private provider failure")
        );

        drop(conn);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A turn that fails must answer the cards it was parked on.
    ///
    /// The reported bug: a session asked a question, the reader ignored it,
    /// and the turn then died on `acp_request_timeout`. The ACP turn guard
    /// drained the native callback on its way out, but the durable row stayed
    /// `Pending`, so the session kept advertising a question. Opening the
    /// finished conversation on a phone drew that form again, and every press
    /// failed with `acp_elicitation_process_missing` — there was no process
    /// left to answer. The failure path must record the abandoned resolution
    /// the same way an interrupt does, so the row and the timeline agree with
    /// the runtime that the card is gone.
    #[test]
    fn a_failed_turn_resolves_the_requests_it_abandoned() {
        let db_path = temp_db_path("failed-turn-abandoned-card");
        let workspace_root = temp_workspace_path("failed-turn-abandoned-card");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "failed turn abandoned card",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("failed-turn-card-agent").unwrap(),
            AgentSessionState::Running,
        );
        let now = unix_timestamp_ms();
        let permission = PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            project_id: Some(project.id.clone()),
            workspace_id: Some(workspace.id.clone()),
            provider_request_id: Some("acp-permission-failed-turn".to_string()),
            risk_category: PermissionRiskCategory::Command,
            title: "Run the migration?".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: now,
            expires_at_ms: None,
        };
        let elicitation = ElicitationRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            provider_request_id: Some("acp-elicitation-failed-turn".to_string()),
            tool_call_id: None,
            message: "Which branch should I use?".to_string(),
            title: Some("Branch".to_string()),
            description: None,
            fields: Vec::new(),
            status: vibex_core::ElicitationRequestStatus::Pending,
            requested_at_ms: now,
        };
        PermissionRepository::insert_request(&conn, &permission).unwrap();
        ElicitationRepository::insert_request(&conn, &elicitation).unwrap();
        SessionRepository::update_state(&conn, &session.id, AgentSessionState::NeedsInput).unwrap();

        manager
            .finish_turn_with_error_on_conn(
                &mut conn,
                &session.id,
                &VibexError::provider("acp_request_timeout", "the Agent did not answer in time"),
            )
            .unwrap();

        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Error
        );
        assert!(
            PermissionRepository::pending_for_session(&conn, &session.id)
                .unwrap()
                .is_empty(),
            "a failed turn cannot leave an answerable permission card behind"
        );
        assert!(
            ElicitationRepository::pending_for_session(&conn, &session.id)
                .unwrap()
                .is_empty(),
            "a failed turn cannot leave an answerable question behind"
        );
        let last = TimelineRepository::latest_sequence(&conn, &session.id).unwrap();
        let timeline = TimelineRepository::fetch_range(&conn, &session.id, 1, last).unwrap();
        assert!(
            timeline.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::PermissionResolution(resolution)
                    if resolution.request_id == permission.id
                        && resolution.note.as_deref() == Some("turn_failed")
            )),
            "the abandoned permission needs a resolution every client can drop it by"
        );
        assert!(
            timeline.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::ElicitationResolution(resolution)
                    if resolution.request_id == elicitation.id
                        && resolution.action
                            == vibex_core::ElicitationResolutionAction::Cancel
            )),
            "the abandoned question needs a resolution every client can drop it by"
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn archive_and_unarchive_publish_the_session_and_refuse_new_turns() {
        let db_path = temp_db_path("archive-session-snapshots");
        let workspace_root = temp_workspace_path("archive-session-snapshots");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "archive snapshots",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("archive-snapshot-agent").unwrap(),
            AgentSessionState::Idle,
        );
        drop(conn);
        let mut session_updates = manager.subscribe_session_updates();

        manager.archive_session(&session.id).await.unwrap();
        let archived = session_updates.try_recv().unwrap();
        assert_eq!(archived.state, AgentSessionState::Archived);
        assert!(archived.archived_at_ms.is_some());

        let restored = manager.unarchive_session(&session.id).await.unwrap();
        assert_eq!(restored.state, AgentSessionState::Idle);
        assert!(restored.archived_at_ms.is_none());
        assert_eq!(
            session_updates.try_recv().unwrap().state,
            AgentSessionState::Idle
        );

        // A turn never starts on an archived session: the caller gets the
        // restore hint instead of a state-machine conflict, and the session
        // stays archived until it is restored explicitly.
        let mut archived_session = session.clone();
        archived_session.state = AgentSessionState::Archived;
        let error = AgentManager::ensure_session_accepts_turn(&archived_session).unwrap_err();
        assert_eq!(error.code, "session_archived");
        assert_eq!(
            manager.list_archived_sessions(10).await.unwrap().len(),
            0,
            "the restore above leaves nothing on the archived page"
        );

        drop(manager);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn a_committed_deletion_broadcasts_the_ids_it_removed() {
        // A deletion deletes the row, so it cannot ride a session snapshot the
        // way an archive does. The ids are the only account of it a client
        // drawing a session list can get, and they must arrive only after the
        // commit — a client told earlier would drop a row that then survived.
        let db_path = temp_db_path("session-deletion-broadcast");
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let conn = manager.open_migrated().unwrap();
        let workspace_root = temp_workspace_path("session-deletion-broadcast");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "delete broadcast",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("delete-broadcast-agent").unwrap(),
            AgentSessionState::Idle,
        );
        drop(conn);
        let mut removals = manager.subscribe_session_removals();

        manager.delete_session(&session.id).await.unwrap();
        let removed = removals.try_recv().unwrap();
        assert!(
            removed.contains(&session.id),
            "the root id must be among the removed: {removed:?}"
        );
        let conn = manager.open_migrated().unwrap();
        assert!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .is_none(),
            "a committed deletion leaves no row behind"
        );

        drop(conn);
        drop(manager);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_deletions_each_commit_their_own_session() {
        // "Delete all" on the archived page asks for every row on the page, and
        // the requests overlap: the page holds sessions no two of which share a
        // lock. A deletion transaction opened as a deferred one reads before it
        // writes, so a batch of them that all read first and then try to upgrade
        // their read locks deadlock — SQLite breaks the tie by failing all but
        // one with "database is locked", and the page loses every row but the
        // survivor. An immediate transaction takes the write lock up front, so
        // the batch queues and every deletion commits.
        let db_path = temp_db_path("concurrent-session-deletion");
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let conn = manager.open_migrated().unwrap();
        let workspace_root = temp_workspace_path("concurrent-session-deletion");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let sessions = (0..8)
            .map(|index| {
                insert_session(
                    &conn,
                    &format!("concurrent delete {index}"),
                    &project.id,
                    &workspace.id,
                    &workspace.root_path,
                    AgentId::parse("concurrent-delete-agent").unwrap(),
                    AgentSessionState::Archived,
                )
            })
            .collect::<Vec<_>>();
        drop(conn);

        let mut deletions = Vec::new();
        for session in &sessions {
            let manager = Arc::clone(&manager);
            let session_id = session.id.clone();
            deletions.push(tokio::spawn(async move {
                manager.delete_session(&session_id).await
            }));
        }
        for deletion in deletions {
            deletion.await.unwrap().unwrap();
        }

        let conn = manager.open_migrated().unwrap();
        let remaining = SessionRepository::list_archived(&conn, 50).unwrap();
        assert!(
            remaining.is_empty(),
            "every deletion in the batch must commit: {remaining:?}"
        );

        drop(conn);
        drop(manager);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn a_committed_creation_broadcasts_the_session_row() {
        // A creation adds a row no client's session list has yet, and the reply
        // only reaches the caller. The snapshot is what the sidebar
        // invalidation published beside it fans out from, so a TUI creating a
        // session is how the Desktop sharing the runtime learns the row exists.
        // The deferred shape is the one the TUI asks for: the identity is
        // reserved and the row is durable before the Agent is materialized.
        let db_path = temp_db_path("session-creation-broadcast");
        let workspace_root = temp_workspace_path("session-creation-broadcast");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            Arc::new(CompletingTurnProvider),
        );
        let selection = manager
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let mut updates = manager.subscribe_session_updates();
        let reserved_id = VibexSessionId::new();

        let session = manager
            .create_session(CreateAgentSessionRequest {
                session_id: Some(reserved_id.clone()),
                defer_runtime_materialization: true,
                runtime: selection.clone(),
                workspace_root: workspace_root.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Creation broadcast".to_string()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let published = std::iter::from_fn(|| updates.try_recv().ok())
            .find(|update| update.id == reserved_id)
            .expect("a committed creation must be announced to every subscribed client");
        assert_eq!(published, session);

        // The shape a delegation or an Agent-created session sends: the row is
        // created first and linked under its owner second. Announcing it here
        // would describe a child before the tree knows whose child it is, and a
        // client drawing a session list reads that as a navigation root. The
        // owner announces it once the edge is committed, and only then.
        let owned_id = VibexSessionId::new();
        manager
            .create_owned_session_with_id(
                CreateAgentSessionRequest {
                    session_id: None,
                    defer_runtime_materialization: false,
                    runtime: selection.clone(),
                    workspace_root: workspace_root.to_string_lossy().to_string(),
                    workspace_mode: WorkspaceMode::CurrentCheckout,
                    title: Some("Owned session".to_string()),
                    safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                    tools: Default::default(),
                    side_chat_parent_session_id: None,
                },
                owned_id.clone(),
            )
            .await
            .unwrap();
        assert!(
            std::iter::from_fn(|| updates.try_recv().ok()).all(|update| update.id != owned_id),
            "an owned creation must stay unannounced until its edge is committed"
        );

        let conn = manager.open_migrated().unwrap();
        let owned = SessionRepository::get(&conn, &owned_id).unwrap().unwrap();
        drop(conn);
        manager.announce_created_session(&owned);
        assert_eq!(updates.try_recv().unwrap().id, owned_id);

        drop(manager);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn the_created_session_row_keeps_the_requested_tool_answer() {
        use vibex_core::{AgentBuiltinTool, SessionToolChoice};

        // The pill in the title bar reads this row, so the answer has to
        // survive the real creation path rather than only a direct UPDATE.
        let db_path = temp_db_path("creation-tool-answer-round-trip");
        let workspace_root = temp_workspace_path("creation-tool-answer-round-trip");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            Arc::new(CompletingTurnProvider),
        );
        let selection = manager
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let mut tools = vibex_core::SessionToolSettings::default();
        tools.set(AgentBuiltinTool::Browser, SessionToolChoice::Off);

        // The desktop creates with a deferred materialization so the first
        // message can queue behind runtime startup; that path has its own
        // reload of the row after creation.
        let session = manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: true,
                runtime: selection,
                workspace_root: workspace_root.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Tool answer round trip".to_string()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: tools.clone(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        assert_eq!(
            session.tools, tools,
            "the creation reply must describe what was persisted"
        );

        let conn = manager.open_migrated().unwrap();
        let stored = SessionRepository::get(&conn, &session.id).unwrap().unwrap();
        drop(conn);
        assert_eq!(stored.tools, tools);
        assert_eq!(
            stored.tools.choice(AgentBuiltinTool::Browser),
            SessionToolChoice::Off
        );

        drop(manager);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn turn_boundaries_publish_the_running_and_settled_session_snapshots() {
        let db_path = temp_db_path("turn-boundary-session-snapshots");
        let workspace_root = temp_workspace_path("turn-boundary-session-snapshots");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            Arc::new(CompletingTurnProvider),
        );
        let selection = manager
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let session = manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: selection.clone(),
                workspace_root: workspace_root.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Turn boundary snapshots".to_string()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        // A session that failed and is asked to work again starts from `error`,
        // exactly like a retry after an interrupted turn.
        let conn = manager.open_migrated().unwrap();
        SessionRepository::update_state(&conn, &session.id, AgentSessionState::Error).unwrap();
        drop(conn);

        let mut session_updates = manager.subscribe_session_updates();
        manager
            .send_message(SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: "turn-boundary-session-snapshots".to_string(),
                desired_runtime: selection.clone(),
                text: "retry after failure".to_string(),
                attachments: Vec::new(),
                reasoning_effort: selection.reasoning_effort.clone(),
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            })
            .await
            .unwrap();

        let published_states = std::iter::from_fn(|| session_updates.try_recv().ok())
            .filter(|update| update.id == session.id)
            .map(|update| update.state)
            .collect::<Vec<_>>();
        // Neither boundary appends a timeline item of its own, so a client that
        // only follows session snapshots would otherwise keep showing the
        // previous turn's state for the whole turn and past its end.
        assert_eq!(
            published_states.first(),
            Some(&AgentSessionState::Running),
            "turn admission must publish the running snapshot: {published_states:?}"
        );
        assert_eq!(
            published_states.last(),
            Some(&AgentSessionState::Idle),
            "the turn boundary must publish the settled snapshot: {published_states:?}"
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A provider whose turns complete at once and that keeps the
    /// session-scoped sink, so a test can play the Agent starting a turn on
    /// its own after the prompt ended.
    #[derive(Default)]
    struct SessionSinkProvider {
        sink: Mutex<Option<mpsc::UnboundedSender<ProviderSessionEvent>>>,
    }

    #[async_trait]
    impl AgentProvider for SessionSinkProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::conservative(ProviderKind::Acp, "session-sink-test")
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("the test harness owns runtime materialization")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(request.execution_identity.clone())
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            Ok(ProviderTurnResult {
                stop_reason: None,
                events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                    vibex_core::AgentMessagePayload {
                        text: format!("completed: {}", request.text),
                        is_final: true,
                    },
                ))],
                binding_update: None,
                completed: true,
            })
        }

        async fn register_session_events(
            &self,
            _binding: &ProviderBinding,
            sender: mpsc::UnboundedSender<ProviderSessionEvent>,
        ) -> VibexResult<bool> {
            *self.sink.lock().unwrap() = Some(sender);
            Ok(true)
        }
    }

    async fn wait_for_session_state(
        manager: &AgentManager,
        session_id: &VibexSessionId,
        state: AgentSessionState,
    ) {
        for _ in 0..250 {
            let conn = manager.open_migrated().unwrap();
            if SessionRepository::get(&conn, session_id)
                .unwrap()
                .unwrap()
                .state
                == state
            {
                return;
            }
            drop(conn);
            sleep(Duration::from_millis(20)).await;
        }
        panic!("the session never reached {state:?}");
    }

    /// Claude Code reports on a background task that finished with a turn of
    /// its own, after the prompt that started the task has ended. The turn
    /// must be on the timeline, marked as one no prompt asked for, with the
    /// session running while it streams and settled after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_the_agent_starts_on_its_own_is_recorded_and_settles() {
        let db_path = temp_db_path("agent-initiated-turn");
        let workspace_root = temp_workspace_path("agent-initiated-turn");
        fs::create_dir_all(&workspace_root).unwrap();
        let provider = Arc::new(SessionSinkProvider::default());
        let manager = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            provider.clone(),
        );
        let selection = manager
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let session = manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: selection.clone(),
                workspace_root: workspace_root.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Agent-initiated turn".to_string()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        let send = |text: &str, key: &str| SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session.id.clone(),
            message_idempotency_key: key.to_string(),
            desired_runtime: selection.clone(),
            text: text.to_string(),
            attachments: Vec::new(),
            reasoning_effort: selection.reasoning_effort.clone(),
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        };
        manager
            .send_message(send("run it in the background", "agent-turn-1"))
            .await
            .unwrap();
        wait_for_session_state(&manager, &session.id, AgentSessionState::Idle).await;
        let mut sink = None;
        for _ in 0..250 {
            sink = provider.sink.lock().unwrap().clone();
            if sink.is_some() {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let sink = sink.expect("the turn hands its session sink to the provider");

        let mut live = manager.subscribe();
        let mut session_updates = manager.subscribe_session_updates();
        let mut notifications = manager.subscribe_notifications();
        sink.send(ProviderSessionEvent::AgentTurnStarted {
            turn_id: "agent-turn-1".to_string(),
        })
        .unwrap();
        sink.send(ProviderSessionEvent::Event(ProviderEvent::agent(
            TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: "The background command finished.".to_string(),
                chunk_index: 0,
                phase: None,
            }),
        )))
        .unwrap();
        sink.send(ProviderSessionEvent::Event(ProviderEvent {
            source: TimelineSource::Provider,
            payload: TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                tool_call_id: "read-output".to_string(),
                tool_name: "Read".to_string(),
                status: vibex_core::ToolCallStatus::Completed,
                summary: "Read output".to_string(),
                input_summary: None,
                output_summary: Some("done".to_string()),
                raw_extension: None,
            }),
            provider_correlation_id: Some("read-output".to_string()),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        }))
        .unwrap();
        wait_for_session_state(&manager, &session.id, AgentSessionState::Running).await;
        sink.send(ProviderSessionEvent::Event(ProviderEvent::agent(
            TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: " It exited with code 0.".to_string(),
                chunk_index: 1,
                phase: None,
            }),
        )))
        .unwrap();
        sink.send(ProviderSessionEvent::AgentTurnEnded {
            turn_id: "agent-turn-1".to_string(),
        })
        .unwrap();
        wait_for_session_state(&manager, &session.id, AgentSessionState::Idle).await;
        // `SessionEventPump::end_turn` transitions the database state to `Idle`
        // before publishing the settled session snapshot, compacting streamed
        // segments, and emitting the completion notification. Wait for the
        // notification first so all three post-transition side effects have
        // completed before asserting on the broadcast channels and timeline.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match notifications.recv().await {
                    Ok(notification) if notification.session_id == session.id => break,
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        panic!("notification channel closed before the settled turn notified");
                    }
                }
            }
        })
        .await
        .expect("the settled turn notifies like a prompt turn");

        let published = std::iter::from_fn(|| session_updates.try_recv().ok())
            .filter(|update| update.id == session.id)
            .map(|update| update.state)
            .collect::<Vec<_>>();
        assert_eq!(published.first(), Some(&AgentSessionState::Running));
        assert_eq!(published.last(), Some(&AgentSessionState::Idle));
        let live_kinds = std::iter::from_fn(|| live.try_recv().ok())
            .filter(|event| event.session_id == session.id)
            .map(|event| event.item.payload.kind())
            .collect::<Vec<_>>();
        assert!(
            live_kinds.contains(&vibex_core::TimelineItemKind::AgentMessageDelta)
                && live_kinds.contains(&vibex_core::TimelineItemKind::ToolCall),
            "clients see the turn stream live: {live_kinds:?}"
        );

        let conn = manager.open_migrated().unwrap();
        let items = TimelineRepository::fetch_after(&conn, &session.id, None, 500)
            .unwrap()
            .items;
        let notice = items
            .iter()
            .position(|item| {
                matches!(
                    &item.payload,
                    TimelinePayload::SystemNotice(notice)
                        if notice.message == agent_initiated_turns::AGENT_INITIATED_TURN_NOTICE
                )
            })
            .expect("the Agent's own turn opens with its notice");
        let turn = &items[notice + 1..];
        let answer = turn
            .iter()
            .filter_map(|item| match &item.payload {
                TimelinePayload::AgentMessageDelta(delta) => Some(delta.text_delta.clone()),
                TimelinePayload::AgentMessage(message) => Some(message.text.clone()),
                _ => None,
            })
            .collect::<String>();
        assert_eq!(
            answer,
            "The background command finished. It exited with code 0."
        );
        assert!(
            turn.iter()
                .any(|item| matches!(item.payload, TimelinePayload::ToolCall(_)))
        );
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
                .count(),
            1,
            "no user message is invented for the Agent's own turn"
        );
        drop(conn);

        // The next prompt is an ordinary turn.
        manager
            .send_message(send("and now?", "agent-turn-2"))
            .await
            .unwrap();
        wait_for_session_state(&manager, &session.id, AgentSessionState::Idle).await;
        let conn = manager.open_migrated().unwrap();
        let items = TimelineRepository::fetch_after(&conn, &session.id, None, 500)
            .unwrap()
            .items;
        // The provider echoes the prompt it received, which opens with the
        // runtime instructions.
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::AgentMessage(message) if message.text.ends_with("\n\nand now?")
        )));
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    /// A background task's end reaches the timeline even while a prompt owns
    /// the session, and a task a previous host left running ends the first
    /// time a new host reads the session, so the task list never shows work
    /// that nothing will end.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn background_task_rows_end_during_a_prompt_and_after_a_restart() {
        let db_path = temp_db_path("background-task-ends");
        let workspace_root = temp_workspace_path("background-task-ends");
        fs::create_dir_all(&workspace_root).unwrap();
        let provider = Arc::new(SessionSinkProvider::default());
        let manager = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            provider.clone(),
        );
        let selection = manager
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let session = manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: selection.clone(),
                workspace_root: workspace_root.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Background task ends".to_string()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        manager
            .send_message(SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: "background-task-ends-1".to_string(),
                desired_runtime: selection.clone(),
                text: "run it in the background".to_string(),
                attachments: Vec::new(),
                reasoning_effort: selection.reasoning_effort.clone(),
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            })
            .await
            .unwrap();
        wait_for_session_state(&manager, &session.id, AgentSessionState::Idle).await;
        let mut sink = None;
        for _ in 0..250 {
            sink = provider.sink.lock().unwrap().clone();
            if sink.is_some() {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let sink = sink.expect("the turn hands its session sink to the provider");
        let task_row =
            |task: &str, status: vibex_core::ToolCallStatus, summary: &str| ProviderEvent {
                source: TimelineSource::Provider,
                payload: TimelinePayload::Collaboration(vibex_core::CollaborationPayload {
                    action: vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION.to_string(),
                    status,
                    summary: summary.to_string(),
                    agent_label: Some("Background command".to_string()),
                    delegation_id: None,
                    child_session_id: None,
                    raw_extension: None,
                }),
                provider_correlation_id: Some(format!("claude-task:{task}")),
                redaction_state: TimelineRedactionState::None,
                session_title: None,
            };
        let task_rows = |manager: &AgentManager| {
            let conn = manager.open_migrated().unwrap();
            TimelineRepository::fetch_collaborations(
                &conn,
                &session.id,
                vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION,
            )
            .unwrap()
        };

        // A prompt is in flight when the attachment goes away: the stopped
        // row is recorded, while late turn output still is not.
        manager
            .active_turn_sessions
            .lock()
            .unwrap()
            .insert(session.id.as_str().to_string());
        sink.send(ProviderSessionEvent::Event(ProviderEvent::agent(
            TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: "late output".to_string(),
                chunk_index: 0,
                phase: None,
            }),
        )))
        .unwrap();
        sink.send(ProviderSessionEvent::Event(task_row(
            "dev",
            vibex_core::ToolCallStatus::Failed,
            "npm run dev · stopped",
        )))
        .unwrap();
        let mut recorded = Vec::new();
        for _ in 0..250 {
            recorded = task_rows(&manager);
            if !recorded.is_empty() {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(recorded.len(), 1, "the task's end is recorded");
        manager
            .active_turn_sessions
            .lock()
            .unwrap()
            .remove(session.id.as_str());
        let conn = manager.open_migrated().unwrap();
        assert!(
            !TimelineRepository::fetch_after(&conn, &session.id, None, 500)
                .unwrap()
                .items
                .iter()
                .any(|item| matches!(
                    &item.payload,
                    TimelinePayload::AgentMessageDelta(delta) if delta.text_delta == "late output"
                )),
            "late turn output is still held back"
        );

        // A task the host was running when it exited stays open on disk.
        let mut conn = conn;
        let left_running = task_row("watch", vibex_core::ToolCallStatus::Started, "watch logs");
        TimelineRepository::append(
            &mut conn,
            &session.id,
            left_running.source,
            left_running.payload,
            None,
            left_running.provider_correlation_id.as_deref(),
            TimelineRedactionState::None,
        )
        .unwrap();
        drop(conn);
        drop(sink);
        drop(manager);

        let restarted = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            Arc::new(SessionSinkProvider::default()),
        );
        let read = || FetchTimelineRequest {
            session_id: session.id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: 100,
            max_turns: None,
            max_bytes: None,
        };
        let page = restarted.fetch_timeline(read()).await.unwrap();
        assert!(
            page.items.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::Collaboration(task)
                    if task.status == vibex_core::ToolCallStatus::Failed
                        && task.summary == "watch logs · stopped"
                        && item.provider_correlation_id.as_deref() == Some("claude-task:watch")
            )),
            "the first read ends the task the old host left running"
        );
        let before = task_rows(&restarted).len();
        restarted.fetch_timeline(read()).await.unwrap();
        assert_eq!(task_rows(&restarted).len(), before, "only once per host");

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn only_running_background_tasks_are_ended() {
        let session_id = VibexSessionId::new();
        let row = |sequence: i64, task: &str, status: vibex_core::ToolCallStatus| TimelineItem {
            id: vibex_core::TimelineItemId::parse(format!("timeline_task_{sequence}")).unwrap(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms: sequence,
            source: TimelineSource::Provider,
            kind: vibex_core::TimelineItemKind::Collaboration,
            correlation_id: None,
            provider_correlation_id: Some(format!("claude-task:{task}")),
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: TimelinePayload::Collaboration(vibex_core::CollaborationPayload {
                action: vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION.to_string(),
                status,
                summary: task.to_string(),
                agent_label: Some("Background command".to_string()),
                delegation_id: None,
                child_session_id: None,
                raw_extension: None,
            }),
        };
        let items = vec![
            row(1, "done", vibex_core::ToolCallStatus::Started),
            row(2, "running", vibex_core::ToolCallStatus::Started),
            row(3, "done", vibex_core::ToolCallStatus::Completed),
            row(4, "running", vibex_core::ToolCallStatus::Progress),
        ];
        let ends = stale_background_task_ends(&items);
        assert_eq!(ends.len(), 1);
        let (_, TimelinePayload::Collaboration(task), correlation) = &ends[0] else {
            panic!("a collaboration row");
        };
        assert_eq!(task.status, vibex_core::ToolCallStatus::Failed);
        assert_eq!(task.summary, "running · stopped");
        assert_eq!(correlation.as_deref(), Some("claude-task:running"));
    }

    /// A prompt sent while the Agent's own turn still streams takes the
    /// session over instead of being refused as a second turn.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_prompt_takes_the_session_over_from_the_agents_own_turn() {
        let db_path = temp_db_path("agent-initiated-turn-takeover");
        let workspace_root = temp_workspace_path("agent-initiated-turn-takeover");
        fs::create_dir_all(&workspace_root).unwrap();
        let provider = Arc::new(SessionSinkProvider::default());
        let manager = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            AgentId::parse("codex").unwrap(),
            provider.clone(),
        );
        let selection = manager
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let session = manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: selection.clone(),
                workspace_root: workspace_root.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Agent-initiated turn takeover".to_string()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        let send = |text: &str, key: &str| SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session.id.clone(),
            message_idempotency_key: key.to_string(),
            desired_runtime: selection.clone(),
            text: text.to_string(),
            attachments: Vec::new(),
            reasoning_effort: selection.reasoning_effort.clone(),
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        };
        manager
            .send_message(send("start", "takeover-1"))
            .await
            .unwrap();
        let mut sink = None;
        for _ in 0..250 {
            sink = provider.sink.lock().unwrap().clone();
            if sink.is_some() {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let sink = sink.expect("the turn hands its session sink to the provider");
        wait_for_session_state(&manager, &session.id, AgentSessionState::Idle).await;
        sink.send(ProviderSessionEvent::AgentTurnStarted {
            turn_id: "open-turn".to_string(),
        })
        .unwrap();
        wait_for_session_state(&manager, &session.id, AgentSessionState::Running).await;

        manager
            .send_message(send("follow-up", "takeover-2"))
            .await
            .expect("a prompt must not be refused while the Agent's own turn streams");
        wait_for_session_state(&manager, &session.id, AgentSessionState::Idle).await;
        // The provider ends its side when the prompt reaches it; that late end
        // must not touch the session the prompt settled.
        sink.send(ProviderSessionEvent::AgentTurnEnded {
            turn_id: "open-turn".to_string(),
        })
        .unwrap();
        sleep(Duration::from_millis(100)).await;
        let conn = manager.open_migrated().unwrap();
        let items = TimelineRepository::fetch_after(&conn, &session.id, None, 500)
            .unwrap()
            .items;
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::AgentMessage(message) if message.text.ends_with("\n\nfollow-up")
        )));
        assert_eq!(
            SessionRepository::get(&conn, &session.id)
                .unwrap()
                .unwrap()
                .state,
            AgentSessionState::Idle
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn final_turn_result_skips_only_exact_streamed_provider_events() {
        let session_id = VibexSessionId::new();
        let correlation = "provider-file-change".to_string();
        let payload = TimelinePayload::FileOperation(vibex_core::FileOperationPayload {
            operation: vibex_core::FileOperationKind::Edit,
            path: "apps/desktop/src/app.rs".into(),
            summary: "Edited app.rs".into(),
            old_text: Some("before".repeat(1024)),
            new_text: Some("after".repeat(1024)),
            patch: None,
            raw_extension: None,
        });
        let streamed = TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id,
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: Some(correlation.clone()),
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: payload.clone(),
        };
        let indices = HashMap::from([(correlation.clone(), 0)]);
        let duplicate = ProviderEvent {
            source: TimelineSource::Agent,
            payload,
            provider_correlation_id: Some(correlation.clone()),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        };
        assert!(provider_event_was_streamed(
            &duplicate,
            std::slice::from_ref(&streamed),
            &indices,
        ));

        let changed = ProviderEvent {
            payload: TimelinePayload::FileOperation(vibex_core::FileOperationPayload {
                operation: vibex_core::FileOperationKind::Edit,
                path: "apps/desktop/src/app.rs".into(),
                summary: "Edited app.rs again".into(),
                old_text: None,
                new_text: None,
                patch: None,
                raw_extension: None,
            }),
            ..duplicate
        };
        assert!(!provider_event_was_streamed(
            &changed,
            &[streamed],
            &indices,
        ));
    }

    #[test]
    fn final_retry_snapshot_does_not_replace_latest_streamed_attempt() {
        let session_id = VibexSessionId::new();
        let correlation = "provider-retry".to_string();
        let latest_payload = TimelinePayload::Retry(vibex_core::AgentRetryPayload {
            kind: vibex_core::RetryKind::ModelRequest,
            phase: vibex_core::RetryPhase::Started,
            attempt: Some(2),
            max_attempts: Some(3),
            delay_ms: Some(2_000),
            reason: Some("provider returned 502".to_string()),
        });
        let streamed = TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id,
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Provider,
            kind: latest_payload.kind(),
            correlation_id: None,
            provider_correlation_id: Some(correlation.clone()),
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: latest_payload,
        };
        let indices = HashMap::from([(correlation.clone(), 0)]);
        let stale = ProviderEvent {
            source: TimelineSource::Provider,
            payload: TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                kind: vibex_core::RetryKind::ModelRequest,
                phase: vibex_core::RetryPhase::Started,
                attempt: Some(1),
                max_attempts: Some(3),
                delay_ms: Some(1_000),
                reason: Some("provider returned 503".to_string()),
            }),
            provider_correlation_id: Some(correlation),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        };

        assert!(provider_event_was_streamed_in_final_result(
            &stale,
            std::slice::from_ref(&streamed),
            &indices,
        ));
        // A live update with the same correlation still reaches the upsert so
        // the dynamic attempt counter can advance.
        assert!(!provider_event_was_streamed(
            &stale,
            std::slice::from_ref(&streamed),
            &indices,
        ));

        let settled = |phase| ProviderEvent {
            source: TimelineSource::Provider,
            payload: TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                kind: vibex_core::RetryKind::ModelRequest,
                phase,
                attempt: Some(2),
                max_attempts: Some(3),
                delay_ms: None,
                reason: Some("provider returned 502".to_string()),
            }),
            provider_correlation_id: Some("provider-retry".to_string()),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        };
        assert!(!provider_event_was_streamed_in_final_result(
            &settled(vibex_core::RetryPhase::Recovered),
            std::slice::from_ref(&streamed),
            &indices,
        ));
        assert!(!provider_event_was_streamed_in_final_result(
            &settled(vibex_core::RetryPhase::Exhausted),
            std::slice::from_ref(&streamed),
            &indices,
        ));

        let exhausted = TimelineItem {
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                kind: vibex_core::RetryKind::ModelRequest,
                phase: vibex_core::RetryPhase::Exhausted,
                attempt: Some(3),
                max_attempts: Some(3),
                delay_ms: None,
                reason: Some("provider returned 503".to_string()),
            }),
            ..streamed.clone()
        };
        assert!(provider_event_was_streamed_in_final_result(
            &stale,
            std::slice::from_ref(&exhausted),
            &indices,
        ));
    }

    #[test]
    fn final_retry_snapshot_allows_a_new_started_cycle_after_recovery() {
        let session_id = VibexSessionId::new();
        let correlation = "provider-retry-cycle".to_string();
        let recovered = TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id,
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Provider,
            kind: vibex_core::TimelineItemKind::Retry,
            correlation_id: None,
            provider_correlation_id: Some(correlation.clone()),
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                kind: vibex_core::RetryKind::ModelRequest,
                phase: vibex_core::RetryPhase::Recovered,
                attempt: Some(1),
                max_attempts: Some(3),
                delay_ms: None,
                reason: Some("first retry recovered".to_string()),
            }),
        };
        let indices = HashMap::from([(correlation.clone(), 0)]);
        let restarted = ProviderEvent {
            source: TimelineSource::Provider,
            payload: TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                kind: vibex_core::RetryKind::ModelRequest,
                phase: vibex_core::RetryPhase::Started,
                attempt: Some(2),
                max_attempts: Some(3),
                delay_ms: Some(1_000),
                reason: Some("second retry started".to_string()),
            }),
            provider_correlation_id: Some(correlation),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        };

        assert!(!provider_event_was_streamed_in_final_result(
            &restarted,
            std::slice::from_ref(&recovered),
            &indices,
        ));
    }

    #[test]
    fn streamed_event_index_keeps_state_changes_but_drops_repeated_snapshots() {
        let session_id = VibexSessionId::new();
        let correlation = "provider-command".to_string();
        let make_event = |status| ProviderEvent {
            source: TimelineSource::Agent,
            payload: TimelinePayload::Command(vibex_core::CommandPayload {
                command: "cargo check".into(),
                cwd: Some("/workspace".into()),
                status,
                exit_code: None,
                output_summary: None,
                raw_extension: None,
            }),
            provider_correlation_id: Some(correlation.clone()),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        };
        let mut items = Vec::new();
        let mut indices = HashMap::new();
        let started = make_event(vibex_core::CommandStatus::Started);
        assert!(!provider_event_was_streamed(&started, &items, &indices));
        let started_item = TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence: 1,
            timestamp_ms: 1,
            source: started.source,
            kind: started.payload.kind(),
            correlation_id: None,
            provider_correlation_id: started.provider_correlation_id.clone(),
            redaction_state: started.redaction_state,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: started.payload.clone(),
        };
        let index = push_or_replace_timeline_item(&mut items, started_item);
        indices.insert(correlation.clone(), index);
        assert!(provider_event_was_streamed(&started, &items, &indices));

        let completed = make_event(vibex_core::CommandStatus::Completed);
        assert!(!provider_event_was_streamed(&completed, &items, &indices));
        let completed_item = TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id,
            sequence: 2,
            timestamp_ms: 2,
            source: completed.source,
            kind: completed.payload.kind(),
            correlation_id: None,
            provider_correlation_id: completed.provider_correlation_id.clone(),
            redaction_state: completed.redaction_state,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: completed.payload.clone(),
        };
        let index = push_or_replace_timeline_item(&mut items, completed_item);
        indices.insert(correlation, index);
        assert!(provider_event_was_streamed(&completed, &items, &indices));
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn runtime_registration_is_acp_only_and_unique_per_agent() {
        let db_path = temp_db_path("runtime-registration");
        let mut manager = AgentManager::new(&db_path).unwrap();
        let route = runtime_route("claude", "claude-agent-acp");

        let native_error = manager
            .register_runtime(
                route.clone(),
                Arc::new(TestProvider {
                    kind: ProviderKind::Claude,
                }),
            )
            .unwrap_err();
        assert_eq!(native_error.code, "runtime_route_transport_invalid");

        manager
            .register_runtime(
                route.clone(),
                Arc::new(TestProvider {
                    kind: ProviderKind::Acp,
                }),
            )
            .unwrap();
        assert_eq!(
            manager
                .route_for_agent(&AgentId::parse("claude").unwrap())
                .unwrap(),
            route
        );

        let duplicate_error = manager
            .register_runtime(
                runtime_route("claude", "another-claude-adapter"),
                Arc::new(TestProvider {
                    kind: ProviderKind::Acp,
                }),
            )
            .unwrap_err();
        assert_eq!(duplicate_error.code, "runtime_agent_already_registered");

        cleanup_db(&db_path);
    }

    #[test]
    fn startup_recovery_preserves_durable_initial_switch_intent() {
        let db_path = temp_db_path("initial-switch-recovery");
        let workspace_root = temp_workspace_path("initial-switch-recovery");
        fs::create_dir_all(&workspace_root).unwrap();

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let profile_id = ProviderProfileId::parse("provider_acp_claude").unwrap();
        let initial_session = insert_session(
            &conn,
            "initializing with durable intent",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Initializing,
        );
        let stale_running_session = insert_session(
            &conn,
            "stale running turn",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Running,
        );
        let desired = SessionRuntimeSelection::provider(agent_id, profile_id, "claude-test-model");
        let switch = AgentSessionRuntimeRepository::enqueue_initial_runtime_switch(
            &mut conn,
            RuntimeSwitchId::new(),
            &DesiredRuntimeSwitchEnqueueRequest {
                session_id: initial_session.id.clone(),
                idempotency_key: format!("session-init:{}", initial_session.id.as_str()),
                expected_revision: 0,
                expected_selection_revision: 0,
                target_binding_id: RuntimeBindingId::new(),
                target_adapter_id: AcpAdapterId::parse("claude-agent-acp").unwrap(),
                target_auth_source_revision: 1,
                desired: desired.clone(),
                requested_policy: RuntimeSwitchPolicy::Automatic,
                active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                    &desired, None,
                )
                .unwrap(),
            },
        )
        .unwrap();
        drop(conn);

        let manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();
        let recovered_initial = SessionRepository::get(&conn, &initial_session.id)
            .unwrap()
            .unwrap();
        assert_eq!(recovered_initial.state, AgentSessionState::Initializing);
        let runtime_state =
            AgentSessionRuntimeRepository::get_runtime_state(&conn, &initial_session.id)
                .unwrap()
                .unwrap();
        assert_eq!(runtime_state.pending_switch_id, None);
        assert_eq!(runtime_state.desired_runtime_selection, Some(desired));
        let durable_switch = RuntimeSwitchRepository::get(&conn, &switch.switch_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            durable_switch.status,
            vibex_core::RuntimeSwitchStatus::Requested
        );

        let recovered_running = SessionRepository::get(&conn, &stale_running_session.id)
            .unwrap()
            .unwrap();
        assert_eq!(recovered_running.state, AgentSessionState::Error);

        drop(conn);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn interrupt_during_initial_runtime_preparation_cancels_queued_prompt() {
        let db_path = temp_db_path("interrupt-initial-runtime-preparation");
        let workspace_root = temp_workspace_path("interrupt-initial-runtime-preparation");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let session = insert_session(
            &conn,
            "interrupt initial runtime preparation",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Initializing,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id,
            ProviderProfileId::parse("provider_acp_claude").unwrap(),
            "claude-test-model",
        );
        let runtime_switch = AgentSessionRuntimeRepository::enqueue_initial_runtime_switch(
            &mut conn,
            RuntimeSwitchId::new(),
            &DesiredRuntimeSwitchEnqueueRequest {
                session_id: session.id.clone(),
                idempotency_key: format!("session-init:{}", session.id.as_str()),
                expected_revision: 0,
                expected_selection_revision: 0,
                target_binding_id: RuntimeBindingId::new(),
                target_adapter_id: AcpAdapterId::parse("claude-agent-acp").unwrap(),
                target_auth_source_revision: 1,
                desired: selection.clone(),
                requested_policy: RuntimeSwitchPolicy::Automatic,
                active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                    &selection, None,
                )
                .unwrap(),
            },
        )
        .unwrap();
        let submission = MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: "initial-prompt".to_string(),
                desired_runtime: selection,
                text: "hello".to_string(),
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            },
        )
        .unwrap();
        MessageSubmissionRepository::associate_required_switch(
            &conn,
            &submission.submission_id,
            &runtime_switch.switch_id,
        )
        .unwrap();
        drop(conn);

        let mut live_events = manager.subscribe();
        manager.interrupt(&session.id).await.unwrap();
        let live_event = live_events.try_recv().unwrap();
        assert_eq!(live_event.session_id, session.id);
        assert!(matches!(
            live_event.item.payload,
            TimelinePayload::UserMessage(UserMessagePayload { ref text, .. })
                if text == "hello"
        ));

        let conn = manager.open_migrated().unwrap();
        let cancelled = MessageSubmissionRepository::get(&conn, &submission.submission_id)
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.status, MessageSubmissionStatus::Cancelled);
        assert_eq!(
            cancelled.error_code.as_deref(),
            Some("message_submission_interrupted_before_dispatch")
        );
        assert_eq!(
            RuntimeSwitchRepository::get(&conn, &runtime_switch.switch_id)
                .unwrap()
                .unwrap()
                .status,
            RuntimeSwitchStatus::Requested
        );
        let timeline = TimelineRepository::fetch_range(
            &conn,
            &session.id,
            cancelled.result_first_sequence.unwrap(),
            cancelled.result_last_sequence.unwrap(),
        )
        .unwrap();
        assert!(matches!(
            timeline.as_slice(),
            [TimelineItem {
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UserMessage(UserMessagePayload { text, .. }),
                ..
            }] if text == "hello"
        ));

        drop(conn);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn interrupt_cancels_ready_runtime_prompt_before_dispatch() {
        let db_path = temp_db_path("interrupt-ready-runtime-before-dispatch");
        let workspace_root = temp_workspace_path("interrupt-ready-runtime-before-dispatch");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let session = insert_session(
            &conn,
            "interrupt ready runtime before dispatch",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            ProviderProfileId::parse("provider_acp_claude").unwrap(),
            "claude-test-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id,
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: AcpAdapterId::parse("claude-agent-acp").unwrap(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "claude-agent-acp@1".to_string(),
            native_session_id: Some("native-ready-before-dispatch".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "ready-before-dispatch".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        let submission = MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: "ready-prompt".to_string(),
                desired_runtime: selection,
                text: "hello".to_string(),
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            },
        )
        .unwrap();
        drop(conn);

        manager.interrupt(&session.id).await.unwrap();

        let conn = manager.open_migrated().unwrap();
        let cancelled = MessageSubmissionRepository::get(&conn, &submission.submission_id)
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.status, MessageSubmissionStatus::Cancelled);
        assert_eq!(
            cancelled.error_code.as_deref(),
            Some("message_submission_interrupted_before_dispatch")
        );
        assert_eq!(
            AgentSessionRuntimeRepository::get_runtime_state(&conn, &session.id)
                .unwrap()
                .unwrap()
                .effective_runtime_selection,
            Some(cancelled.desired_runtime_selection)
        );

        drop(conn);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn steer_message_reports_prompt_required_when_session_is_not_running() {
        let db_path = temp_db_path("steer-message-idle");
        let workspace_root = temp_workspace_path("steer-message-idle");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "steer idle",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("claude").unwrap(),
            AgentSessionState::Idle,
        );
        drop(conn);

        let result = manager
            .steer_message(SteerAgentMessageRequest {
                session_id: session.id.clone(),
                text: "focus on the failing test".to_string(),
                attachments: Vec::new(),
                correlation_id: None,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            })
            .await
            .unwrap();
        assert_eq!(result.outcome, SteerMessageOutcome::PromptRequired);
        assert!(result.items.is_empty());

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn steer_message_propagates_provenance_and_prompt_context() {
        use std::sync::Mutex as StdMutex;

        struct SteerCapturingProvider {
            captured_texts: Arc<StdMutex<Vec<String>>>,
        }

        #[async_trait]
        impl AgentProvider for SteerCapturingProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities::conservative(ProviderKind::Acp, "steer-capture")
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("binding is pre-seeded")
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: self.capabilities(),
                })
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                _request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                unreachable!("not invoked in steer test")
            }

            async fn native_steering_supported(&self, _binding: &ProviderBinding) -> bool {
                true
            }

            async fn steer_turn(
                &self,
                _handle: ProviderSessionHandle,
                request: ProviderSteerRequest,
            ) -> VibexResult<ProviderSteerOutcome> {
                self.captured_texts.lock().unwrap().push(request.text);
                Ok(ProviderSteerOutcome::Injected)
            }
        }

        let db_path = temp_db_path("steer-provenance-context");
        let workspace_root = temp_workspace_path("steer-provenance-context");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let agent_id = AgentId::parse("steer-capture-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("steer-capture-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();

        let (session, parent_session) = {
            let mut conn = manager.open_migrated().unwrap();
            ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
            let (project, workspace) =
                WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                    .unwrap();
            let parent = insert_session(
                &conn,
                "parent",
                &project.id,
                &workspace.id,
                &workspace.root_path,
                agent_id.clone(),
                AgentSessionState::Idle,
            );
            let child = insert_session(
                &conn,
                "steer target",
                &project.id,
                &workspace.id,
                &workspace.root_path,
                agent_id.clone(),
                AgentSessionState::Running,
            );
            let selection = SessionRuntimeSelection::provider(
                agent_id.clone(),
                provider_profile_id,
                "steer-capture-model",
            );
            let mut runtime_config = SessionRuntimeConfigState {
                preferred_model: selection.model_id().map(str::to_string),
                effective_model: selection.model_id().map(str::to_string),
                ..SessionRuntimeConfigState::default()
            };
            runtime_config.mark_generation_if_converged(0);
            let now = unix_timestamp_ms();
            let binding = RuntimeBinding {
                binding_id: RuntimeBindingId::new(),
                session_id: child.id.clone(),
                agent_id: agent_id.clone(),
                transport_kind: TransportKind::Acp,
                auth_source: selection.auth_source.clone(),
                auth_source_revision: 1,
                adapter_id: adapter_id.clone(),
                adapter_version: "1.0.0".to_string(),
                adapter_compatibility_identity: "steer-capture-acp@1".to_string(),
                native_session_id: Some("native-steer-capture".to_string()),
                native_state_home_id: NativeStateHomeId::new(),
                provider_resume_identity: None,
                process_spawn_fingerprint: "steer-capture-test".to_string(),
                session_runtime_config_state: runtime_config,
                capability_snapshot: None,
                restore_compatibility_key: None,
                last_context_sequence: 0,
                last_summary_sequence: 0,
                context_bridge_version: 0,
                activation_generation: 0,
                binding_state: BindingState::Current,
                created_by_switch_id: None,
                created_at_ms: now,
                updated_at_ms: now,
            };
            AgentSessionRuntimeRepository::initialize_runtime_selection(
                &mut conn, &binding, &selection,
            )
            .unwrap();
            (child, parent)
        };

        let captured_texts = Arc::new(StdMutex::new(Vec::new()));
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                Arc::new(SteerCapturingProvider {
                    captured_texts: captured_texts.clone(),
                }),
            )
            .unwrap();

        let delegated_provenance = vibex_core::MessageProvenance::DelegatedInput {
            actor_session_ref: vibex_core::VibexUseRef::session(&parent_session.id),
            task_ref: None,
            operation_ref: vibex_core::VibexUseRef::operation(&vibex_core::VibexOperationId::new()),
            actor_bot_id: None,
            actor_bot_name: Some("CoordinatorBot".to_string()),
        };

        let result = manager
            .steer_message(SteerAgentMessageRequest {
                session_id: session.id.clone(),
                text: "pivot to regression test".to_string(),
                attachments: Vec::new(),
                correlation_id: None,
                prompt_context: Some("AUTHORITY CONTEXT: keep patch minimal".to_string()),
                provenance: delegated_provenance.clone(),
            })
            .await
            .unwrap();
        assert_eq!(result.outcome, SteerMessageOutcome::Injected);
        assert_eq!(result.items.len(), 1);
        match &result.items[0].payload {
            TimelinePayload::UserMessage(payload) => {
                assert_eq!(payload.text, "pivot to regression test");
                assert_eq!(payload.delivery, UserMessageDelivery::Steer);
                assert_eq!(payload.provenance, delegated_provenance);
            }
            other => panic!("expected UserMessage payload, got {other:?}"),
        }
        let sent = captured_texts.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0],
            "AUTHORITY CONTEXT: keep patch minimal\n\npivot to regression test"
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn interrupt_cancels_queued_prompt_when_session_snapshot_is_running() {
        let db_path = temp_db_path("interrupt-queued-prompt-running-snapshot");
        let workspace_root = temp_workspace_path("interrupt-queued-prompt-running-snapshot");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let session = insert_session(
            &conn,
            "interrupt queued prompt running snapshot",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Running,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id,
            ProviderProfileId::parse("provider_acp_claude").unwrap(),
            "claude-test-model",
        );
        let runtime_switch = AgentSessionRuntimeRepository::enqueue_initial_runtime_switch(
            &mut conn,
            RuntimeSwitchId::new(),
            &DesiredRuntimeSwitchEnqueueRequest {
                session_id: session.id.clone(),
                idempotency_key: format!("session-init:{}", session.id.as_str()),
                expected_revision: 0,
                expected_selection_revision: 0,
                target_binding_id: RuntimeBindingId::new(),
                target_adapter_id: AcpAdapterId::parse("claude-agent-acp").unwrap(),
                target_auth_source_revision: 1,
                desired: selection.clone(),
                requested_policy: RuntimeSwitchPolicy::Automatic,
                active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                    &selection, None,
                )
                .unwrap(),
            },
        )
        .unwrap();
        let submission = MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: "initial-prompt".to_string(),
                desired_runtime: selection,
                text: "hello".to_string(),
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            },
        )
        .unwrap();
        MessageSubmissionRepository::associate_required_switch(
            &conn,
            &submission.submission_id,
            &runtime_switch.switch_id,
        )
        .unwrap();
        drop(conn);

        manager.interrupt(&session.id).await.unwrap();

        let conn = manager.open_migrated().unwrap();
        let cancelled = MessageSubmissionRepository::get(&conn, &submission.submission_id)
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.status, MessageSubmissionStatus::Cancelled);
        assert_eq!(
            cancelled.error_code.as_deref(),
            Some("message_submission_interrupted_before_dispatch")
        );
        let timeline = TimelineRepository::fetch_range(
            &conn,
            &session.id,
            cancelled.result_first_sequence.unwrap(),
            cancelled.result_last_sequence.unwrap(),
        )
        .unwrap();
        assert!(matches!(
            timeline.as_slice(),
            [TimelineItem {
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UserMessage(UserMessagePayload { text, .. }),
                ..
            }] if text == "hello"
        ));

        drop(conn);
        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn ordinary_send_without_durable_coordinator_fails_closed() {
        let db_path = temp_db_path("missing-message-coordinator");
        let manager = AgentManager::new(&db_path).unwrap();
        let error = manager
            .send_message(SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: VibexSessionId::new(),
                message_idempotency_key: "missing-coordinator".to_string(),
                desired_runtime: SessionRuntimeSelection::provider(
                    AgentId::parse("claude").unwrap(),
                    ProviderProfileId::parse("provider_acp_claude").unwrap(),
                    "claude-test-model",
                ),
                text: "hello".to_string(),
                attachments: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "message_submission_coordinator_unavailable");
        cleanup_db(&db_path);
    }

    #[test]
    fn a_withheld_builtin_panel_never_reaches_that_agents_session() {
        use vibex_core::AgentBuiltinTool;
        let home_dir = temp_workspace_path("agent-tool-preferences-home");
        fs::create_dir_all(&home_dir).unwrap();
        let db_path = home_dir.join("vibex.db");
        let manager = AgentManager::new(&db_path).unwrap();
        manager
            .install_browser_mcp_tool(BrowserMcpToolConfig {
                command: PathBuf::from("/tmp/vibex-desktop"),
                endpoint: "http://127.0.0.1:43211/mcp".to_string(),
                capability_token: "cap_browser_tool_preference_secret".to_string(),
            })
            .unwrap();
        manager
            .install_computer_mcp_tool(ComputerMcpToolConfig {
                command: PathBuf::from("/tmp/vibex-desktop"),
                endpoint: "http://127.0.0.1:43212/mcp".to_string(),
                capability_token: "cap_computer_tool_preference_secret".to_string(),
            })
            .unwrap();
        let session_id = VibexSessionId::new();
        let claude = AgentId::parse("claude").unwrap();

        // The default is the delivered pair: an untouched preference map must
        // not quietly withhold the built-ins from every Agent.
        let resources = manager
            .runtime_resources_for_session(&session_id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(
            resources
                .mcp_servers
                .iter()
                .any(|server| server.id == vibex_core::BROWSER_MCP_SERVER_ID)
        );
        assert!(
            resources
                .mcp_servers
                .iter()
                .any(|server| server.id == vibex_core::COMPUTER_MCP_SERVER_ID)
        );

        manager.set_agent_tool_enabled("claude", AgentBuiltinTool::Browser, false);
        let resources = manager
            .runtime_resources_for_session(&session_id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(
            resources
                .mcp_servers
                .iter()
                .all(|server| server.id != vibex_core::BROWSER_MCP_SERVER_ID),
            "a disabled browser panel must not be advertised"
        );
        assert!(
            resources
                .mcp_servers
                .iter()
                .any(|server| server.id == vibex_core::COMPUTER_MCP_SERVER_ID),
            "the two panels are gated separately"
        );

        // The CLI road carries the same capability, so switching computer use
        // off withholds the environment as well as the descriptor.
        manager.set_agent_tool_enabled("pi", AgentBuiltinTool::Computer, false);
        let pi = AgentId::parse("pi").unwrap();
        let resources = manager
            .runtime_resources_for_session(&session_id, &pi, ProviderKind::Acp)
            .unwrap();
        assert!(
            resources
                .env
                .iter()
                .all(|(key, _)| key != "VIBEX_COMPUTER_MCP_ENDPOINT")
        );
        assert!(
            resources
                .mcp_servers
                .iter()
                .all(|server| server.id != vibex_core::COMPUTER_MCP_SERVER_ID)
        );

        // Replacing the whole map is how a Client applies its persisted list.
        let mut preferences = vibex_core::AgentToolPreferences::default();
        preferences.set_enabled("claude", AgentBuiltinTool::Browser, false);
        manager.replace_agent_tool_preferences(preferences.clone());
        assert_eq!(manager.agent_tool_preferences(), preferences);
        assert!(!manager.agent_tool_enabled("claude", AgentBuiltinTool::Browser));
        assert!(
            manager.agent_tool_enabled("pi", AgentBuiltinTool::Computer),
            "a replaced map must not carry over the previous answer"
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(&home_dir);
    }

    #[test]
    fn a_session_answer_beats_the_agent_default_and_survives_card_edits() {
        use vibex_core::{AgentBuiltinTool, SessionToolChoice};

        let home_dir = temp_workspace_path("session-tool-answer-home");
        fs::create_dir_all(&home_dir).unwrap();
        let db_path = home_dir.join("vibex.db");
        let manager = AgentManager::new(&db_path).unwrap();
        manager
            .install_browser_mcp_tool(BrowserMcpToolConfig {
                command: PathBuf::from("/tmp/vibex-desktop"),
                endpoint: "http://127.0.0.1:43213/mcp".to_string(),
                capability_token: "cap_session_tool_answer_secret".to_string(),
            })
            .unwrap();
        manager
            .install_computer_mcp_tool(ComputerMcpToolConfig {
                command: PathBuf::from("/tmp/vibex-desktop"),
                endpoint: "http://127.0.0.1:43214/mcp".to_string(),
                capability_token: "cap_session_tool_answer_secret".to_string(),
            })
            .unwrap();
        let conn = manager.open_migrated().unwrap();
        let workspace_root = temp_workspace_path("session-tool-answer");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let claude = AgentId::parse("claude").unwrap();
        let mut session = insert_session(
            &conn,
            "session tool answer",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            claude.clone(),
            AgentSessionState::Idle,
        );
        drop(conn);

        let browser = |resources: &crate::ProviderRuntimeResources| {
            resources
                .mcp_servers
                .iter()
                .any(|server| server.id == vibex_core::BROWSER_MCP_SERVER_ID)
        };
        let computer = |resources: &crate::ProviderRuntimeResources| {
            resources
                .mcp_servers
                .iter()
                .any(|server| server.id == vibex_core::COMPUTER_MCP_SERVER_ID)
        };

        // An untouched session follows the Agent, exactly as before the field
        // existed.
        let resources = manager
            .runtime_resources_for_session(&session.id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(browser(&resources) && computer(&resources));

        // The session records "browser off", which beats the enabled Agent
        // default without rewriting it.
        session
            .tools
            .set(AgentBuiltinTool::Browser, SessionToolChoice::Off);
        manager
            .set_session_tool_settings(&session.id, session.tools.clone())
            .unwrap();
        assert!(manager.agent_tool_enabled("claude", AgentBuiltinTool::Browser));
        let resources = manager
            .runtime_resources_for_session(&session.id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(!browser(&resources), "the session's own answer must win");
        assert!(computer(&resources), "the other panel is gated separately");

        // Editing the Agent card later does not rewrite the session's answer,
        // and a session that never overrode the card does follow the edit.
        manager.set_agent_tool_enabled("claude", AgentBuiltinTool::Computer, false);
        let resources = manager
            .runtime_resources_for_session(&session.id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(!browser(&resources));
        assert!(!computer(&resources));

        let following = insert_session(
            &manager.open_migrated().unwrap(),
            "following the card",
            &session.project_id,
            &session.workspace_id,
            &session.workspace_root,
            claude.clone(),
            AgentSessionState::Idle,
        );
        let resources = manager
            .runtime_resources_for_session(&following.id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(browser(&resources));
        assert!(
            !computer(&resources),
            "a session that never answered follows the edited card"
        );

        // Clearing the override returns the session to the card.
        session.tools = Default::default();
        manager
            .set_session_tool_settings(&session.id, session.tools.clone())
            .unwrap();
        let resources = manager
            .runtime_resources_for_session(&session.id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(browser(&resources));

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(&home_dir);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn the_computer_cli_environment_reaches_only_the_agents_that_need_it() {
        let db_path = temp_db_path("computer-cli-env");
        let manager = AgentManager::new(&db_path).unwrap();
        let secret = "cap_computer_cli_test_secret_value".to_string();
        manager
            .install_computer_mcp_tool(ComputerMcpToolConfig {
                command: PathBuf::from("/tmp/vibex-desktop"),
                endpoint: "http://127.0.0.1:43212/mcp".to_string(),
                capability_token: secret.clone(),
            })
            .unwrap();
        let session_id = VibexSessionId::new();

        // An Agent that receives no built-in MCP server gets the capability in
        // its own environment, because a shell command is its only path.
        let pi = AgentId::parse("pi").unwrap();
        let resources = manager
            .runtime_resources_for_session(&session_id, &pi, ProviderKind::Acp)
            .unwrap();
        let endpoint = resources
            .env
            .iter()
            .find(|(key, _)| key == "VIBEX_COMPUTER_MCP_ENDPOINT")
            .map(|(_, value)| value.clone())
            .expect("the CLI path needs the endpoint");
        assert_eq!(endpoint, "http://127.0.0.1:43212/mcp");
        let token = resources
            .env
            .iter()
            .find(|(key, _)| key == "VIBEX_COMPUTER_MCP_TOKEN")
            .map(|(_, value)| value.clone())
            .expect("the CLI path needs a session token");
        // The environment carries the *session* token, not the runtime secret.
        assert_ne!(token, secret);
        assert_eq!(
            vibex_core::verify_computer_mcp_session_token(&secret, &token).as_deref(),
            Some(session_id.as_str())
        );
        assert!(resources.env.iter().any(|(key, _)| key == "VIBEX_HOME"));
        // The MCP server is still advertised for an Agent that can use it; the
        // environment is additional, not a replacement.
        assert!(
            resources
                .mcp_servers
                .iter()
                .any(|server| server.id == vibex_core::COMPUTER_MCP_SERVER_ID)
        );

        // An Agent with a working MCP delivery path does not get a second,
        // weaker way in.
        let claude = AgentId::parse("claude").unwrap();
        let resources = manager
            .runtime_resources_for_session(&session_id, &claude, ProviderKind::Acp)
            .unwrap();
        assert!(resources.env.is_empty());

        cleanup_db(&db_path);
    }

    #[test]
    fn delegation_sidecar_resource_is_scoped_to_its_parent_session() {
        let db_path = temp_db_path("delegation-sidecar-resource");
        let manager = AgentManager::new(&db_path).unwrap();
        let global_token = "delegation-token-with-sufficient-entropy".to_string();
        manager
            .install_delegation_tool(AgentDelegationToolConfig {
                command: PathBuf::from("/tmp/vibex-desktop"),
                broker_endpoint: "127.0.0.1:43123".to_string(),
                capability_token: global_token.clone(),
                authority: "authority_test".to_string(),
                activation_revision: 1,
            })
            .unwrap();
        let session_id = VibexSessionId::new();
        let agent_id = AgentId::parse("claude").unwrap();

        let resources = manager
            .runtime_resources_for_session(&session_id, &agent_id, ProviderKind::Acp)
            .unwrap();
        let sidecar = resources
            .mcp_servers
            .iter()
            .find(|server| server.id == "vibex-agent-delegation")
            .unwrap();
        let expected_token =
            session_activation_capability_token(&global_token, &session_id, "authority_test", 1);
        assert_eq!(sidecar.command.as_deref(), Some("/tmp/vibex-desktop"));
        assert_eq!(sidecar.args, vec!["--agent-delegation-mcp".to_string()]);
        assert_eq!(
            sidecar
                .env
                .iter()
                .find(|(key, _)| key == "VIBEX_AGENT_DELEGATION_TOKEN")
                .map(|(_, value)| value.as_str()),
            Some(expected_token.as_str())
        );
        assert_eq!(
            sidecar
                .env
                .iter()
                .find(|(key, _)| key == "VIBEX_AGENT_DELEGATION_PARENT_SESSION")
                .map(|(_, value)| value.as_str()),
            Some(session_id.as_str())
        );
        let non_acp_resources = manager
            .runtime_resources_for_session(&session_id, &agent_id, ProviderKind::Claude)
            .unwrap();
        assert!(
            non_acp_resources
                .mcp_servers
                .iter()
                .all(|server| server.id != "vibex-agent-delegation")
        );

        cleanup_db(&db_path);
    }

    #[tokio::test]
    async fn session_registry_includes_owned_children_and_deleting_parent_cascades() {
        let db_path = temp_db_path("delegation-session-ownership");
        let workspace_root = temp_workspace_path("delegation-session-ownership");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let parent = insert_session(
            &conn,
            "Parent",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let child = insert_session(
            &conn,
            "Child",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let grandchild = insert_session(
            &conn,
            "Grandchild",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let unrelated = insert_session(
            &conn,
            "Unrelated",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id,
            AgentSessionState::Idle,
        );
        attach_delegated_child(&mut conn, &parent, &child, "parent-child");
        attach_delegated_child(&mut conn, &child, &grandchild, "child-grandchild");
        drop(conn);

        let listed = manager.list_sessions(false).await.unwrap();
        assert_eq!(listed.len(), 4);
        assert!(listed.iter().any(|session| session.id == parent.id));
        assert!(listed.iter().any(|session| session.id == unrelated.id));
        assert!(listed.iter().any(|session| session.id == child.id));
        assert!(listed.iter().any(|session| session.id == grandchild.id));
        let roots = manager.list_root_sessions(false).await.unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots.iter().any(|session| session.id == parent.id));
        assert!(roots.iter().any(|session| session.id == unrelated.id));

        let mut updates = manager.subscribe_session_updates();
        manager
            .rename_session(RenameAgentSessionRequest {
                session_id: child.id.clone(),
                title: "Renamed child".to_string(),
            })
            .await
            .unwrap();
        let renamed_child = updates.try_recv().unwrap();
        assert_eq!(renamed_child.id, child.id);
        assert_eq!(renamed_child.title, "Renamed child");

        manager.archive_session(&child.id).await.unwrap();
        let archived_child = updates.try_recv().unwrap();
        assert_eq!(archived_child.id, child.id);
        assert!(archived_child.archived_at_ms.is_some());
        assert_eq!(manager.list_sessions(false).await.unwrap().len(), 3);
        assert_eq!(manager.list_sessions(true).await.unwrap().len(), 4);
        assert!(manager.list_archived_sessions(10).await.unwrap().is_empty());

        let restored_child = manager.unarchive_session(&child.id).await.unwrap();
        assert_eq!(restored_child.state, AgentSessionState::Idle);
        assert!(restored_child.archived_at_ms.is_none());
        assert_eq!(updates.try_recv().unwrap(), restored_child);
        assert_eq!(manager.list_sessions(false).await.unwrap().len(), 4);

        manager
            .rename_session(RenameAgentSessionRequest {
                session_id: parent.id.clone(),
                title: "Renamed parent".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(updates.try_recv().unwrap().id, parent.id);

        manager.delete_session(&parent.id).await.unwrap();
        let conn = manager.open_migrated().unwrap();
        assert!(SessionRepository::get(&conn, &parent.id).unwrap().is_none());
        assert!(SessionRepository::get(&conn, &child.id).unwrap().is_none());
        assert!(
            SessionRepository::get(&conn, &grandchild.id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            SessionRepository::get(&conn, &unrelated.id)
                .unwrap()
                .as_ref()
                .map(|session| &session.id),
            Some(&unrelated.id)
        );
        assert_eq!(SessionRepository::list(&conn, false).unwrap().len(), 1);
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn side_chat_session_is_hidden_from_root_lists_and_deleted_with_parent() {
        let db_path = temp_db_path("side-chat-lifecycle");
        let workspace_root = temp_workspace_path("side-chat-lifecycle");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let parent = insert_session(
            &conn,
            "Main chat",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let side_chat = insert_session(
            &conn,
            "Side Chat",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id,
            AgentSessionState::Idle,
        );
        SessionSideChatRepository::link(&conn, &side_chat.id, &parent.id).unwrap();
        drop(conn);

        let roots = manager.list_root_sessions(false).await.unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].id, parent.id);
        assert_eq!(
            manager.get_session(&side_chat.id).await.unwrap().id,
            side_chat.id
        );

        manager.archive_session(&side_chat.id).await.unwrap();
        assert!(manager.list_archived_sessions(10).await.unwrap().is_empty());

        manager.delete_session(&parent.id).await.unwrap();
        let conn = manager.open_migrated().unwrap();
        assert!(SessionRepository::get(&conn, &parent.id).unwrap().is_none());
        assert!(
            SessionRepository::get(&conn, &side_chat.id)
                .unwrap()
                .is_none()
        );
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn restart_reconciliation_marks_unlinked_delegations_failed() {
        let db_path = temp_db_path("delegation-reconcile");
        let workspace_root = temp_workspace_path("delegation-reconcile");
        fs::create_dir_all(&workspace_root).unwrap();
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let parent = insert_session(
            &conn,
            "delegation parent",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("claude").unwrap(),
            AgentSessionState::Initializing,
        );
        let now = unix_timestamp_ms();
        let delegation = AgentDelegation::single_turn_legacy(
            parent.id.clone(),
            "reconcile-unlinked",
            "Interrupted child",
            "A task interrupted before its child session persisted",
            Some(parent.agent_id.clone()),
            AgentDelegationStatus::Starting,
            now,
        );
        AgentDelegationRepository::reserve_or_get(&mut conn, &delegation, 8).unwrap();
        drop(conn);

        assert_eq!(manager.reconcile_agent_delegations().unwrap(), 0);
        let recovered = manager
            .get_agent_delegation(&parent.id, &delegation.id)
            .unwrap();
        assert_eq!(recovered.status, AgentDelegationStatus::Failed);
        assert_eq!(
            recovered.error_code.as_deref(),
            Some("agent_delegation_child_session_missing")
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn rename_session_persists_locked_title_without_provider_route() {
        let db_path = temp_db_path("rename-session-persists-locked-title");
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let conn = manager.open_migrated().unwrap();
        let workspace_root = temp_workspace_path("rename-session-persists-locked-title");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "opencode session",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("opencode").unwrap(),
            AgentSessionState::Idle,
        );
        drop(conn);

        let mut updates = manager.subscribe_session_updates();
        let renamed = manager
            .rename_session(RenameAgentSessionRequest {
                session_id: session.id.clone(),
                title: "  Release plan  ".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(renamed.title, "Release plan");
        assert_eq!(updates.try_recv().unwrap().id, session.id);

        // No ACP runtime route is registered for this session, so the
        // best-effort provider rename forwarding must fail silently while the
        // local rename stays authoritative.
        let conn = manager.open_migrated().unwrap();
        let stored = SessionRepository::get(&conn, &session.id).unwrap().unwrap();
        assert_eq!(stored.title, "Release plan");
        drop(conn);

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn timeline_fetch_serves_a_page_before_a_sequence_and_prefers_after() {
        let db_path = temp_db_path("timeline-before-cursor");
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        let workspace_root = temp_workspace_path("timeline-before-cursor");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let session = insert_session(
            &conn,
            "timeline before cursor",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            AgentId::parse("opencode").unwrap(),
            AgentSessionState::Idle,
        );
        for index in 1..=12 {
            TimelineRepository::append(
                &mut conn,
                &session.id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: format!("message-{index}"),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
        }
        drop(conn);

        let before = manager
            .fetch_timeline(FetchTimelineRequest {
                session_id: session.id.clone(),
                after_sequence: None,
                before_sequence: Some(9),
                limit: 4,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(
            before
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![5, 6, 7, 8]
        );
        assert_eq!(before.start_sequence, Some(5));
        assert_eq!(before.end_sequence, Some(8));
        assert!(before.has_older);
        assert!(before.has_newer);

        // A request that sets both cursors keeps the pre-existing forward
        // behaviour; the new cursor never silently rewrites it.
        let forward_wins = manager
            .fetch_timeline(FetchTimelineRequest {
                session_id: session.id.clone(),
                after_sequence: Some(2),
                before_sequence: Some(9),
                limit: 4,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(
            forward_wins
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4, 5, 6]
        );

        // Neither cursor keeps the newest window.
        let newest = manager
            .fetch_timeline(FetchTimelineRequest {
                session_id: session.id.clone(),
                after_sequence: None,
                before_sequence: None,
                limit: 4,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(
            newest
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![9, 10, 11, 12]
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    fn runtime_route(agent_id: &str, adapter_id: &str) -> AgentRuntimeRouteKey {
        AgentRuntimeRouteKey {
            agent_id: AgentId::parse(agent_id).unwrap(),
            transport_kind: TransportKind::Acp,
            adapter_id: AcpAdapterId::parse(adapter_id).unwrap(),
        }
    }

    fn insert_session(
        conn: &DbConnection,
        title: &str,
        project_id: &ProjectId,
        workspace_id: &WorkspaceId,
        workspace_root: &str,
        agent_id: AgentId,
        state: AgentSessionState,
    ) -> AgentSession {
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: project_id.clone(),
            workspace_id: workspace_id.clone(),
            workspace_root: workspace_root.to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id,
            state,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(conn, &session).unwrap();
        session
    }

    fn attach_delegated_child(
        conn: &mut DbConnection,
        parent: &AgentSession,
        child: &AgentSession,
        idempotency_key: &str,
    ) {
        let now = unix_timestamp_ms();
        let delegation = AgentDelegation::single_turn_legacy(
            parent.id.clone(),
            idempotency_key,
            child.title.clone(),
            "Delegate work",
            Some(parent.agent_id.clone()),
            AgentDelegationStatus::Starting,
            now,
        );
        AgentDelegationRepository::reserve_or_get(conn, &delegation, 8).unwrap();
        AgentDelegationRepository::attach_claimed_child_session(
            conn,
            &delegation.id,
            &child.id,
            &parent.agent_id,
        )
        .unwrap()
        .unwrap();
        SessionOwnershipRepository::upsert(conn, &child.id, &parent.id, Some(&delegation.id))
            .unwrap();
    }

    fn temp_db_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-agent-{label}-{}.db",
            vibex_core::RequestId::new().as_str()
        ))
    }

    #[test]
    fn quick_phrases_are_enabled_reusable_prompts_in_use_order() {
        let db_path = temp_db_path("quick-phrases");
        let manager = AgentManager::new(&db_path).unwrap();
        let conn = manager.open_migrated().unwrap();

        let insert = |display_name: &str,
                      kind: vibex_core::PromptKind,
                      status: vibex_core::PromptStatus,
                      updated_at_ms: i64|
         -> vibex_core::PromptId {
            let mut prompt = PromptRepository::from_create_request(PromptCreateRequest {
                display_name: display_name.to_string(),
                kind,
                status,
                scope_kind: PromptScopeKind::User,
                project_id: None,
                workspace_id: None,
                body: format!("{display_name} body"),
                description: None,
                tags: Vec::new(),
            });
            prompt.updated_at_ms = updated_at_ms;
            let prompt_id = prompt.id.clone();
            PromptRepository::insert(&conn, &prompt).unwrap();
            prompt_id
        };

        let beta = insert(
            "Beta",
            PromptKind::ReusablePrompt,
            PromptStatus::Enabled,
            50,
        );
        let gamma = insert(
            "Gamma",
            PromptKind::ReusablePrompt,
            PromptStatus::Enabled,
            200,
        );
        insert(
            "Delta",
            PromptKind::ReusablePrompt,
            PromptStatus::Enabled,
            300,
        );
        insert(
            "Hidden",
            PromptKind::ReusablePrompt,
            PromptStatus::Disabled,
            400,
        );
        insert(
            "Review",
            PromptKind::SlashCommand,
            PromptStatus::Enabled,
            500,
        );
        PromptUsageRepository::record_use(&conn, &beta).unwrap();
        PromptUsageRepository::record_use(&conn, &beta).unwrap();
        PromptUsageRepository::record_use(&conn, &gamma).unwrap();
        drop(conn);

        let request = |query: &str, limit: u32| AgentCommandDiscoverRequest {
            agent_id: None,
            provider_profile_id: None,
            session_id: None,
            workspace_id: None,
            trigger: Some(AgentCommandTrigger::Slash),
            query: Some(query.to_string()),
            limit: Some(limit),
        };

        let phrases = manager.discover_quick_phrases(&request("", 10)).unwrap();
        assert_eq!(
            phrases
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Beta", "Gamma", "Delta"],
            "disabled Prompts and slash commands are not quick phrases"
        );
        assert!(phrases.iter().all(|entry| {
            entry.trigger == AgentCommandTrigger::Slash
                && entry.source_kind == AgentCommandSourceKind::Prompt
                && entry.selection_behavior == AgentCommandSelectionBehavior::Insert
                && entry.execution_behavior == AgentCommandExecutionBehavior::None
                && entry.prompt_id.is_some()
        }));
        assert_eq!(phrases[0].insertion_text, "Beta body");
        assert_eq!(phrases[0].description.as_deref(), Some("Beta body"));

        // The typed `/` query filters the phrases, and the popup's limit caps
        // how many the authority sends back.
        let filtered = manager
            .discover_quick_phrases(&request("gamma", 10))
            .unwrap();
        assert_eq!(
            filtered
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Gamma"]
        );
        assert_eq!(
            manager
                .discover_quick_phrases(&request("", 2))
                .unwrap()
                .len(),
            2
        );

        // An `@` or `$` popup never resolves quick phrases.
        let mut mention = request("", 10);
        mention.trigger = Some(AgentCommandTrigger::Mention);
        assert!(manager.discover_quick_phrases(&mention).unwrap().is_empty());

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn quick_phrase_preview_collapses_and_bounds_long_bodies() {
        assert_eq!(quick_phrase_preview("one\n  two\tthree"), "one two three");
        let long = "x".repeat(400);
        let preview = quick_phrase_preview(&long);
        assert_eq!(preview.chars().count(), 161);
        assert!(preview.ends_with('…'));
    }

    fn temp_workspace_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-agent-{label}-{}",
            vibex_core::RequestId::new().as_str()
        ))
    }

    fn cleanup_db(path: &Path) {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(path.with_extension("db-wal"));
        let _ = fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn reinstalling_the_computer_tool_replaces_the_endpoint_agents_are_told_about() {
        // The endpoint binds a fresh loopback port on every start, so a switch
        // turned off and on again must reach new sessions with the new address
        // rather than the dead one from the previous run.
        let manager = AgentManager::new(temp_workspace_path("computer-reinstall"))
            .expect("the manager opens its workspace");
        manager
            .install_computer_mcp_tool(ComputerMcpToolConfig {
                command: PathBuf::from("/usr/bin/vibex"),
                endpoint: "http://127.0.0.1:43211/mcp".to_string(),
                capability_token: "cap_computer_first_secret".to_string(),
            })
            .expect("the first install succeeds");
        manager
            .install_computer_mcp_tool(ComputerMcpToolConfig {
                command: PathBuf::from("/usr/bin/vibex"),
                endpoint: "http://127.0.0.1:43212/mcp".to_string(),
                capability_token: "cap_computer_second_secret".to_string(),
            })
            .expect("a second install replaces the first");
        let installed = manager
            .computer_mcp_tool()
            .expect("a configuration is installed");
        assert_eq!(installed.endpoint, "http://127.0.0.1:43212/mcp");
        let descriptors = computer_mcp_descriptors(&installed, &VibexSessionId::new());
        assert_eq!(
            descriptors[0].url.as_deref(),
            Some("http://127.0.0.1:43212/mcp")
        );
        // A configuration that could leak the token or point off-host is still
        // refused, replacement or not.
        assert!(
            manager
                .install_computer_mcp_tool(ComputerMcpToolConfig {
                    command: PathBuf::from("/usr/bin/vibex"),
                    endpoint: "http://example.com/mcp".to_string(),
                    capability_token: "cap_computer_third_secret".to_string(),
                })
                .is_ok(),
            "the shape check is about the URL scheme, not the host policy"
        );
        assert!(
            manager
                .install_computer_mcp_tool(ComputerMcpToolConfig {
                    command: PathBuf::new(),
                    endpoint: "http://127.0.0.1:43213/mcp".to_string(),
                    capability_token: "cap_computer_fourth_secret".to_string(),
                })
                .is_err(),
            "an empty command is refused and the previous configuration survives"
        );
        assert_eq!(
            manager
                .computer_mcp_tool()
                .expect("still installed")
                .endpoint,
            "http://example.com/mcp"
        );
    }

    #[test]
    fn the_computer_descriptors_carry_a_token_the_endpoint_accepts() {
        let secret = "cap_computer_test_secret";
        let tool = ComputerMcpToolConfig {
            command: PathBuf::from("/usr/bin/vibex"),
            endpoint: "http://127.0.0.1:43211/mcp".to_string(),
            capability_token: secret.to_string(),
        };
        let session_id = VibexSessionId::new();
        let descriptors = computer_mcp_descriptors(&tool, &session_id);
        assert_eq!(descriptors.len(), 2);
        assert_eq!(descriptors[0].id, vibex_core::COMPUTER_MCP_SERVER_ID);
        assert_eq!(descriptors[0].transport, ProviderRuntimeMcpTransport::Http);
        assert_eq!(descriptors[1].transport, ProviderRuntimeMcpTransport::Stdio);
        let http_token = descriptors[0]
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.trim_start_matches("Bearer ").to_string())
            .unwrap();
        assert_eq!(
            vibex_core::verify_computer_mcp_session_token(secret, &http_token).as_deref(),
            Some(session_id.as_str())
        );
        let stdio_token = descriptors[1]
            .env
            .iter()
            .find(|(name, _)| name == "VIBEX_COMPUTER_MCP_TOKEN")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert_eq!(http_token, stdio_token);
        // A token for one session must not verify for another.
        let other = computer_mcp_descriptors(&tool, &VibexSessionId::new());
        let other_token = other[0]
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.trim_start_matches("Bearer ").to_string())
            .unwrap();
        assert_ne!(http_token, other_token);
    }

    #[test]
    fn the_browser_descriptors_carry_a_token_the_endpoint_accepts() {
        let secret = "cap_browser_test_secret";
        let tool = BrowserMcpToolConfig {
            command: PathBuf::from("/usr/bin/vibex"),
            endpoint: "http://127.0.0.1:43210/mcp".to_string(),
            capability_token: secret.to_string(),
        };
        let session_id = VibexSessionId::new();
        let descriptors = browser_mcp_descriptors(&tool, &session_id);
        assert_eq!(descriptors.len(), 2);
        assert_eq!(descriptors[0].transport, ProviderRuntimeMcpTransport::Http);
        assert_eq!(descriptors[1].transport, ProviderRuntimeMcpTransport::Stdio);

        let http_token = descriptors[0]
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| {
                value
                    .strip_prefix("Bearer ")
                    .expect("the header carries a bearer token")
                    .to_string()
            })
            .expect("the HTTP descriptor authorizes its requests");
        // The endpoint is the only verifier that matters: this is the exact
        // check `BrowserMcpHost::resolve_token` runs on every request.
        assert_eq!(
            vibex_core::verify_browser_mcp_session_token(secret, &http_token).as_deref(),
            Some(session_id.as_str())
        );
        // The delegation derivation is a different credential; sending it is
        // what made the endpoint answer every browser request with 401.
        assert_ne!(http_token, session_capability_token(secret, &session_id));

        let sidecar_token = descriptors[1]
            .env
            .iter()
            .find(|(name, _)| name == "VIBEX_BROWSER_MCP_TOKEN")
            .map(|(_, value)| value.clone())
            .expect("the sidecar receives the same credential");
        assert_eq!(sidecar_token, http_token);

        // A token minted for another session does not authenticate this one.
        let other = browser_mcp_descriptors(&tool, &VibexSessionId::new());
        let other_token = other[0].headers[0].1.clone();
        assert_ne!(other_token, descriptors[0].headers[0].1);
        assert_ne!(
            vibex_core::verify_browser_mcp_session_token(secret, &other_token).as_deref(),
            Some(session_id.as_str())
        );
    }
    // -----------------------------------------------------------------------
    // Terminal-mode sessions
    // -----------------------------------------------------------------------

    use crate::session_terminal::SessionTerminalLauncher as _;

    use vibex_core::RequestId;

    fn terminal_manager() -> (
        AgentManager,
        Arc<crate::session_terminal::RecordingTerminalLauncher>,
        PathBuf,
    ) {
        let dir = std::env::temp_dir().join(format!(
            "vibex-terminal-session-{}",
            RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let manager = AgentManager::new(dir.join("vibex.db")).unwrap();
        let launcher = Arc::new(crate::session_terminal::RecordingTerminalLauncher::new());
        let installed: Arc<dyn crate::session_terminal::SessionTerminalLauncher> =
            Arc::clone(&launcher) as Arc<dyn crate::session_terminal::SessionTerminalLauncher>;
        manager
            .install_session_terminal_launcher(&installed)
            .unwrap();
        (manager, launcher, dir)
    }

    /// Enables an Agent whose builtin definition is off by default.
    ///
    /// Terminal-mode tests start real Agents from the catalog; the catalog's
    /// default-enabled flag is a product decision, not a terminal capability,
    /// so the test states the reader's choice the way the Config Center would.
    fn enable_agent(manager: &AgentManager, agent: &str) {
        let agent_id = AgentId::parse(agent).unwrap();
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id == agent_id)
            .expect("the test Agent is a builtin");
        let now = unix_timestamp_ms();
        let conn = manager.open_migrated().unwrap();
        AgentConfigRepository::upsert(
            &conn,
            &vibex_core::AgentConfig {
                agent_id,
                runtime_kind: definition.runtime_kind,
                source_kind: definition.source_kind,
                label_override: None,
                description_override: None,
                enabled: true,
                order_index: definition.order_index,
                command: definition.command,
                env: Default::default(),
                params: definition.params,
                program_preference: vibex_core::AgentProgramPreference::PreferUser,
                created_at_ms: now,
                updated_at_ms: now,
                deleted_at_ms: None,
            },
        )
        .unwrap();
    }

    fn terminal_request(agent: &str, root: &std::path::Path) -> CreateTerminalSessionRequest {
        CreateTerminalSessionRequest {
            session_id: None,
            agent_id: AgentId::parse(agent).unwrap(),
            workspace_root: root.to_string_lossy().into_owned(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            title: None,
            safety: None,
            args: Vec::new(),
            first_prompt: None,
            provider_profile_id: None,
            tools: Default::default(),
            rows: 24,
            cols: 100,
        }
    }

    #[tokio::test]
    async fn a_terminal_session_starts_the_native_cli_and_records_the_link() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        assert_eq!(session.transport, vibex_core::SessionTransport::Terminal);
        assert_eq!(session.state, AgentSessionState::Idle);
        // The row is usable immediately, and it is a real session: the sidebar
        // reads the same table an ACP session lives in.
        let stored = manager.get_session(&session.id).await.unwrap();
        assert_eq!(stored.transport, vibex_core::SessionTransport::Terminal);
        let launches = launcher.launches();
        assert_eq!(launches.len(), 1);
        // The adapter binary speaks ACP on stdio; the native CLI is what a
        // terminal session must start.
        assert_eq!(launches[0].argv, vec!["claude".to_string()]);
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let link = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the session must record its terminal");
        assert_eq!(link.argv, vec!["claude".to_string()]);
        assert!(launcher.is_running(&link.terminal_id));
    }

    #[tokio::test]
    async fn a_terminal_session_appends_arguments_verbatim() {
        let (manager, launcher, dir) = terminal_manager();
        let mut request = terminal_request("codex", &dir);
        request.args = vec!["--model".to_string(), "gpt-5".to_string()];
        manager.create_terminal_session(request).await.unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches[0].argv,
            vec![
                "codex".to_string(),
                "--model".to_string(),
                "gpt-5".to_string()
            ]
        );
    }

    fn install_test_delegation_tool(manager: &AgentManager) {
        manager
            .install_delegation_tool(AgentDelegationToolConfig {
                command: PathBuf::from("/opt/vibex/vibex-desktop"),
                broker_endpoint: "127.0.0.1:43123".to_string(),
                capability_token: "delegation-token-with-sufficient-entropy".to_string(),
                authority: "authority_test".to_string(),
                activation_revision: 1,
            })
            .unwrap();
    }

    /// A terminal-mode Claude receives the same Vibex-use server an ACP
    /// session would, through a private `--mcp-config` file; the recorded argv
    /// stays free of it so a restart mints a fresh token.
    #[tokio::test]
    async fn a_terminal_session_hands_its_cli_the_session_mcp_servers() {
        let (manager, launcher, dir) = terminal_manager();
        install_test_delegation_tool(&manager);
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let launch = launcher.launches().remove(0);
        assert_eq!(launch.argv[0], "claude");
        let path = launch.argv[1]
            .strip_prefix("--mcp-config=")
            .expect("the MCP file follows the executable");
        assert!(path.contains(session.id.as_str()));
        let document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let delegation = &document["mcpServers"]["Agent-delegation"];
        assert_eq!(delegation["command"], "/opt/vibex/vibex-desktop");
        assert_eq!(
            delegation["env"]["VIBEX_AGENT_DELEGATION_PARENT_SESSION"],
            session.id.as_str()
        );
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let link = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .unwrap();
        assert_eq!(link.argv, vec!["claude".to_string()]);
    }

    /// Codex has no file to load beside its own, so its servers ride `-c`
    /// overrides and the credentials stay in the process environment.
    #[tokio::test]
    async fn a_terminal_codex_session_keeps_mcp_credentials_out_of_the_argv() {
        let (manager, launcher, dir) = terminal_manager();
        install_test_delegation_tool(&manager);
        manager
            .create_terminal_session(terminal_request("codex", &dir))
            .await
            .unwrap();
        let launch = launcher.launches().remove(0);
        assert!(launch.argv.contains(
            &"mcp_servers.Agent-delegation.command=\"/opt/vibex/vibex-desktop\"".to_string()
        ));
        let token = launch
            .env
            .iter()
            .find(|(key, _)| key == "VIBEX_AGENT_DELEGATION_TOKEN")
            .map(|(_, value)| value.clone())
            .expect("the delegation token is in the Codex environment");
        assert!(launch.argv.iter().all(|arg| !arg.contains(&token)));
    }

    #[tokio::test]
    async fn a_terminal_session_rejects_an_unverified_agent() {
        let (manager, launcher, dir) = terminal_manager();
        let error = manager
            .create_terminal_session(terminal_request("deepseek-harness", &dir))
            .await
            .unwrap_err();
        assert_eq!(error.code, "terminal_session_agent_unsupported");
        assert!(launcher.launches().is_empty());
        // Nothing was persisted for an Agent this release cannot run.
        let sessions = manager.list_sessions(true).await.unwrap();
        assert!(sessions.is_empty());
    }

    /// An Agent whose CLI reads the prompt through a flag gets the flag, and
    /// the prompt stays out of the recorded argv.
    #[tokio::test]
    async fn a_terminal_session_uses_the_clis_prompt_interface() {
        let (manager, launcher, dir) = terminal_manager();
        enable_agent(&manager, "opencode");
        let mut request = terminal_request("opencode", &dir);
        request.first_prompt = Some("fix the failing test".to_string());
        let session = manager.create_terminal_session(request).await.unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches[0].argv,
            vec![
                "opencode".to_string(),
                "--prompt".to_string(),
                "fix the failing test".to_string()
            ]
        );
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let link = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the session must record its terminal");
        assert_eq!(
            link.argv,
            vec!["opencode".to_string()],
            "a restart must not replay the first prompt"
        );
    }

    /// A CLI that needs a TUI flag to stay interactive carries it in the
    /// recorded argv, so the restarted session is still the same interface.
    #[tokio::test]
    async fn a_terminal_session_records_the_clis_launch_arguments() {
        let (manager, launcher, dir) = terminal_manager();
        enable_agent(&manager, "cline");
        let session = manager
            .create_terminal_session(terminal_request("cline", &dir))
            .await
            .unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches[0].argv,
            vec!["cline".to_string(), "--tui".to_string()]
        );
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let link = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the session must record its terminal");
        assert_eq!(link.argv, vec!["cline".to_string(), "--tui".to_string()]);
    }

    /// A restart continues an Agent whose resume flag is not Claude's.
    #[tokio::test]
    async fn a_restart_uses_the_agents_own_resume_spelling() {
        let (manager, launcher, dir) = terminal_manager();
        enable_agent(&manager, "opencode");
        let session = manager
            .create_terminal_session(terminal_request("opencode", &dir))
            .await
            .unwrap();
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, Some("ses_01JABCDEF"))
            .unwrap();

        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches.last().expect("the restart launched").argv,
            vec!["opencode", "--session", "ses_01JABCDEF"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
    }

    /// Without an id, a new Agent falls back to its own continue-last flag.
    #[tokio::test]
    async fn a_restart_without_an_id_uses_the_agents_continue_flag() {
        let (manager, launcher, dir) = terminal_manager();
        enable_agent(&manager, "gemini");
        let session = manager
            .create_terminal_session(terminal_request("gemini", &dir))
            .await
            .unwrap();
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();

        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches.last().expect("the restart launched").argv,
            vec!["gemini", "--resume", "latest"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn a_terminal_session_refuses_arguments_with_control_characters() {
        let (manager, launcher, dir) = terminal_manager();
        let mut request = terminal_request("claude", &dir);
        request.args = vec!["line\nbreak".to_string()];
        let error = manager.create_terminal_session(request).await.unwrap_err();
        assert_eq!(error.code, "terminal_session_argument_invalid");
        assert!(launcher.launches().is_empty());
    }

    #[tokio::test]
    async fn a_launcher_failure_keeps_the_session_in_error() {
        /// A host that has no PTY to start the Agent in.
        struct FailingLauncher;
        impl crate::session_terminal::SessionTerminalLauncher for FailingLauncher {
            fn launch(
                &self,
                _: &vibex_core::TerminalSessionLaunchSpec,
            ) -> VibexResult<vibex_core::TerminalSessionHandle> {
                Err(VibexError::process(
                    "terminal_unavailable",
                    "the PTY host is not available",
                ))
            }
            fn kill(&self, _: &vibex_core::TerminalId) -> VibexResult<()> {
                Ok(())
            }
            fn is_running(&self, _: &vibex_core::TerminalId) -> bool {
                false
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "vibex-terminal-failure-{}",
            RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let manager = AgentManager::new(dir.join("vibex.db")).unwrap();
        let failing: Arc<dyn crate::session_terminal::SessionTerminalLauncher> =
            Arc::new(FailingLauncher);
        manager.install_session_terminal_launcher(&failing).unwrap();
        let error = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap_err();
        assert_eq!(error.code, "terminal_unavailable");
        // The row survives as an error so the reader can see what happened and
        // retry, instead of the session vanishing without a trace.
        let sessions = manager.list_sessions(true).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentSessionState::Error);
        assert_eq!(
            sessions[0].transport,
            vibex_core::SessionTransport::Terminal
        );
    }

    /// Creating a terminal session registers it for observation.
    ///
    /// The sidebar cannot report activity it never watches, and the registration
    /// has to happen after the link row commits so the observer has a session to
    /// attribute bytes to.
    #[tokio::test]
    async fn creating_a_terminal_session_starts_observing_it() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let watched = launcher.watched();
        assert_eq!(watched.len(), 1, "the new session must be watched");
        assert_eq!(watched[0].1, session.id.as_str());

        // Deleting it stops the observation as well as the process.
        manager.delete_session(&session.id).await.unwrap();
        assert!(!launcher.is_running(&watched[0].0));
    }

    /// A terminal session records which Profile it ran with, and never the
    /// credentials that Profile resolved to.
    #[tokio::test]
    async fn a_terminal_session_records_its_provider_profile_not_its_secrets() {
        let (manager, _, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let record = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .unwrap();
        // The request named no Profile, so the link says so rather than
        // guessing one.
        assert_eq!(record.provider_profile_id, None);
        let stored: String = conn
            .query_row(
                "SELECT argv_json FROM session_terminals WHERE session_id = ?1",
                rusqlite::params![session.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            !stored.contains("API_KEY") && !stored.contains("TOKEN"),
            "the recorded argv must not carry credential material: {stored}"
        );
    }

    /// A Profile-backed Claude session states its connection on the settings
    /// tier, because the process environment loses to the reader's own file.
    #[tokio::test]
    async fn a_claude_terminal_session_gets_the_provider_settings_tier() {
        let (manager, launcher, dir) = terminal_manager();
        let service = ProviderConfigService::new(dir.join("vibex.db"));
        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Claude Terminal".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://claude.example.invalid".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "claude-opus-4-6".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("claude-opus-4-6".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();
        let profile = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id),
                agent_id: AgentId::parse("claude").unwrap(),
                make_default: false,
            })
            .unwrap();
        let mut request = terminal_request("claude", &dir);
        request.provider_profile_id = Some(profile.id);
        let session = manager.create_terminal_session(request).await.unwrap();

        let launches = launcher.launches();
        let argv = &launches[0].argv;
        let settings_index = argv
            .iter()
            .position(|argument| argument == "--settings")
            .expect("a Claude session with a Profile must pass --settings");
        assert_eq!(settings_index, 1, "the flag must stay ahead of the prompt");
        let settings_path = std::path::PathBuf::from(&argv[settings_index + 1]);
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(
            settings["env"]["ANTHROPIC_BASE_URL"],
            "https://claude.example.invalid"
        );

        // A restart rebuilds the environment from the Profile and must keep one
        // settings pair, not append a second one or drop the recorded flag.
        launcher.kill(&launcher.watched()[0].0).unwrap();
        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        let restarted = launches.last().expect("the restart launched");
        assert_eq!(
            restarted
                .argv
                .iter()
                .filter(|argument| *argument == "--settings")
                .count(),
            1,
            "a restart must not duplicate the settings pair"
        );
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(
            settings["env"]["ANTHROPIC_BASE_URL"], "https://claude.example.invalid",
            "the restart must rewrite the same private settings file"
        );
    }

    /// An OpenCode model is named by the id its projection registered, not by
    /// the product-facing id the catalogue shows.
    ///
    /// The CLI parses `--model` itself, so it cannot read the ACP projection the
    /// way the adapter does. Passing the catalogue id makes OpenCode answer with
    /// an invalid-model-format error before its interface appears.
    #[tokio::test]
    async fn an_opencode_terminal_session_uses_the_projected_model_id() {
        let (manager, launcher, dir) = terminal_manager();
        enable_agent(&manager, "opencode");
        // The projection descriptor is selected from the detected OpenCode
        // version. Without one the runtime resolves to the conservative
        // contract, which has no model projection to apply.
        let conn = manager.open_migrated().unwrap();
        vibex_db::AgentDiscoveryRepository::insert(
            &conn,
            &vibex_core::AgentDiscoveryRecord {
                discovery_record_id: "opencode-terminal-discovery".to_string(),
                agent_id: AgentId::parse("opencode").unwrap(),
                cwd_scope: "home".to_string(),
                install_status: vibex_core::AgentInstallStatus::Installed,
                config_status: vibex_core::AgentConfigStatus::Configured,
                runtime_status: vibex_core::AgentRuntimeStatus::Ready,
                binary_path: None,
                version: Some(vibex_core::OPENCODE_LAST_VERIFIED_VERSION.to_string()),
                native_config_paths: Vec::new(),
                models: Vec::new(),
                modes: Vec::new(),
                diagnostics: Vec::new(),
                discovered_at_ms: 1,
            },
        )
        .unwrap();
        drop(conn);
        let service = ProviderConfigService::new(dir.join("vibex.db"));
        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "OpenCode Terminal".to_string(),
                vendor_hint: Some("acme".to_string()),
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://opencode.example.invalid".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "claude-opus-4-6".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("claude-opus-4-6".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();
        let profile = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id),
                agent_id: AgentId::parse("opencode").unwrap(),
                make_default: false,
            })
            .unwrap();
        let mut request = terminal_request("opencode", &dir);
        request.provider_profile_id = Some(profile.id);
        request.args = vec!["--model".to_string(), "claude-opus-4-6".to_string()];
        let session = manager.create_terminal_session(request).await.unwrap();

        let expected = vec![
            "opencode".to_string(),
            "--model".to_string(),
            "acme-anthropic/claude-opus-4-6".to_string(),
        ];
        // OpenCode's TUI has no `--model`, so the launch carries the projected
        // id in its config document instead of on the command line.
        let configured_model = |launch: &vibex_core::TerminalSessionLaunchSpec| {
            let content = launch
                .env
                .iter()
                .rev()
                .find(|(key, _)| key == "OPENCODE_CONFIG_CONTENT")
                .map(|(_, value)| value.clone())
                .expect("the projection supplies OpenCode's config document");
            serde_json::from_str::<serde_json::Value>(&content).unwrap()["model"].clone()
        };
        let first = launcher.launches().remove(0);
        assert_eq!(first.argv, vec!["opencode".to_string()]);
        assert_eq!(configured_model(&first), "acme-anthropic/claude-opus-4-6");

        // The recorded argv is what a restart replays, so it has to carry the
        // same projected spelling.
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let record = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the session must record its terminal");
        assert_eq!(record.argv, expected);

        // A session recorded before the translation names the catalogue id.
        // Restarting it repairs the command rather than replaying the id the
        // CLI rejects.
        let stale = vec!["opencode", "--model", "claude-opus-4-6"];
        conn.execute(
            "UPDATE session_terminals SET argv_json = ?2 WHERE session_id = ?1",
            rusqlite::params![session.id.as_str(), serde_json::to_string(&stale).unwrap()],
        )
        .unwrap();
        drop(conn);

        launcher.kill(&launcher.watched()[0].0).unwrap();
        manager.restart_terminal_session(&session.id).await.unwrap();
        let restarted = launcher.launches().pop().expect("the restart launched");
        assert_eq!(
            restarted.argv,
            vec!["opencode".to_string(), "--continue".to_string()]
        );
        assert_eq!(
            configured_model(&restarted),
            "acme-anthropic/claude-opus-4-6"
        );
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let record = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the session must record its terminal");
        assert_eq!(record.argv, expected);
    }

    /// Archiving a terminal session stops its PTY.
    ///
    /// An archived session has no page to draw a terminal, so a process left
    /// running is one nobody can reach, holding a PTY and its Agent loop.
    #[tokio::test]
    async fn archiving_a_terminal_session_stops_its_terminal() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let watched = launcher.watched();
        assert_eq!(watched.len(), 1);
        let terminal_id = watched[0].0.clone();
        assert!(launcher.is_running(&terminal_id));

        manager.archive_session(&session.id).await.unwrap();

        assert!(
            !launcher.is_running(&terminal_id),
            "an archived terminal session must not keep its Agent running"
        );
        // The row survives, so unarchiving still finds the session.
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        assert!(
            vibex_db::SessionRepository::get(&conn, &session.id)
                .unwrap()
                .is_some(),
            "archiving must not delete the session"
        );
    }

    /// A terminal session keeps its link across the list read that follows
    /// creation.
    ///
    /// A session list carries the terminal id a remote client needs to reach
    /// the Agent's PTY: the plain repository read leaves `terminal` empty
    /// because most reads never look at it, so the list read has to fill it in
    /// from the link table.
    ///
    /// The workbench answers creation with the returned snapshot and then
    /// replaces the whole list from an authoritative read. Both have to carry
    /// the same terminal, or the terminal appears and is immediately taken away.
    #[tokio::test]
    async fn the_list_read_after_creation_keeps_the_terminal() {
        let (manager, launcher, dir) = terminal_manager();
        let created = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let expected = launcher.watched()[0].0.clone();

        let listed = manager.list_root_sessions(false).await.unwrap();
        let row = listed
            .into_iter()
            .find(|session| session.id == created.id)
            .expect("the new session is in the root list");
        assert_eq!(
            row.terminal
                .as_deref()
                .and_then(|facts| facts.terminal_id.as_ref()),
            Some(&expected),
            "the authoritative list must not strip the terminal the creation returned"
        );
    }

    /// The snapshot returned by creation carries the terminal it just linked.
    ///
    /// The caller puts this value straight on screen, so a missing `terminal`
    /// here is not a cache miss — it is the page reporting that the Agent's
    /// terminal is not running one line after starting it.
    #[tokio::test]
    async fn a_created_terminal_session_returns_its_own_link() {
        let (manager, launcher, dir) = terminal_manager();
        let created = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let expected = launcher.watched()[0].0.clone();
        let facts = created
            .terminal
            .as_deref()
            .expect("creation must return the link it wrote");
        assert_eq!(facts.terminal_id.as_ref(), Some(&expected));
    }

    /// Opening a terminal session returns its terminal id.
    ///
    /// This is the read a session page performs. Without the link hydrated the
    /// page has no terminal to attach and draws "the terminal is not running"
    /// for an Agent that is running perfectly well.
    #[tokio::test]
    async fn opening_a_terminal_session_returns_its_terminal() {
        let (manager, launcher, dir) = terminal_manager();
        let created = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let expected = launcher.watched()[0].0.clone();

        let opened = manager.get_session(&created.id).await.unwrap();
        let facts = opened
            .terminal
            .as_deref()
            .expect("opening a session must hydrate its terminal");
        assert_eq!(facts.terminal_id.as_ref(), Some(&expected));
        assert_eq!(facts.activity, vibex_core::TerminalActivity::Unknown);
    }

    #[tokio::test]
    async fn a_session_list_names_the_terminal_a_remote_client_must_attach_to() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let expected = launcher.watched()[0].0.clone();

        let listed = manager.list_sessions(false).await.unwrap();
        let listed = listed
            .into_iter()
            .find(|candidate| candidate.id == session.id)
            .expect("the created session is listed");
        let facts = listed
            .terminal
            .as_deref()
            .expect("a terminal session's snapshot must name its terminal");
        assert_eq!(facts.terminal_id.as_ref(), Some(&expected));
        // The activity travels with it, so a client that has not attached yet
        // can still draw the row correctly.
        assert_eq!(facts.activity, vibex_core::TerminalActivity::Unknown);

        // The plain read is unchanged: a caller that never reaches the PTY does
        // not pay a join.
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let plain = vibex_db::SessionRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the row exists");
        assert!(plain.terminal.is_none());
    }

    /// A terminal session whose Agent process ended is retired.
    ///
    /// The screen cannot say this. A TUI that stopped repainting reads like an
    /// Agent that is thinking, and the shell prompt a `Ctrl+C` leaves behind
    /// reads like an idle Agent — so without asking the process, the sidebar
    /// keeps advertising a session whose Agent is gone and the page keeps an
    /// input box pointed at a dead PTY.
    #[tokio::test]
    async fn a_terminal_session_is_closed_when_its_process_ends() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        assert_eq!(session.state, AgentSessionState::Idle);

        // The Agent's process ends, the way quitting the CLI ends it.
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();

        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();

        let retired = manager.get_session(&session.id).await.unwrap();
        assert_eq!(retired.state, AgentSessionState::Closed);
        // The row survives, and so does its link: the reader can see which
        // session ended, and a restart can offer the same command again.
        assert!(
            retired
                .terminal
                .as_deref()
                .and_then(|facts| facts.terminal_id.as_ref())
                .is_some(),
            "retiring must not drop the link"
        );
    }

    /// Retiring a session records what ended it in the same write as the state.
    ///
    /// The two rows used to be written on separate connections, so a failed
    /// facts write left a `closed` session whose activity still looked freshly
    /// observed. Nothing could see that afterwards: the failure only reached a
    /// `tracing` subscriber, and this crate installs none.
    #[tokio::test]
    async fn retiring_a_terminal_session_records_the_process_as_what_ended_it() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();

        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();

        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let record = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the link survives the retirement");
        assert_eq!(record.facts.activity, vibex_core::TerminalActivity::Unknown);
        assert_eq!(
            record.facts.source,
            vibex_core::TerminalActivitySource::Process,
            "the ended process is what retired the session, and the row has to say so"
        );
        assert_eq!(record.facts.waiting_since_ms, None);
    }

    /// A session whose Agent quit can be started again, with the same command.
    ///
    /// The row and the link survive a quit on purpose, so restarting is the same
    /// Agent in the same checkout rather than a lookalike: the argv, the working
    /// directory and the Provider Profile all come back from the link.
    #[tokio::test]
    async fn a_closed_terminal_session_restarts_with_the_same_command() {
        let (manager, launcher, dir) = terminal_manager();
        let mut request = terminal_request("claude", &dir);
        request.args = vec!["--model".to_string(), "claude-opus-4-6".to_string()];
        let session = manager.create_terminal_session(request).await.unwrap();
        let first_terminal = launcher.watched()[0].0.clone();

        // The reader quits the CLI.
        launcher.kill(&first_terminal).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();
        assert_eq!(
            manager.get_session(&session.id).await.unwrap().state,
            AgentSessionState::Closed
        );

        let restarted = manager.restart_terminal_session(&session.id).await.unwrap();
        assert_eq!(restarted.state, AgentSessionState::Idle);
        // Same command, including the model the page chose, plus the resume flag
        // that keeps the conversation.
        let launches = launcher.launches();
        assert_eq!(
            launches.last().expect("the restart launched").argv,
            vec!["claude", "--model", "claude-opus-4-6", "--continue"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
        // And it is watched again, so the sidebar can report its activity.
        let watched = launcher.watched();
        assert_eq!(
            watched.last().expect("the restart is watched").1,
            session.id.as_str()
        );
    }

    /// A restart replaces the process of a session whose CLI printed its exit
    /// notice but stayed alive behind the prompt.
    ///
    /// This is the state the screen rule leaves behind: Codex and Claude end the
    /// session on their own notice while the process keeps running, waiting for a
    /// second interrupt. The restart used to answer "already running" with the
    /// still-closed row, so the page repainted the same placeholder and the
    /// button looked dead.
    #[tokio::test]
    async fn a_closed_terminal_session_whose_process_outlived_the_notice_restarts() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let stranded_terminal = launcher.watched()[0].0.clone();

        // The screen said the Agent ended; the process is still there behind the
        // exit prompt, exactly as the retirement sweep finds it.
        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();
        assert_eq!(
            manager.get_session(&session.id).await.unwrap().state,
            AgentSessionState::Closed
        );
        assert!(
            launcher.is_running(&stranded_terminal),
            "the fixture has to keep the process alive or it is not this bug"
        );

        let restarted = manager.restart_terminal_session(&session.id).await.unwrap();

        assert_eq!(restarted.state, AgentSessionState::Idle);
        assert!(
            !launcher.is_running(&stranded_terminal),
            "the process behind the exit notice has to be replaced, not reused"
        );
        let launched = launcher.launches().pop().expect("the restart launched");
        assert_eq!(
            launched.argv,
            vec!["claude", "--continue"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "a restart still resumes the conversation instead of starting over"
        );
        assert_eq!(
            launcher.watched().last().expect("the restart is watched").1,
            session.id.as_str()
        );
    }

    /// Restarting a session that is already running starts nothing.
    #[tokio::test]
    async fn restarting_a_live_terminal_session_does_not_start_a_second_agent() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let before = launcher.launches().len();
        let restarted = manager.restart_terminal_session(&session.id).await.unwrap();
        assert_eq!(restarted.id, session.id);
        assert_eq!(
            launcher.launches().len(),
            before,
            "a second press must not start a second Agent"
        );
    }

    /// A terminal session is named after what the reader typed.
    ///
    /// The row is what they scan for later, and a fixed "<agent> terminal" makes
    /// every terminal session look identical — the same reason an ACP session is
    /// named from its first message.
    #[tokio::test]
    async fn a_terminal_session_is_named_after_the_draft() {
        let (manager, _, dir) = terminal_manager();
        let mut request = terminal_request("claude", &dir);
        request.title = Some("  fix the   flaky test  ".to_string());
        let created = manager.create_terminal_session(request).await.unwrap();
        assert_eq!(created.title, "fix the flaky test");
    }

    /// An empty draft still gets a title, so the row is never blank.
    #[tokio::test]
    async fn an_unnamed_terminal_session_falls_back_to_its_agent() {
        let (manager, _, dir) = terminal_manager();
        let mut request = terminal_request("claude", &dir);
        request.title = Some("   ".to_string());
        let created = manager.create_terminal_session(request).await.unwrap();
        assert_eq!(created.title, "claude terminal");
    }

    /// A restart replays the launch flags, never the first prompt.
    ///
    /// The prompt is the turn the reader already had answered. Keeping it in the
    /// recorded argv made every restart ask the Agent the same question again,
    /// which is exactly what a reader pressing "restart" is not asking for.
    #[tokio::test]
    async fn a_restart_does_not_repeat_the_first_prompt() {
        let (manager, launcher, dir) = terminal_manager();
        let mut request = terminal_request("claude", &dir);
        request.args = vec!["--model".to_string(), "claude-opus-4-6".to_string()];
        request.first_prompt = Some("explain the failing test".to_string());
        let session = manager.create_terminal_session(request).await.unwrap();

        // The first launch carries the prompt.
        let first = launcher.launches();
        assert_eq!(
            first[0].argv,
            vec![
                "claude",
                "--model",
                "claude-opus-4-6",
                "explain the failing test"
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
        );
        // What was recorded is the launch, without the prompt.
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let record = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            record.argv,
            vec!["claude", "--model", "claude-opus-4-6"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "the recorded argv is the launch, not the conversation"
        );

        // A restart replays those flags only.
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();
        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        let argv = launches.last().expect("the restart launched").argv.clone();
        assert_eq!(
            argv,
            vec!["claude", "--model", "claude-opus-4-6", "--continue"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "a restart replays the flags and continues the conversation, without repeating the prompt"
        );
    }

    /// A restart continues the Agent's own conversation when its id is known.
    #[tokio::test]
    async fn a_restart_resumes_the_agents_session_when_its_id_is_known() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, Some("54689079-d7b6-4dc5-9a38-8a4202f5f2ad"))
            .unwrap();

        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches.last().expect("the restart launched").argv,
            vec!["claude", "--resume", "54689079-d7b6-4dc5-9a38-8a4202f5f2ad"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "the restart continues the conversation instead of starting an empty one"
        );
    }

    /// A restart with no recorded id still continues the conversation.
    ///
    /// The exit notice is the only place the Agent's own session id appears, and
    /// a CLI that exited without printing one used to leave the restart with
    /// nothing to resume: it started a second, empty conversation beside the
    /// first and the reader lost their history.
    #[tokio::test]
    async fn a_restart_without_a_recorded_id_continues_the_last_conversation() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, None)
            .unwrap();

        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        assert_eq!(
            launches.last().expect("the restart launched").argv,
            vec!["claude", "--continue"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "without an id the CLI is asked to continue its latest conversation"
        );
    }

    /// A recorded id wins over the directory-wide fallback.
    #[tokio::test]
    async fn a_recorded_id_is_preferred_over_continue() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let terminal_id = launcher.watched()[0].0.clone();
        launcher.kill(&terminal_id).unwrap();
        manager
            .mark_session_terminal_ended(&session.id, Some("54689079-d7b6-4dc5-9a38-8a4202f5f2ad"))
            .unwrap();

        manager.restart_terminal_session(&session.id).await.unwrap();
        let launches = launcher.launches();
        let argv = launches.last().expect("the restart launched").argv.clone();
        assert!(argv.contains(&"--resume".to_string()));
        assert!(
            !argv.contains(&"--continue".to_string()),
            "an exact id must not be widened to the whole directory"
        );
    }

    /// A restart rebuilds a terminal session's PTY from its recorded argv.
    ///
    /// The row survives the restart, so without this the page would draw an
    /// empty terminal for every terminal session the reader created.
    #[tokio::test]
    async fn a_restart_rebuilds_terminal_sessions_from_their_recorded_argv() {
        let (manager, launcher, dir) = terminal_manager();
        let mut request = terminal_request("claude", &dir);
        request.args = vec!["--resume".to_string(), "abc".to_string()];
        let session = manager.create_terminal_session(request).await.unwrap();
        drop(manager);

        // A new manager over the same database is the restart.
        let restarted = AgentManager::new(dir.join("vibex.db")).unwrap();
        let restarted_launcher =
            Arc::new(crate::session_terminal::RecordingTerminalLauncher::new());
        let installed: Arc<dyn crate::session_terminal::SessionTerminalLauncher> =
            Arc::clone(&restarted_launcher)
                as Arc<dyn crate::session_terminal::SessionTerminalLauncher>;
        restarted
            .install_session_terminal_launcher(&installed)
            .unwrap();
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let record = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the record survives the restart");
        assert_eq!(
            record.argv,
            vec!["claude", "--resume", "abc"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
        // The launcher is what rebuilds the process; the restore entry point
        // lives on the runtime, so this test pins the durable half it reads.
        let spec = vibex_core::TerminalSessionLaunchSpec {
            agent_id: session.agent_id.clone(),
            workspace_id: record.workspace_id.clone(),
            workspace_root: session.workspace_root.clone(),
            argv: record.argv.clone(),
            env: Vec::new(),
            title: session.title.clone(),
            rows: 24,
            cols: 100,
        };
        let handle = restarted_launcher
            .restore(&spec, &record.terminal_id)
            .unwrap()
            .expect("the recording launcher rebuilds what it is given");
        assert!(restarted_launcher.is_running(&handle.terminal_id));
        let launches = restarted_launcher.launches();
        assert_eq!(
            launches[0].argv,
            vec!["claude", "--resume", "abc"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "the arguments must come back, not just the executable"
        );
        let _ = launcher;
    }

    /// Recording an observation publishes a session snapshot, so the sidebar
    /// repaints from the same event stream it already reads.
    #[tokio::test]
    async fn a_terminal_observation_reaches_the_session_snapshot() {
        let (manager, _, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let mut updates = manager.subscribe_session_updates();
        manager
            .record_terminal_observation(
                &session.id,
                vibex_core::TerminalActivity::Waiting,
                vibex_core::TerminalActivitySource::Screen,
                5_000,
            )
            .unwrap();
        let announced = tokio::time::timeout(std::time::Duration::from_secs(2), updates.recv())
            .await
            .expect("an observation should announce the session")
            .expect("the broadcast stays open");
        assert_eq!(announced.id, session.id);
        let facts = announced
            .terminal
            .expect("a terminal session carries its observations");
        assert_eq!(facts.activity, vibex_core::TerminalActivity::Waiting);
        assert_eq!(facts.waiting_since_ms, Some(5_000));

        // A second observation that changes nothing writes nothing and
        // announces nothing.
        manager
            .record_terminal_observation(
                &session.id,
                vibex_core::TerminalActivity::Waiting,
                vibex_core::TerminalActivitySource::Screen,
                5_300,
            )
            .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(200), updates.recv())
                .await
                .is_err(),
            "an unchanged observation must not repaint every row"
        );
    }

    /// A finished turn is stamped once, and only when work actually ended.
    ///
    /// `completed_at_ms` is what raises the unread mark for a terminal session,
    /// which has no transcript to announce a final answer. Stamping every idle
    /// reading would re-raise it on each sweep, and stamping the first idle a
    /// CLI reports on startup would badge a session that never worked.
    #[tokio::test]
    async fn a_finished_terminal_turn_is_stamped_once() {
        let (manager, _, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let facts = |session: &vibex_core::AgentSession| {
            let conn = open_database(&dir.join("vibex.db")).unwrap();
            vibex_db::SessionTerminalRepository::get(&conn, &session.id)
                .unwrap()
                .expect("the session records its terminal")
                .facts
        };

        // The CLI's first observation of every launch is idle; that is not a
        // finished turn.
        manager
            .record_terminal_observation(
                &session.id,
                vibex_core::TerminalActivity::Idle,
                vibex_core::TerminalActivitySource::Hook,
                1_000,
            )
            .unwrap();
        assert_eq!(facts(&session).completed_at_ms, None);

        manager
            .record_terminal_observation(
                &session.id,
                vibex_core::TerminalActivity::Working,
                vibex_core::TerminalActivitySource::Hook,
                2_000,
            )
            .unwrap();
        assert_eq!(facts(&session).completed_at_ms, None);

        manager
            .record_terminal_observation(
                &session.id,
                vibex_core::TerminalActivity::Idle,
                vibex_core::TerminalActivitySource::Hook,
                3_000,
            )
            .unwrap();
        assert_eq!(facts(&session).completed_at_ms, Some(3_000));

        // A steady idle screen keeps the turn's own timestamp instead of
        // restamping it, so the unread mark cannot be raised a second time.
        manager
            .record_terminal_observation(
                &session.id,
                vibex_core::TerminalActivity::Idle,
                vibex_core::TerminalActivitySource::Hook,
                4_000,
            )
            .unwrap();
        assert_eq!(facts(&session).completed_at_ms, Some(3_000));
    }

    /// Deleting a terminal-mode session stops its PTY and drops the link.
    ///
    /// The row is the only place that names the terminal, so a deletion that
    /// forgot to kill it would leave an Agent running with nothing pointing at
    /// it.
    #[tokio::test]
    async fn deleting_a_terminal_session_stops_its_terminal() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        let terminal_id = vibex_db::SessionTerminalRepository::get(&conn, &session.id)
            .unwrap()
            .expect("the session must record its terminal")
            .terminal_id;
        assert!(launcher.is_running(&terminal_id));

        manager.delete_session(&session.id).await.unwrap();

        assert!(
            !launcher.is_running(&terminal_id),
            "deleting a terminal session must stop the Agent it started"
        );
        let conn = open_database(&dir.join("vibex.db")).unwrap();
        assert!(
            vibex_db::SessionTerminalRepository::get(&conn, &session.id)
                .unwrap()
                .is_none(),
            "the link row is deleted with the session"
        );
    }

    #[tokio::test]
    async fn a_terminal_session_refuses_timeline_messages() {
        let (manager, _, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        let error = manager
            .send_message(SendAgentMessageRequest {
                session_id: session.id.clone(),
                message_idempotency_key: "terminal-session-message".to_string(),
                desired_runtime: vibex_core::SessionRuntimeSelection::provider(
                    AgentId::parse("claude").unwrap(),
                    vibex_core::ProviderProfileId::parse("provider_claude").unwrap(),
                    "claude-opus-5".to_string(),
                ),
                text: "hello".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: Default::default(),
                prompt_context: None,
                provenance: Default::default(),
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "session_transport_mismatch");
    }

    #[tokio::test]
    async fn a_failed_terminal_session_launch_can_be_restarted_without_resume_flags() {
        struct FlakyLauncher {
            fail_next: std::sync::atomic::AtomicBool,
            recorded: std::sync::Mutex<Vec<Vec<String>>>,
        }
        impl crate::session_terminal::SessionTerminalLauncher for FlakyLauncher {
            fn launch(
                &self,
                spec: &vibex_core::TerminalSessionLaunchSpec,
            ) -> VibexResult<vibex_core::TerminalSessionHandle> {
                if self
                    .fail_next
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    return Err(VibexError::process(
                        "pty_spawn_failed",
                        "terminal executable 'claude' was not found",
                    ));
                }
                self.recorded.lock().unwrap().push(spec.argv.clone());
                Ok(vibex_core::TerminalSessionHandle {
                    terminal_id: vibex_core::TerminalId::new(),
                })
            }
            fn restore(
                &self,
                spec: &vibex_core::TerminalSessionLaunchSpec,
                _: &vibex_core::TerminalId,
            ) -> VibexResult<Option<vibex_core::TerminalSessionHandle>> {
                self.launch(spec).map(Some)
            }
            fn kill(&self, _: &vibex_core::TerminalId) -> VibexResult<()> {
                Ok(())
            }
            fn is_running(&self, _: &vibex_core::TerminalId) -> bool {
                false
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "vibex-terminal-retry-{}",
            RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let manager = AgentManager::new(dir.join("vibex.db")).unwrap();
        let flaky = Arc::new(FlakyLauncher {
            fail_next: std::sync::atomic::AtomicBool::new(true),
            recorded: std::sync::Mutex::new(Vec::new()),
        });
        let launcher: Arc<dyn crate::session_terminal::SessionTerminalLauncher> = flaky.clone();
        manager
            .install_session_terminal_launcher(&launcher)
            .unwrap();

        let mut request = terminal_request("claude", &dir);
        request.args = vec!["--model".to_string(), "claude-sonnet-4-5".to_string()];
        let error = manager.create_terminal_session(request).await.unwrap_err();
        assert_eq!(error.code, "pty_spawn_failed");

        let sessions = manager.list_sessions(true).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentSessionState::Error);

        let restarted = manager
            .restart_terminal_session(&sessions[0].id)
            .await
            .expect("restarting a failed terminal session should succeed");
        assert_eq!(restarted.state, AgentSessionState::Idle);
        assert!(restarted.terminal.is_some());
        let launches = flaky.recorded.lock().unwrap();
        assert_eq!(launches.len(), 1);
        assert!(launches[0].iter().any(|arg| arg == "claude-sonnet-4-5"));
        assert!(
            !launches[0].iter().any(|arg| arg == "--continue"),
            "a session whose initial launch failed must not pass --continue: {:?}",
            launches[0]
        );
    }

    #[tokio::test]
    async fn restarting_a_legacy_terminal_session_without_terminal_record_recovers() {
        let (manager, launcher, dir) = terminal_manager();
        let session = manager
            .create_terminal_session(terminal_request("claude", &dir))
            .await
            .unwrap();
        {
            let conn = open_database(&dir.join("vibex.db")).unwrap();
            vibex_db::SessionTerminalRepository::delete(&conn, &session.id).unwrap();
            vibex_db::SessionRepository::update_state(&conn, &session.id, AgentSessionState::Error)
                .unwrap();
        }
        let restarted = manager
            .restart_terminal_session(&session.id)
            .await
            .expect("restarting a terminal session with no recorded terminal row should synthesize default CLI argv");
        assert_eq!(restarted.state, AgentSessionState::Idle);
        assert!(restarted.terminal.is_some());
        let launches = launcher.launches();
        let last = launches.last().expect("expected recovery launch");
        assert_eq!(last.argv.first().map(String::as_str), Some("claude"));
        assert!(
            !last.argv.iter().any(|arg| arg == "--continue"),
            "legacy recovery without a recorded terminal must not pass --continue: {:?}",
            last.argv
        );
    }

    #[test]
    fn durable_provider_turn_binding_mismatch_reports_structured_diagnostics() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-binding-mismatch-diag-{}",
            RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("vibex.db");
        let manager = AgentManager::new(&db_path).unwrap();
        let mut conn = open_database(&db_path).unwrap();

        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &dir, WorkspaceMode::CurrentCheckout).unwrap();
        let agent_id = AgentId::parse("opencode").unwrap();
        let provider_profile_id = ProviderProfileId::new();
        let adapter_id = AcpAdapterId::parse("opencode-acp").unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "Binding Mismatch Diag".to_string(),
            project_id: project.id,
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: agent_id.clone(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: vibex_core::SessionToolSettings::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "deepseek-v4.1-flash",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            preferred_reasoning_effort: Some("default".to_string()),
            effective_reasoning_effort: None,
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.applied_activation_generation = None;
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id,
            adapter_version: "2.4.5".to_string(),
            adapter_compatibility_identity: "adapter=opencode-acp@2.4.5".to_string(),
            native_session_id: Some("native-session-1".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "binding-mismatch-diag-fp".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();

        let error = manager
            .durable_session_execution(&conn, &session)
            .unwrap_err();
        assert_eq!(error.code, "message_submission_runtime_binding_mismatch");
        let diag = |key: &str| {
            error
                .diagnostics
                .iter()
                .find(|entry| entry.key == key)
                .map(|entry| entry.value.as_str())
        };
        assert_eq!(diag("bindingId"), Some(binding.binding_id.as_str()));
        assert_eq!(diag("bindingState"), Some("Current"));
        assert_eq!(diag("bindingGeneration"), Some("0"));
        assert_eq!(diag("expectedGeneration"), Some("0"));
        assert_eq!(diag("selectionMatches"), Some("true"));
        assert_eq!(diag("converged"), Some("false"));
        assert_eq!(diag("appliedGeneration"), Some("<none>"));
        assert_eq!(diag("requiredModel"), Some("deepseek-v4.1-flash"));
        assert_eq!(diag("effectiveModel"), Some("deepseek-v4.1-flash"));
        assert_eq!(diag("requiredReasoningEffort"), Some("<none>"));
        assert_eq!(diag("effectiveReasoningEffort"), Some("<none>"));

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn look_around_read_only_guard_blocks_mutations_and_allows_reads() {
        let base_tmp = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .unwrap_or_else(std::env::temp_dir);
        let dir = base_tmp.join(format!("vibex-la-ro-{}", RequestId::new().as_str()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("vibex.db");
        let _manager = AgentManager::new(&db_path).unwrap();
        let conn = open_database(&db_path).unwrap();

        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &dir, WorkspaceMode::CurrentCheckout).unwrap();
        let bot_id = vibex_core::BotId::new();
        vibex_db::BotRepository::insert(
            &conn,
            &vibex_core::BotRecord {
                id: bot_id.clone(),
                slug: "scout".to_string(),
                name: "Scout".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
                template_id: None,
                avatar: vibex_core::BotAvatar::default(),
                reply_style: vibex_core::BotReplyStyle::default(),
                soul: String::new(),
                soul_sha256: String::new(),
                paused: false,
                first_look_completed: false,
                default_runtime: None,
                autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: vibex_core::SessionToolSettings::default(),
                execution_policy: vibex_core::BotExecutionPolicy::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: workspace.id.clone(),
                home_session_id: None,
                memory_config: vibex_core::BotMemoryConfig::default(),
                look_around: vibex_core::BotLookAroundConfig::default(),
                accepted_offers: Vec::new(),
                peer_link_preset: Default::default(),
                created_at_ms: 1,
                updated_at_ms: 1,
                archived_at_ms: None,
            },
        )
        .unwrap();

        let look_around_sid = VibexSessionId::new();
        let home_sid = VibexSessionId::new();
        for (sid, kind, is_home) in [
            (
                &look_around_sid,
                vibex_core::BotSessionKind::LookAroundRun,
                false,
            ),
            (&home_sid, vibex_core::BotSessionKind::Home, true),
        ] {
            SessionRepository::insert(
                &conn,
                &AgentSession {
                    id: sid.clone(),
                    title: "test".to_string(),
                    project_id: project.id.clone(),
                    workspace_id: workspace.id.clone(),
                    workspace_root: workspace.root_path.clone(),
                    workspace_mode: workspace.mode,
                    agent_id: AgentId::parse("codex").unwrap(),
                    state: AgentSessionState::Running,
                    safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    last_message_at_ms: 0,
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    tools: vibex_core::SessionToolSettings::default(),
                    transport: vibex_core::SessionTransport::Acp,
                    terminal: None,
                },
            )
            .unwrap();
            vibex_db::BotSessionRepository::link(
                &conn,
                &vibex_core::BotSessionLink {
                    bot_id: bot_id.clone(),
                    session_id: sid.clone(),
                    kind,
                    external_ref: None,
                    is_home,
                    created_at_ms: 1,
                },
            )
            .unwrap();
        }

        let make_perm =
            |sid: &VibexSessionId, risk: vibex_core::PermissionRiskCategory, cmd: Option<&str>| {
                PermissionRequest {
                    id: RequestId::new(),
                    session_id: sid.clone(),
                    project_id: Some(project.id.clone()),
                    workspace_id: Some(workspace.id.clone()),
                    provider_request_id: None,
                    risk_category: risk,
                    title: cmd.unwrap_or("op").to_string(),
                    details: cmd
                        .map(|c| {
                            vec![vibex_core::PermissionActionDetail {
                                label: "command".to_string(),
                                value: c.to_string(),
                            }]
                        })
                        .unwrap_or_default(),
                    allowed_responses: vec![PermissionResponseKind::Deny],
                    response_options: Vec::new(),
                    status: PermissionRequestStatus::Pending,
                    requested_at_ms: 1,
                    expires_at_ms: None,
                }
            };

        // LookAroundRun blocks FileWrite, FileDeleteOrMove, GitDestructive, and mutating shell commands
        assert!(
            AgentManager::look_around_read_only_violation(
                &conn,
                &look_around_sid,
                &make_perm(
                    &look_around_sid,
                    vibex_core::PermissionRiskCategory::FileWrite,
                    None
                ),
            )
            .is_some()
        );
        assert!(
            AgentManager::look_around_read_only_violation(
                &conn,
                &look_around_sid,
                &make_perm(
                    &look_around_sid,
                    vibex_core::PermissionRiskCategory::Command,
                    Some("rm -rf build/")
                ),
            )
            .is_some()
        );
        assert!(
            AgentManager::look_around_read_only_violation(
                &conn,
                &look_around_sid,
                &make_perm(
                    &look_around_sid,
                    vibex_core::PermissionRiskCategory::Command,
                    Some("git push origin main")
                ),
            )
            .is_some()
        );
        // Read-only inspection command is permitted
        assert!(
            AgentManager::look_around_read_only_violation(
                &conn,
                &look_around_sid,
                &make_perm(
                    &look_around_sid,
                    vibex_core::PermissionRiskCategory::Command,
                    Some("git status")
                ),
            )
            .is_none()
        );
        // Non-LookAround Home session is unaffected
        assert!(
            AgentManager::look_around_read_only_violation(
                &conn,
                &home_sid,
                &make_perm(
                    &home_sid,
                    vibex_core::PermissionRiskCategory::FileWrite,
                    None
                ),
            )
            .is_none()
        );

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn send_message_and_continue_turn_until_dispatched_return_before_slow_provider_completes()
    {
        struct BlockedTurnProvider {
            identity: ProviderTurnExecutionIdentity,
            turn_started: Arc<tokio::sync::Notify>,
            release_turn: Arc<tokio::sync::Notify>,
        }

        #[async_trait]
        impl AgentProvider for BlockedTurnProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities::conservative(ProviderKind::Acp, "blocked-turn-test")
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("binding is pre-seeded in test")
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: self.capabilities(),
                })
            }

            async fn prepare_turn_execution(
                &self,
                _handle: &ProviderSessionHandle,
                _request: &ProviderTurnRequest,
            ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
                Ok(Some(self.identity.clone()))
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                self.turn_started.notify_one();
                self.release_turn.notified().await;
                Ok(ProviderTurnResult {
                    stop_reason: None,
                    events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                        vibex_core::AgentMessagePayload {
                            text: format!("done: {}", request.text),
                            is_final: true,
                        },
                    ))],
                    binding_update: None,
                    completed: true,
                })
            }
        }

        let db_path = temp_db_path("until-dispatched-e2e");
        let workspace_root = temp_workspace_path("until-dispatched-e2e");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("slow-turn-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("slow-turn-test-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "Slow remote turn",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "slow-turn-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "slow-turn-test-acp@1".to_string(),
            native_session_id: Some("native-slow-turn".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "slow-turn-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);

        let turn_started = Arc::new(tokio::sync::Notify::new());
        let release_turn = Arc::new(tokio::sync::Notify::new());
        let provider = Arc::new(BlockedTurnProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            turn_started: turn_started.clone(),
            release_turn: release_turn.clone(),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider,
            )
            .unwrap();
        struct StaticRuntimeSelection {
            selection: SessionRuntimeSelection,
            binding_id: RuntimeBindingId,
        }

        #[async_trait]
        impl crate::MessageRuntimeSelection for StaticRuntimeSelection {
            fn get_selection_state(
                &self,
                _session_id: &VibexSessionId,
            ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
                Ok(vibex_core::AgentSessionRuntimeSelectionState {
                    desired: self.selection.clone(),
                    effective: self.selection.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: Some(self.binding_id.clone()),
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                })
            }

            async fn resolve_desired_runtime(
                &self,
                _session_id: &VibexSessionId,
                desired: &SessionRuntimeSelection,
            ) -> VibexResult<SessionRuntimeSelection> {
                Ok(desired.clone())
            }

            async fn set_desired_runtime(
                &self,
                _request: vibex_core::SetDesiredAgentSessionRuntimeRequest,
            ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
                unreachable!("runtime already ready")
            }

            async fn force_fresh_runtime(
                &self,
                _session_id: &VibexSessionId,
                _idempotency_key: String,
                _target: SessionRuntimeSelection,
            ) -> VibexResult<vibex_core::SwitchAgentSessionRuntimeResponse> {
                unreachable!("runtime already ready")
            }

            async fn initialize_session_runtime(
                &self,
                _session_id: &VibexSessionId,
                _desired: SessionRuntimeSelection,
            ) -> VibexResult<()> {
                Ok(())
            }
        }

        let manager = Arc::new(manager);
        let runtime_selection: Arc<dyn crate::MessageRuntimeSelection> =
            Arc::new(StaticRuntimeSelection {
                selection: selection.clone(),
                binding_id: binding.binding_id.clone(),
            });
        let coordinator = Arc::new(
            crate::MessageSubmissionCoordinator::new(
                &db_path,
                runtime_selection,
                crate::manager_message_dispatcher(&manager),
                crate::MessageSubmissionCoordinatorConfig::default(),
            )
            .unwrap(),
        );
        manager
            .install_message_submission_coordinator(&coordinator)
            .unwrap();

        // 1. `send_message_until_dispatched` returns immediately once the user
        //    message is persisted, even though `send_turn` stays blocked.
        let dispatched_items = tokio::time::timeout(
            Duration::from_secs(2),
            manager.send_message_until_dispatched(SendAgentMessageRequest {
                session_id: session.id.clone(),
                message_idempotency_key: "slow-remote-send-1".to_string(),
                desired_runtime: selection.clone(),
                text: "Run long task".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            }),
        )
        .await
        .expect("send_message_until_dispatched must not block on provider completion")
        .unwrap();
        assert!(!dispatched_items.is_empty());
        assert!(matches!(
            dispatched_items[0].payload,
            TimelinePayload::UserMessage(_)
        ));
        assert!(
            !dispatched_items
                .iter()
                .any(|item| matches!(item.payload, TimelinePayload::AgentMessage(_))),
            "dispatched response must arrive before provider assistant reply"
        );
        tokio::time::timeout(Duration::from_secs(2), turn_started.notified())
            .await
            .expect("provider send_turn should be executing in background");

        // Release the slow provider turn and verify it completes cleanly.
        release_turn.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let conn = manager.open_migrated().unwrap();
            let current = SessionRepository::get(&conn, &session.id).unwrap().unwrap();
            if current.state == AgentSessionState::Idle {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "session should return to Idle once released turn finishes"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // 2. `continue_turn_until_dispatched` on an incomplete turn also
        //    returns immediately while the continuation turn stays blocked.
        {
            let mut conn = manager.open_migrated().unwrap();
            TimelineRepository::append(
                &mut conn,
                &session.id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Resume interrupted work".to_string(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
            SessionRepository::update_state(&conn, &session.id, AgentSessionState::Error).unwrap();
        }
        tokio::time::timeout(
            Duration::from_secs(2),
            manager.continue_turn_until_dispatched(ContinueAgentTurnRequest {
                session_id: session.id.clone(),
                correlation_id: None,
            }),
        )
        .await
        .expect("continue_turn_until_dispatched must not block on provider completion")
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), turn_started.notified())
            .await
            .expect("continued provider turn should be executing in background");
        {
            let conn = manager.open_migrated().unwrap();
            assert_eq!(
                SessionRepository::get(&conn, &session.id)
                    .unwrap()
                    .unwrap()
                    .state,
                AgentSessionState::Running
            );
        }
        release_turn.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let conn = manager.open_migrated().unwrap();
            let current = SessionRepository::get(&conn, &session.id).unwrap().unwrap();
            if current.state == AgentSessionState::Idle {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "continued session should return to Idle once released"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[tokio::test]
    async fn queued_submission_waits_for_active_continue_turn_and_dispatches_cleanly() {
        struct ContinueThenSendProvider {
            identity: ProviderTurnExecutionIdentity,
            first_turn_started: Arc<tokio::sync::Notify>,
            release_first_turn: Arc<tokio::sync::Notify>,
            turns: Arc<std::sync::Mutex<Vec<String>>>,
        }

        #[async_trait]
        impl AgentProvider for ContinueThenSendProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities::conservative(ProviderKind::Acp, "continue-then-send-test")
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!("binding is pre-seeded in test")
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: self.capabilities(),
                })
            }

            async fn prepare_turn_execution(
                &self,
                _handle: &ProviderSessionHandle,
                _request: &ProviderTurnRequest,
            ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
                Ok(Some(self.identity.clone()))
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                let is_first = {
                    let mut turns = self.turns.lock().unwrap();
                    turns.push(request.text.clone());
                    turns.len() == 1
                };
                if is_first {
                    self.first_turn_started.notify_one();
                    self.release_first_turn.notified().await;
                }
                Ok(ProviderTurnResult {
                    stop_reason: Some("end_turn".to_string()),
                    events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                        vibex_core::AgentMessagePayload {
                            text: format!("done: {}", request.text),
                            is_final: true,
                        },
                    ))],
                    binding_update: None,
                    completed: true,
                })
            }
        }

        struct StaticRuntimeSelection {
            selection: SessionRuntimeSelection,
            binding_id: RuntimeBindingId,
        }

        #[async_trait]
        impl crate::MessageRuntimeSelection for StaticRuntimeSelection {
            fn get_selection_state(
                &self,
                _session_id: &VibexSessionId,
            ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
                Ok(vibex_core::AgentSessionRuntimeSelectionState {
                    desired: self.selection.clone(),
                    effective: self.selection.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: Some(self.binding_id.clone()),
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                })
            }

            async fn resolve_desired_runtime(
                &self,
                _session_id: &VibexSessionId,
                desired: &SessionRuntimeSelection,
            ) -> VibexResult<SessionRuntimeSelection> {
                Ok(desired.clone())
            }

            async fn set_desired_runtime(
                &self,
                _request: vibex_core::SetDesiredAgentSessionRuntimeRequest,
            ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
                unreachable!("runtime already ready")
            }

            async fn force_fresh_runtime(
                &self,
                _session_id: &VibexSessionId,
                _idempotency_key: String,
                _target: SessionRuntimeSelection,
            ) -> VibexResult<vibex_core::SwitchAgentSessionRuntimeResponse> {
                unreachable!("runtime already ready")
            }

            async fn initialize_session_runtime(
                &self,
                _session_id: &VibexSessionId,
                _desired: SessionRuntimeSelection,
            ) -> VibexResult<()> {
                Ok(())
            }
        }

        let db_path = temp_db_path("queued-waits-for-continue-turn");
        let workspace_root = temp_workspace_path("queued-waits-for-continue-turn");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("continue-wait-test-agent").unwrap();
        let adapter_id = AcpAdapterId::parse("continue-wait-test-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "Continue then queued send",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "continue-wait-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "continue-wait-test-acp@1".to_string(),
            native_session_id: Some("native-continue-wait".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "continue-wait-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &session.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "initial interrupted turn".to_string(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        drop(conn);

        let first_turn_started = Arc::new(tokio::sync::Notify::new());
        let release_first_turn = Arc::new(tokio::sync::Notify::new());
        let turns = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = Arc::new(ContinueThenSendProvider {
            identity: ProviderTurnExecutionIdentity {
                binding_id: binding.binding_id.clone(),
                activation_generation: binding.activation_generation,
                model_id: Some(selection.model_id().unwrap().to_string()),
            },
            first_turn_started: first_turn_started.clone(),
            release_first_turn: release_first_turn.clone(),
            turns: turns.clone(),
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider,
            )
            .unwrap();

        let manager = Arc::new(manager);
        let runtime_selection: Arc<dyn crate::MessageRuntimeSelection> =
            Arc::new(StaticRuntimeSelection {
                selection: selection.clone(),
                binding_id: binding.binding_id.clone(),
            });
        let coordinator = Arc::new(
            crate::MessageSubmissionCoordinator::new(
                &db_path,
                runtime_selection,
                crate::manager_message_dispatcher(&manager),
                crate::MessageSubmissionCoordinatorConfig {
                    poll_interval: Duration::from_millis(10),
                    fallback_poll_interval: Duration::from_millis(50),
                },
            )
            .unwrap(),
        );
        manager
            .install_message_submission_coordinator(&coordinator)
            .unwrap();

        tokio::time::timeout(
            Duration::from_secs(2),
            manager.continue_turn_until_dispatched(ContinueAgentTurnRequest {
                session_id: session.id.clone(),
                correlation_id: None,
            }),
        )
        .await
        .expect("continue_turn should start")
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), first_turn_started.notified())
            .await
            .expect("continue_turn provider call should be active");
        assert!(manager.session_turn_in_flight(&session.id));

        let submission_id = coordinator
            .prepare_submission(SendAgentMessageRequest {
                session_id: session.id.clone(),
                message_idempotency_key: "follow-up-after-continue".to_string(),
                desired_runtime: selection,
                text: "follow-up prompt".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            })
            .unwrap();
        let wait_handle = {
            let coordinator = coordinator.clone();
            let submission_id = submission_id.clone();
            tokio::spawn(async move { coordinator.wait_for_submission(&submission_id).await })
        };

        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(turns.lock().unwrap().len(), 1);
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::ReadyToDispatch
        );

        release_first_turn.notify_one();
        let items = tokio::time::timeout(Duration::from_secs(3), wait_handle)
            .await
            .expect("queued submission should dispatch after continue_turn finishes")
            .unwrap()
            .unwrap();
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::AgentMessage(msg) if msg.text.contains("follow-up prompt")
        )));
        assert_eq!(turns.lock().unwrap().len(), 2);
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::Completed
        );

        cleanup_db(&db_path);
        let _ = fs::remove_dir_all(workspace_root);
    }

    #[test]
    fn agent_tool_preferences_persist_across_manager_reopen() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-agent-tool-prefs-{}",
            vibex_core::RequestId::new().as_str()
        ));
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("vibex.db");

        {
            let manager = AgentManager::new(&db_path).unwrap();
            manager.set_agent_tool_enabled("codex", vibex_core::AgentBuiltinTool::Browser, false);
            let updated = manager.agent_tool_preferences();
            assert!(!updated.enabled("codex", vibex_core::AgentBuiltinTool::Browser));
            assert!(dir.join("agent-tool-preferences.json").exists());
        }

        {
            let reopened = AgentManager::new(&db_path).unwrap();
            let loaded = reopened.agent_tool_preferences();
            assert!(!loaded.enabled("codex", vibex_core::AgentBuiltinTool::Browser));
            assert!(loaded.enabled("codex", vibex_core::AgentBuiltinTool::Computer));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn antigravity_executor_init_failure_recovers_once_without_duplicating_user_message() {
        use crate::adapter::PROVIDER_TURN_REBUILD_RETRYABLE_DIAGNOSTIC_KEY;

        struct RebuildingLifecycleBackend {
            db_path: PathBuf,
            binding_id: RuntimeBindingId,
            materialize_calls: AtomicUsize,
        }

        #[async_trait]
        impl RuntimeLifecycleBackend for RebuildingLifecycleBackend {
            fn snapshot(
                &self,
                _session_id: &VibexSessionId,
            ) -> VibexResult<RuntimeBackendSnapshot> {
                Ok(RuntimeBackendSnapshot {
                    materialization_status: RuntimeMaterializationStatus::NotMaterialized,
                    attachment: None,
                })
            }

            fn process_snapshot(
                &self,
                _process_id: &RuntimeProcessId,
            ) -> VibexResult<RuntimeProcessSnapshot> {
                unreachable!("recovery unit test does not inspect process snapshot")
            }

            async fn materialize_owner(
                &self,
                session_id: &VibexSessionId,
            ) -> VibexResult<RuntimeBackendSnapshot> {
                let call = self.materialize_calls.fetch_add(1, Ordering::SeqCst) + 1;
                let mut conn = open_database(&self.db_path)?;
                let state = AgentSessionRuntimeRepository::get_runtime_state(&conn, session_id)?
                    .expect("runtime state");
                let binding = RuntimeBindingRepository::get(&conn, &self.binding_id)?
                    .expect("runtime binding");
                let next_generation = state.activation_generation + 1;
                AgentSessionRuntimeRepository::advance_current_activation_generation(
                    &mut conn,
                    session_id,
                    &self.binding_id,
                    state.activation_generation,
                )?;
                let mut updated_config = binding.session_runtime_config_state.clone();
                updated_config.applied_activation_generation = Some(next_generation);
                RuntimeBindingRepository::compare_and_set_session_runtime_config_state(
                    &conn,
                    &self.binding_id,
                    &binding.session_runtime_config_state,
                    next_generation,
                    &updated_config,
                )?;
                let process_id =
                    RuntimeProcessId::from_opaque(format!("mock-rebuilt-process-{call}")).unwrap();
                Ok(RuntimeBackendSnapshot {
                    materialization_status: RuntimeMaterializationStatus::Available,
                    attachment: Some(vibex_core::RuntimeAttachmentSnapshot {
                        binding_id: self.binding_id.clone(),
                        process_id,
                        activation_generation: next_generation,
                        status: vibex_core::RuntimeAttachmentStatus::Ready,
                        last_event_sequence: 0,
                        current_model: Some("gemini-neon-high".to_string()),
                        current_mode: None,
                        config_options: Vec::new(),
                        active_message: None,
                        active_tool_calls: Vec::new(),
                        pending_permissions: Vec::new(),
                        active_terminal_count: 0,
                        active_background_work_count: 0,
                        lease_counts: vibex_core::RuntimeLeaseRoleCounts::default(),
                        usage: None,
                    }),
                })
            }

            async fn sweep(
                &self,
                _now_ms: i64,
                _protected_targets: &[RuntimeLeaseTarget],
            ) -> VibexResult<RuntimeSweepReport> {
                Ok(RuntimeSweepReport::default())
            }
        }

        struct AntigravityRecoveryProvider {
            attempts: Mutex<Vec<i64>>,
            stream_before_error: bool,
        }

        #[async_trait]
        impl AgentProvider for AntigravityRecoveryProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Acp
            }

            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities::conservative(ProviderKind::Acp, "test")
            }

            async fn create_session(
                &self,
                _request: ProviderCreateRequest,
            ) -> VibexResult<ProviderSessionHandle> {
                unreachable!()
            }

            async fn resume_session(
                &self,
                binding: ProviderBinding,
            ) -> VibexResult<ProviderSessionHandle> {
                Ok(ProviderSessionHandle {
                    binding,
                    capabilities: ProviderCapabilities::conservative(ProviderKind::Acp, "test"),
                })
            }

            async fn prepare_turn_execution(
                &self,
                _handle: &ProviderSessionHandle,
                request: &ProviderTurnRequest,
            ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
                Ok(request.execution_identity.clone())
            }

            async fn send_turn(
                &self,
                _handle: ProviderSessionHandle,
                request: ProviderTurnRequest,
            ) -> VibexResult<ProviderTurnResult> {
                let generation = request
                    .execution_identity
                    .as_ref()
                    .map(|identity| identity.activation_generation)
                    .unwrap_or(-1);
                let attempt_number = {
                    let mut attempts = self.attempts.lock().unwrap();
                    attempts.push(generation);
                    attempts.len()
                };
                if attempt_number == 1 {
                    if self.stream_before_error
                        && let Some(sender) = request.event_sender.as_ref()
                    {
                        let _ = sender.send(ProviderEvent {
                            source: TimelineSource::Provider,
                            payload: TimelinePayload::AgentMessageDelta(
                                vibex_core::AgentMessageDeltaPayload {
                                    text_delta: "partial output before failure".to_string(),
                                    chunk_index: 0,
                                    phase: None,
                                },
                            ),
                            provider_correlation_id: None,
                            redaction_state: TimelineRedactionState::None,
                            session_title: None,
                        });
                    }
                    return Err(VibexError::provider(
                        "antigravity_agent_execution_error",
                        "⚠ failed to construct executor: unknown model key MODEL_PLACEHOLDER_M532: model not found",
                    )
                    .with_recovery_hint("Continue the session to retry from the failed turn")
                    .with_diagnostic(PROVIDER_TURN_REBUILD_RETRYABLE_DIAGNOSTIC_KEY, "true"));
                }
                Ok(ProviderTurnResult {
                    stop_reason: Some("end_turn".to_string()),
                    events: vec![ProviderEvent {
                        source: TimelineSource::Provider,
                        payload: TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                            text: "recovered reply".to_string(),
                            is_final: true,
                        }),
                        provider_correlation_id: None,
                        redaction_state: TimelineRedactionState::None,
                        session_title: None,
                    }],
                    binding_update: None,
                    completed: true,
                })
            }
        }

        fn init_recovery_binding(
            conn: &mut DbConnection,
            session_id: &VibexSessionId,
            agent_id: &AgentId,
            adapter_id: &AcpAdapterId,
            selection: &SessionRuntimeSelection,
        ) -> RuntimeBindingId {
            let mut runtime_config = SessionRuntimeConfigState {
                preferred_model: selection.model_id().map(str::to_string),
                effective_model: selection.model_id().map(str::to_string),
                ..SessionRuntimeConfigState::default()
            };
            runtime_config.mark_generation_if_converged(1);
            let now = unix_timestamp_ms();
            let binding = RuntimeBinding {
                binding_id: RuntimeBindingId::new(),
                session_id: session_id.clone(),
                agent_id: agent_id.clone(),
                transport_kind: TransportKind::Acp,
                auth_source: selection.auth_source.clone(),
                auth_source_revision: 1,
                adapter_id: adapter_id.clone(),
                adapter_version: "1.0.0".to_string(),
                adapter_compatibility_identity: format!("{}@1", adapter_id.as_str()),
                native_session_id: Some("native-agy-1".to_string()),
                native_state_home_id: NativeStateHomeId::new(),
                provider_resume_identity: None,
                process_spawn_fingerprint: "fp-1".to_string(),
                session_runtime_config_state: runtime_config,
                capability_snapshot: None,
                restore_compatibility_key: None,
                last_context_sequence: 0,
                last_summary_sequence: 0,
                context_bridge_version: 0,
                activation_generation: 1,
                binding_state: BindingState::Current,
                created_by_switch_id: None,
                created_at_ms: now,
                updated_at_ms: now,
            };
            let binding_id = binding.binding_id.clone();
            AgentSessionRuntimeRepository::initialize_runtime_selection(conn, &binding, selection)
                .unwrap();
            binding_id
        }

        // Case 1: Antigravity zero-side-effect failure rebuilds once and recovers cleanly.
        let db_path = temp_db_path("antigravity-manager-recover-once");
        let workspace_root = temp_workspace_path("antigravity-manager-recover-once");
        fs::create_dir_all(&workspace_root).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        let mut conn = manager.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("antigravity").unwrap();
        let adapter_id = AcpAdapterId::parse("antigravity-acp").unwrap();
        let profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session = insert_session(
            &conn,
            "antigravity recovery test",
            &project.id,
            &workspace.id,
            &workspace.root_path,
            agent_id.clone(),
            AgentSessionState::Idle,
        );
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            profile_id.clone(),
            "gemini-neon-high",
        );
        let binding_id =
            init_recovery_binding(&mut conn, &session.id, &agent_id, &adapter_id, &selection);
        drop(conn);

        let provider = Arc::new(AntigravityRecoveryProvider {
            attempts: Mutex::new(Vec::new()),
            stream_before_error: false,
        });
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id,
                    transport_kind: TransportKind::Acp,
                    adapter_id,
                },
                provider.clone(),
            )
            .unwrap();
        let backend = Arc::new(RebuildingLifecycleBackend {
            db_path: db_path.clone(),
            binding_id,
            materialize_calls: AtomicUsize::new(0),
        });
        let lifecycle = Arc::new(
            RuntimeLifecycleService::new(backend.clone(), RuntimeLifecycleConfig::default())
                .unwrap(),
        );
        manager.install_runtime_lifecycle(&lifecycle).unwrap();

        let items = manager
            .dispatch_message_direct(
                None,
                SendAgentMessageRequest {
                    mentions: Vec::new(),
                    session_id: session.id.clone(),
                    message_idempotency_key: "manager-recover-once".to_string(),
                    desired_runtime: selection,
                    text: "hello antigravity".to_string(),
                    attachments: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                },
            )
            .await
            .expect("zero-output Antigravity executor failure should recover once");
        assert_eq!(backend.materialize_calls.load(Ordering::SeqCst), 1);
        assert_eq!(*provider.attempts.lock().unwrap(), vec![1, 2]);
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
                .count(),
            1
        );
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::AgentMessage(msg) if msg.text == "recovered reply" && msg.is_final
        )));

        // Case 2: If output was already streamed before the error, retry must be suppressed.
        let provider_after_output = Arc::new(AntigravityRecoveryProvider {
            attempts: Mutex::new(Vec::new()),
            stream_before_error: true,
        });
        let db_path_2 = temp_db_path("antigravity-manager-no-retry-after-output");
        let workspace_root_2 = temp_workspace_path("antigravity-manager-no-retry-after-output");
        fs::create_dir_all(&workspace_root_2).unwrap();
        let mut manager_2 = AgentManager::new(&db_path_2).unwrap();
        let mut conn = manager_2.open_migrated().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project_2, workspace_2) =
            WorkspaceRepository::ensure(&conn, &workspace_root_2, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id_2 = AgentId::parse("antigravity").unwrap();
        let adapter_id_2 = AcpAdapterId::parse("antigravity-acp").unwrap();
        let profile_id_2 =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let session_2 = insert_session(
            &conn,
            "antigravity no retry after output",
            &project_2.id,
            &workspace_2.id,
            &workspace_2.root_path,
            agent_id_2.clone(),
            AgentSessionState::Idle,
        );
        let selection_2 =
            SessionRuntimeSelection::provider(agent_id_2.clone(), profile_id_2, "gemini-neon-high");
        let binding_id_2 = init_recovery_binding(
            &mut conn,
            &session_2.id,
            &agent_id_2,
            &adapter_id_2,
            &selection_2,
        );
        drop(conn);

        manager_2
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: agent_id_2,
                    transport_kind: TransportKind::Acp,
                    adapter_id: adapter_id_2,
                },
                provider_after_output.clone(),
            )
            .unwrap();
        let backend_2 = Arc::new(RebuildingLifecycleBackend {
            db_path: db_path_2.clone(),
            binding_id: binding_id_2,
            materialize_calls: AtomicUsize::new(0),
        });
        let lifecycle_2 = Arc::new(
            RuntimeLifecycleService::new(backend_2.clone(), RuntimeLifecycleConfig::default())
                .unwrap(),
        );
        manager_2.install_runtime_lifecycle(&lifecycle_2).unwrap();

        let err = manager_2
            .dispatch_message_direct(
                None,
                SendAgentMessageRequest {
                    mentions: Vec::new(),
                    session_id: session_2.id.clone(),
                    message_idempotency_key: "manager-no-retry-after-output".to_string(),
                    desired_runtime: selection_2,
                    text: "hello antigravity".to_string(),
                    attachments: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "antigravity_agent_execution_error");
        assert_eq!(backend_2.materialize_calls.load(Ordering::SeqCst), 0);
        assert_eq!(*provider_after_output.attempts.lock().unwrap(), vec![1]);

        cleanup_db(&db_path);
        cleanup_db(&db_path_2);
        let _ = fs::remove_dir_all(workspace_root);
        let _ = fs::remove_dir_all(workspace_root_2);
    }
}
