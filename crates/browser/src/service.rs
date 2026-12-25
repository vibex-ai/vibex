//! The browser domain service.
//!
//! This is the single owner of the browser process, the CDP connection, tab and
//! reference state, screencast frames, policy decisions and the action ledger.
//! Clients subscribe; they never hold a CDP connection of their own.
//!
//! ## Two channels, one target
//!
//! Humans watch `Page.startScreencast` frames. Agents read
//! `Accessibility.getFullAXTree`. Both hang off the same flattened CDP session
//! per tab, so what the agent acts on and what the user sees are the same
//! document. A third, always-on channel records console output and failed
//! requests, because for a coding agent those diagnostics are often the most
//! useful signal on the page.
//!
//! ## Frame back-pressure
//!
//! Frames use a latest-value slot, not a queue. `Page.screencastFrameAck` is
//! only sent once a consumer has taken the frame, so Chrome's encoder naturally
//! throttles to the consumer's rate: a hidden panel or a busy UI costs nothing,
//! and the runtime never accumulates decoded frames. The runtime does not
//! decode frames at all — it forwards the encoded JPEG so the same payload
//! works locally and over a remote transport.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
#[cfg(feature = "profile-import")]
use std::time::Instant;

use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, broadcast, watch};
use vibex_core::{
    BROWSER_BACKGROUND_IDLE_MS, BROWSER_CDP_COMMAND_TIMEOUT_MS, BROWSER_MAX_BACKGROUND_SESSIONS,
    BROWSER_MAX_DIAGNOSTIC_ENTRIES, BROWSER_MAX_FRAME_BYTES, BROWSER_MAX_SESSION_LEDGER_ITEMS,
    BROWSER_MAX_TABS, BrowserActionRecord, BrowserAvailability, BrowserCaptureQuality,
    BrowserConsoleEntry, BrowserDataClearReport, BrowserDialogRequest, BrowserExecutionSource,
    BrowserFrame, BrowserFrameMetadata, BrowserNetworkEntry, BrowserSession, BrowserSessionId,
    BrowserSessionSnapshot, BrowserTab, BrowserTabId, BrowserTabOwner, BrowserTabStatus,
    BrowserToolTier, BrowserUnavailableReason, VibexSessionId, WorkspaceId, unix_timestamp_ms,
};
#[cfg(feature = "profile-import")]
use vibex_core::{BrowserLoginImportReport, BrowserLoginImportRequest, BrowserProfileSource};

use crate::ax::{PrunedElement, clamp_max_elements, prune_ax_tree, resolve_depth};
use crate::cdp::{CdpConnection, CdpEvent, CdpSession, CdpTransportKind};
use crate::discovery;
use crate::error::{BrowserError, BrowserResult};
use crate::policy;
use crate::process::{BrowserLaunchConfig, BrowserProcess};
use crate::recording::BrowserRecorder;
use crate::tools::{self, BrowserToolDefinition};

/// How long an idle browser with no open tabs survives before it is closed.
pub const BROWSER_IDLE_TIMEOUT_MS: i64 = 30_000;
/// How often the idle reaper checks.
pub const BROWSER_IDLE_SWEEP: Duration = Duration::from_secs(10);
/// Default viewport when the panel has not reported its size yet.
pub const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
pub const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;
/// JPEG quality for the standard screencast mode.
pub const SCREENCAST_JPEG_QUALITY: i64 = 80;
/// Short timeout for commands whose failure is not worth waiting on.
pub(crate) const SHORT_TIMEOUT_MS: u64 = 2_000;
/// Upper bound on workspaces retained in the dev-server terminal output scanner.
const MAX_DEV_SERVER_WORKSPACES: usize = 256;

/// Events the runtime publishes about the browser subsystem.
#[derive(Debug, Clone)]
pub enum BrowserServiceEvent {
    /// Availability changed (browser found or lost).
    Availability(BrowserAvailability),
    /// A session's tabs or execution source changed.
    SessionChanged(BrowserSessionId),
    /// A ledger entry was appended.
    Action(Box<BrowserActionRecord>),
    /// A JavaScript dialog opened and is blocking the page.
    DialogOpened(Box<BrowserDialogRequest>),
    /// A dialog was answered.
    DialogClosed(BrowserTabId),
    /// A page requested a file chooser.
    FileChooserOpened(BrowserTabId),
    /// A download started, moved, finished or was refused.
    ///
    /// The panel renders these as a download popup: what is arriving, how far
    /// along it is, where it landed — or that downloads are off, which is the
    /// only answer a page gets then.
    Download(Box<BrowserDownload>),
    /// A tab appeared because the page opened one — `target="_blank"` or
    /// `window.open` — exactly as it would in a real browser. The panel opens a
    /// preview tab for it.
    TabOpened {
        session_id: BrowserSessionId,
        tab_id: BrowserTabId,
    },
    /// A tab's URL, title or loading state changed.
    TabChanged(BrowserTabId),
    /// A tab was closed or reclaimed.
    TabClosed(BrowserTabId),
    /// A development server was detected in terminal output.
    DevServerDetected {
        workspace_id: Option<WorkspaceId>,
        origin: String,
    },
    /// Whether an Agent session is actively driving the embedded browser.
    ///
    /// Emitted when an Agent invokes a browser tool (when not paused) or when
    /// control is handed back to the Agent, and cleared when paused, closed,
    /// emptied of tabs, or shut down.
    AgentControlChanged {
        agent_session_id: VibexSessionId,
        active: bool,
    },
    /// A sandboxed UI surface sent a serialized bridge payload via `window.__vibexBridge`.
    UiBridgeMessage {
        tab_id: BrowserTabId,
        payload: String,
    },
}

/// A page's icon, for the panel's preview tab.
///
/// The bytes travel with the runtime's answer rather than the panel fetching
/// them: on a paired runtime the panel cannot reach the site at all, and the
/// icon is what makes a browser tab look like a browser tab.
#[derive(Clone, PartialEq, Eq)]
pub struct BrowserFavicon {
    pub bytes: Vec<u8>,
    pub mime: String,
}

impl std::fmt::Debug for BrowserFavicon {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BrowserFavicon")
            .field("mime", &self.mime)
            .field("bytes_len", &self.bytes.len())
            .finish()
    }
}

/// Identifies the owner of a browser session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BrowserSessionKey {
    /// The session belongs to an agent session.
    Agent(VibexSessionId),
    /// The session backs the human-facing panel for a workspace.
    Workspace(WorkspaceId),
    /// A session with no owner; used by probes and tests.
    Anonymous,
}

/// Input coming from the panel, in viewport CSS pixels.
#[derive(Debug, Clone)]
pub enum BrowserInput {
    MouseMove {
        x: f64,
        y: f64,
        /// Bitmask of the buttons held during the move.
        ///
        /// Chrome reads this to decide whether the move is a drag: without it a
        /// scrollbar drag, a text selection and an HTML5 drag never start.
        buttons: i32,
    },
    MouseDown {
        x: f64,
        y: f64,
        button: String,
        click_count: i32,
        modifiers: i32,
    },
    MouseUp {
        x: f64,
        y: f64,
        button: String,
        click_count: i32,
        modifiers: i32,
    },
    Wheel {
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    },
    /// A raw key event. `event_type` is `keyDown`, `keyUp` or `rawKeyDown`.
    Key {
        event_type: String,
        key: String,
        code: String,
        text: Option<String>,
        modifiers: i32,
        windows_key_code: i32,
    },
    /// Committed IME or paste text. Composition is drawn client-side and only
    /// the committed string is sent to the page.
    InsertText { text: String },
    /// Panel resize in CSS pixels; drives `Emulation.setDeviceMetricsOverride`.
    Resize {
        width: u32,
        height: u32,
        device_scale_factor: f64,
    },
}

/// Context for one tool call.
#[derive(Debug, Clone)]
pub struct BrowserToolContext {
    pub session_id: BrowserSessionId,
    pub agent_session_id: Option<VibexSessionId>,
    pub workspace_id: Option<WorkspaceId>,
    /// Roots the agent is authorized to read from. Uploads and local previews
    /// are confined to these.
    pub authorized_roots: Vec<PathBuf>,
    pub tier: BrowserToolTier,
    /// Origins the human approved for exactly one retry.
    ///
    /// A one-off "approve" on the card must let *this* call through and no
    /// other, so the approval travels with the retry instead of being written
    /// into the session's remembered grants.
    pub approved_origins: Vec<String>,
}

impl BrowserToolContext {
    /// The same call context, carrying one human approval for a retry.
    pub fn with_approved_origin(&self, origin: impl Into<String>) -> Self {
        let mut next = self.clone();
        next.approved_origins = vec![origin.into()];
        next
    }
}

/// Service configuration.
#[derive(Debug, Clone)]
pub struct BrowserServiceConfig {
    /// Runtime data directory. Browser profiles live under `<home>/browser`.
    pub home_dir: PathBuf,
    /// Extra flags appended to every launch.
    pub extra_flags: Vec<String>,
    /// When false the service reports `FeatureDisabled` and never launches.
    pub enabled: bool,
    /// Origins approved before the service started, loaded from the durable
    /// allowlist.
    pub origin_grants: Vec<String>,
}

impl BrowserServiceConfig {
    pub fn new(home_dir: impl Into<PathBuf>) -> Self {
        Self {
            home_dir: home_dir.into(),
            extra_flags: Vec::new(),
            enabled: true,
            origin_grants: Vec::new(),
        }
    }
}

/// Per-tab diagnostics buffers.
#[derive(Debug, Default)]
pub(crate) struct TabDiagnostics {
    pub(crate) console: VecDeque<BrowserConsoleEntry>,
    pub(crate) network: VecDeque<BrowserNetworkEntry>,
    pub(crate) console_sequence: u64,
    pub(crate) network_sequence: u64,
}

impl TabDiagnostics {
    pub(crate) fn push_console(&mut self, mut entry: BrowserConsoleEntry) {
        self.console_sequence += 1;
        entry.sequence = self.console_sequence;
        self.console.push_back(entry);
        while self.console.len() > BROWSER_MAX_DIAGNOSTIC_ENTRIES {
            self.console.pop_front();
        }
    }

    pub(crate) fn push_network(&mut self, mut entry: BrowserNetworkEntry) {
        self.network_sequence += 1;
        entry.sequence = self.network_sequence;
        self.network.push_back(entry);
        while self.network.len() > BROWSER_MAX_DIAGNOSTIC_ENTRIES {
            self.network.pop_front();
        }
    }
}

/// One live tab.
pub(crate) struct TabRecord {
    pub(crate) tab_id: BrowserTabId,
    pub(crate) target_id: String,
    pub(crate) session_id: String,
    pub(crate) owner: BrowserTabOwner,
    pub(crate) agent_session_id: Option<VibexSessionId>,
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) status: BrowserTabStatus,
    /// Incremented whenever earlier refs stop being valid.
    pub(crate) generation: u64,
    pub(crate) elements: Vec<PrunedElement>,
    pub(crate) created_at_ms: i64,
    pub(crate) last_activity_at_ms: i64,
    /// Latest encoded frame.
    pub(crate) frame: watch::Sender<Option<BrowserFrame>>,
    pub(crate) frame_sequence: Arc<AtomicU64>,
    /// The `sessionId` field Chrome expects back on `screencastFrameAck`.
    pub(crate) frame_ack_session_id: Option<i64>,
    pub(crate) screencast_active: bool,
    /// What the panel asked the encoder for. Kept on the tab because a
    /// viewport change or a stream recovery restarts the screencast without
    /// the client asking again.
    pub(crate) frame_quality: BrowserCaptureQuality,
    pub(crate) diagnostics: TabDiagnostics,
    /// In-flight requests keyed by CDP request id, valued by diagnostic
    /// sequence, so a later failure or response updates the same row.
    pub(crate) pending_requests: HashMap<String, u64>,
    /// Flattened sessions for cross-origin child frames.
    pub(crate) child_sessions: Vec<String>,
    /// Non-zero while an agent operation is running; keeps reclamation away.
    pub(crate) active_operations: Arc<AtomicU64>,
    /// Set when a human takes over; the next agent action fails explicitly.
    pub(crate) aborted: Arc<AtomicBool>,
    pub(crate) pending_dialog: Option<BrowserDialogRequest>,
    pub(crate) file_chooser_pending: bool,
    pub(crate) file_chooser_backend_node: Option<i64>,
    pub(crate) viewport: (u32, u32, f64),
    /// The browser host's density before the tab's device emulation is applied.
    pub(crate) host_device_scale_factor: f64,
    /// Navigation history position, kept for the panel's back/forward buttons.
    pub(crate) can_go_back: bool,
    pub(crate) can_go_forward: bool,
}

impl TabRecord {
    pub(crate) fn descriptors(&self) -> BrowserTab {
        BrowserTab {
            tab_id: self.tab_id.clone(),
            url: self.url.clone(),
            title: self.title.clone(),
            status: self.status,
            owner: self.owner,
            agent_session_id: self.agent_session_id.clone(),
            created_at_ms: self.created_at_ms,
            last_activity_at_ms: self.last_activity_at_ms,
            generation: self.generation,
            can_go_back: self.can_go_back,
            can_go_forward: self.can_go_forward,
        }
    }

    pub(crate) fn domain(&self) -> Option<String> {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_string))
    }
}

/// One browser session: a set of tabs plus an execution ledger.
pub(crate) struct SessionRecord {
    pub(crate) session_id: BrowserSessionId,
    pub(crate) key: BrowserSessionKey,
    workspace_id: Option<WorkspaceId>,
    pub(crate) tabs: Vec<BrowserTabId>,
    pub(crate) active_tab_id: Option<BrowserTabId>,
    pub(crate) agent_tab_id: Option<BrowserTabId>,
    pub(crate) execution_source: BrowserExecutionSource,
    pub(crate) user_engaged: bool,
    pub(crate) ledger: VecDeque<BrowserActionRecord>,
    pub(crate) created_at_ms: i64,
    pub(crate) last_activity_at_ms: i64,
    pub(crate) recorder: BrowserRecorder,
}

impl SessionRecord {
    pub(crate) fn snapshot(&self, tabs: &HashMap<BrowserTabId, TabRecord>) -> BrowserSession {
        BrowserSession {
            session_id: self.session_id.clone(),
            workspace_id: self.workspace_id.clone(),
            tabs: self
                .tabs
                .iter()
                .filter_map(|tab_id| tabs.get(tab_id).map(TabRecord::descriptors))
                .collect(),
            active_tab_id: self.active_tab_id.clone(),
            agent_tab_id: self.agent_tab_id.clone(),
            execution_source: self.execution_source,
            user_engaged: self.user_engaged,
            recording: self.recorder.is_active(),
            created_at_ms: self.created_at_ms,
            last_activity_at_ms: self.last_activity_at_ms,
        }
    }
}

/// Everything mutable the service owns.
///
/// Crate-visible so the tool executor can read tab state without a second
/// layer of accessors for every field.
pub(crate) struct ServiceState {
    pub(crate) process: Option<BrowserProcess>,
    pub(crate) sessions: BTreeMap<BrowserSessionId, SessionRecord>,
    pub(crate) tabs: HashMap<BrowserTabId, TabRecord>,
    pub(crate) availability: BrowserAvailability,
    pub(crate) last_activity_ms: i64,
    /// Origins the human approved, matched exactly (scheme, host and port).
    pub(crate) granted_origins: Vec<String>,
    /// Origins positively identified as a development server, per workspace.
    ///
    /// Keyed by workspace because the exemption exists for *this* project's dev
    /// server: a process-wide list would let a server detected in one workspace
    /// skip approval for every other workspace's sessions.
    pub(crate) dev_server_origins: BTreeMap<WorkspaceId, Vec<String>>,
    /// Targets that existed before discovery was switched on. They are not
    /// tabs: the browser's own startup target is the only one today, and
    /// adopting it would show an empty tab the user never opened.
    pub(crate) ignored_targets: HashSet<String>,
}

impl ServiceState {
    /// The dev-server exemptions that apply to one workspace's sessions.
    ///
    /// A session with no workspace gets none: an exemption is only meaningful
    /// for the project whose terminal printed the URL.
    pub(crate) fn dev_server_origins_for(&self, workspace_id: Option<&WorkspaceId>) -> Vec<String> {
        workspace_id
            .and_then(|workspace| self.dev_server_origins.get(workspace))
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn push_ledger(&mut self, record: BrowserActionRecord) {
        if let Some(session) = self.sessions.get_mut(&record.session_id) {
            session.last_activity_at_ms = record.at_ms;
            session.ledger.push_back(record);
            while session.ledger.len() > BROWSER_MAX_SESSION_LEDGER_ITEMS {
                session.ledger.pop_front();
            }
        }
    }

    pub(crate) fn tab_by_cdp_session(&mut self, session_id: &str) -> Option<&mut TabRecord> {
        self.tabs
            .values_mut()
            .find(|tab| tab.session_id == session_id)
    }

    fn sessions_for_tab(&self, tab_id: &BrowserTabId) -> Vec<BrowserSessionId> {
        self.sessions
            .iter()
            .filter(|(_, session)| session.tabs.contains(tab_id))
            .map(|(id, _)| id.clone())
            .collect()
    }
}

/// A snapshot of the latest frame plus the ack obligation.
pub struct BrowserFrameSubscription {
    tab_id: BrowserTabId,
    receiver: watch::Receiver<Option<BrowserFrame>>,
    inner: Arc<BrowserInner>,
    last_sequence: u64,
    dropped: u64,
}

impl std::fmt::Debug for BrowserFrameSubscription {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BrowserFrameSubscription")
            .field("tab_id", &self.tab_id)
            .field("last_sequence", &self.last_sequence)
            .field("dropped", &self.dropped)
            .finish()
    }
}

impl BrowserFrameSubscription {
    pub fn tab_id(&self) -> &BrowserTabId {
        &self.tab_id
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped
    }

    /// Waits for the next frame and acknowledges the previous one.
    ///
    /// The acknowledgement is what lets Chrome encode the next frame, so a
    /// caller that stops calling `next` stops the stream at the source.
    pub async fn next(&mut self) -> Option<BrowserFrame> {
        loop {
            {
                let current = self.receiver.borrow().clone();
                if let Some(frame) = current
                    && frame.sequence != self.last_sequence
                {
                    if self.last_sequence != 0 && frame.sequence > self.last_sequence + 1 {
                        self.dropped += frame.sequence - self.last_sequence - 1;
                    }
                    self.last_sequence = frame.sequence;
                    let tab_id = self.tab_id.clone();
                    let inner = Arc::clone(&self.inner);
                    // The ack is fire-and-forget: blocking the consumer on a
                    // round trip would make the stream feel laggy.
                    tokio::spawn(async move { inner.ack_frame(&tab_id).await });
                    return Some(frame);
                }
            }
            if self.receiver.changed().await.is_err() {
                return None;
            }
        }
    }
}

/// One option of a page `<select>`, as the panel's fallback menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserSelectOption {
    pub value: String,
    pub label: String,
}

/// A `<select>` the panel offers to drive itself.
///
/// `index` locates the element among the page's selects for the call that
/// applies the choice; a live element handle cannot survive between two CDP
/// evaluations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserSelectMenu {
    pub index: u32,
    pub value: String,
    pub options: Vec<BrowserSelectOption>,
}

/// The outcome of one tool call.
#[derive(Debug, Clone)]
pub struct BrowserToolOutcome {
    pub text: String,
    pub is_error: bool,
    /// Images to return as MCP image content.
    pub images: Vec<BrowserImageContent>,
    /// Ledger entries produced by this call.
    pub records: Vec<BrowserActionRecord>,
    /// A dialog the page is blocked on, if one opened during the call.
    pub dialog: Option<BrowserDialogRequest>,
    /// A file chooser the panel must answer.
    pub file_chooser_tab: Option<BrowserTabId>,
}

/// One image returned to an agent.
#[derive(Debug, Clone)]
pub struct BrowserImageContent {
    pub mime_type: String,
    pub base64: String,
}

/// Keeps a session's tabs out of the reclaimer while a tool call runs.
///
/// The reclaimer reads `TabRecord::active_operations`; without something that
/// increments it that guard is permanently true and a tab an Agent is midway
/// through using can be closed as idle.
pub(crate) struct ActiveOperationGuard {
    counters: Vec<Arc<AtomicU64>>,
}

impl Drop for ActiveOperationGuard {
    fn drop(&mut self) {
        for counter in &self.counters {
            counter.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl BrowserToolOutcome {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
            images: Vec::new(),
            records: Vec::new(),
            dialog: None,
            file_chooser_tab: None,
        }
    }

    /// Renders a typed failure as a tool result.
    ///
    /// The message is the tool's own text, so the model sees an actionable
    /// explanation rather than a transport error.
    pub fn error(error: &BrowserError) -> Self {
        Self {
            text: error.message.clone(),
            is_error: true,
            images: Vec::new(),
            records: Vec::new(),
            dialog: None,
            file_chooser_tab: None,
        }
    }
}

/// Download policy and the bookkeeping a completion needs.
#[derive(Debug)]
pub(crate) struct DownloadsState {
    /// False by default: a page never chooses to write to this machine.
    pub(crate) enabled: bool,
    /// The runtime's own download directory, created on first use.
    pub(crate) dir: PathBuf,
    /// In-flight downloads by Chrome's guid, holding the name the runtime
    /// chose for the finished file.
    pub(crate) pending: HashMap<String, PendingDownload>,
    /// Guids `Browser.downloadWillBegin` has already been handled for.
    ///
    /// Chrome announces one download once per session that carries a download
    /// behaviour: the browser-level policy [`BrowserService::set_downloads_enabled`]
    /// installs, and the per-tab behaviour every tab is prepared with both
    /// apply. Every announcement carries the same guid, so the runtime keeps
    /// the first and drops the repeats — otherwise one refused save produced
    /// two notifications and two ledger rows.
    pub(crate) announced: Vec<String>,
}

/// How many guid announcements are remembered.
///
/// A download can be announced twice in quick succession; nothing older than
/// the last few downloads can still be waiting for its second announcement.
const MAX_ANNOUNCED_DOWNLOADS: usize = 64;

/// One download the panel can show.
///
/// The guid is Chrome's, and is what identifies a download across its progress
/// events: the suggested name is not unique, two saves of `report.pdf` are two
/// downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserDownload {
    /// Chrome's identifier for this download.
    pub guid: String,
    pub tab_id: BrowserTabId,
    /// The sanitized name the runtime will write, not the page's suggestion.
    pub file_name: String,
    pub url: String,
    pub received_bytes: u64,
    /// Zero until Chrome reports a size; the panel shows a busy bar then.
    pub total_bytes: u64,
    pub state: BrowserDownloadState,
    /// Where the finished file landed.
    pub path: Option<PathBuf>,
    /// The runtime's download directory.
    ///
    /// It travels with every event because the panel's "open downloads folder"
    /// button needs it before a file exists — a download that is still running,
    /// or one that was refused, has no `path` yet.
    pub directory: PathBuf,
}

/// Where one download stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserDownloadState {
    /// Chrome is writing the file.
    InProgress,
    /// The file is in the runtime's download directory.
    Completed,
    /// Chrome gave up on the download.
    Canceled,
    /// Downloads are turned off, so the runtime refused to write anything.
    Blocked,
}

/// One download Chrome has announced.
#[derive(Debug, Clone)]
pub(crate) struct PendingDownload {
    pub(crate) tab_id: BrowserTabId,
    pub(crate) session_id: String,
    pub(crate) file_name: String,
    pub(crate) url: String,
    pub(crate) received_bytes: u64,
    pub(crate) total_bytes: u64,
}

/// The runtime's download directory under its data home.
///
/// Deliberately outside the workspace: a page must not be able to drop a file
/// into a project directory where a later build step might pick it up.
fn downloads_dir(home_dir: &Path) -> PathBuf {
    home_dir.join("downloads")
}

pub(crate) struct BrowserInner {
    pub(crate) config: RwLock<BrowserServiceConfig>,
    pub(crate) state: Mutex<ServiceState>,
    events: broadcast::Sender<BrowserServiceEvent>,
    launch_lock: Mutex<()>,
    /// Non-zero while `create_tab` is waiting for `Target.createTarget`.
    ///
    /// The discovery event for a target the runtime creates itself can reach
    /// the event pump before the tab record exists; adopting it there would
    /// show the same page twice. Events are ignored while a create is in
    /// flight, and the returned target id is remembered either way.
    creating_targets: AtomicUsize,
    event_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    reaper_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    shutting_down: AtomicBool,
    /// Set while a login-state import is running.
    ///
    /// An import writes cookies and localStorage into the profile from a hidden
    /// tab; a second import interleaving with it would race the same stores.
    import_in_progress: AtomicBool,
    /// One dev-server scanner per workspace, fed by the runtime's PTY reader.
    dev_servers: std::sync::Mutex<HashMap<WorkspaceId, crate::devserver::DevServerScanner>>,
    /// Where a permitted download lands, and whether downloads are permitted.
    ///
    /// The directory is the runtime's, never the page's: with downloads allowed
    /// Chrome saves under the guid it reports and the runtime renames the file
    /// to the sanitized name it chose. A page can therefore influence the name
    /// and nothing else.
    downloads: Mutex<DownloadsState>,
    /// The runtime the readiness probes are spawned on. `None` when the service
    /// was built outside a Tokio runtime, where the detector stays dormant.
    runtime: Option<tokio::runtime::Handle>,
}

/// The browser domain service.
#[derive(Clone)]
pub struct BrowserService {
    inner: Arc<BrowserInner>,
}

impl std::fmt::Debug for BrowserService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BrowserService")
            .finish_non_exhaustive()
    }
}

impl BrowserService {
    /// Creates the service. No browser is launched until it is needed.
    pub fn new(config: BrowserServiceConfig) -> Self {
        let (events, _) = broadcast::channel(256);
        let granted_origins = config.origin_grants.clone();
        let home_dir = config.home_dir.clone();
        let inner = Arc::new(BrowserInner {
            config: RwLock::new(config),
            state: Mutex::new(ServiceState {
                process: None,
                sessions: BTreeMap::new(),
                tabs: HashMap::new(),
                availability: discovery::availability(),
                last_activity_ms: unix_timestamp_ms(),
                granted_origins,
                dev_server_origins: BTreeMap::new(),
                ignored_targets: HashSet::new(),
            }),
            events,
            launch_lock: Mutex::new(()),
            creating_targets: AtomicUsize::new(0),
            event_task: Mutex::new(None),
            reaper_task: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            import_in_progress: AtomicBool::new(false),
            dev_servers: std::sync::Mutex::new(HashMap::new()),
            downloads: Mutex::new(DownloadsState {
                enabled: false,
                dir: downloads_dir(&home_dir),
                pending: HashMap::new(),
                announced: Vec::new(),
            }),
            runtime: tokio::runtime::Handle::try_current().ok(),
        });
        Self { inner }
    }

    /// Starts the idle reaper. Called once by the runtime composition root.
    pub async fn start_background_tasks(&self) {
        let mut guard = self.inner.reaper_task.lock().await;
        if guard.is_some() {
            return;
        }
        let service = self.clone();
        *guard = Some(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(BROWSER_IDLE_SWEEP);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                if service.inner.shutting_down.load(Ordering::SeqCst) {
                    return;
                }
                service.reap_idle().await;
            }
        }));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BrowserServiceEvent> {
        self.inner.events.subscribe()
    }

    /// Current availability report.
    pub async fn availability(&self) -> BrowserAvailability {
        self.inner.state.lock().await.availability.clone()
    }

    /// Re-runs browser detection.
    pub async fn refresh_availability(&self) -> BrowserAvailability {
        let availability = discovery::availability();
        self.inner.state.lock().await.availability = availability.clone();
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::Availability(availability.clone()));
        availability
    }

    /// Allows or denies downloads for the browser this service runs.
    ///
    /// Denied by default, and the change reaches tabs that are already open:
    /// the policy is a property of the browser, and a page that was opened
    /// before the setting changed must not keep the old one.
    pub async fn set_downloads_enabled(&self, enabled: bool) {
        let behavior = {
            let mut downloads = self.inner.downloads.lock().await;
            if downloads.enabled == enabled {
                return;
            }
            downloads.enabled = enabled;
            download_behavior(downloads.enabled, &downloads.dir)
        };
        // The directory has to exist before Chrome is told to write into it;
        // creating it lazily would drop the first download.
        if enabled {
            let dir = self.inner.downloads.lock().await.dir.clone();
            let _ = tokio::fs::create_dir_all(&dir).await;
        }
        let connection = {
            let state = self.inner.state.lock().await;
            state.process.as_ref().map(BrowserProcess::connection)
        };
        if let Some(connection) = connection {
            let _ = connection
                .command(
                    "Browser.setDownloadBehavior",
                    behavior,
                    Duration::from_millis(BROWSER_CDP_COMMAND_TIMEOUT_MS),
                )
                .await;
        }
    }

    /// Whether downloads are currently allowed.
    pub async fn downloads_enabled(&self) -> bool {
        self.inner.downloads.lock().await.enabled
    }

    /// The directory permitted downloads are written to.
    pub async fn downloads_dir(&self) -> PathBuf {
        self.inner.downloads.lock().await.dir.clone()
    }

    /// Records the origins the runtime identified as one workspace's
    /// development servers. Only these skip domain approval on loopback.
    pub async fn set_dev_server_origins(&self, workspace_id: &WorkspaceId, origins: Vec<String>) {
        let mut state = self.inner.state.lock().await;
        if origins.is_empty() {
            state.dev_server_origins.remove(workspace_id);
        } else {
            state
                .dev_server_origins
                .insert(workspace_id.clone(), origins);
        }
    }

    /// Reports a development server found in terminal output.
    pub async fn report_dev_server(&self, workspace_id: Option<WorkspaceId>, origin: String) {
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::DevServerDetected {
                workspace_id,
                origin,
            });
    }

    /// Feeds one read of terminal output to the dev-server detector.
    ///
    /// Called from the PTY reader thread, so this never awaits and never
    /// blocks: the scanner only keeps a bounded tail per workspace, and a
    /// candidate is reported once its port actually answers — the banner a dev
    /// server prints comes before it is listening, and a URL in a log line is
    /// not a server. A detected origin joins the workspace's allow-list, which
    /// is what lets the panel and the Agent reach the project's own dev server
    /// without a domain approval; public hosts never match, so the list cannot
    /// be widened by printing a URL.
    pub fn observe_terminal_output(&self, workspace_id: &WorkspaceId, chunk: &str) {
        let Some(runtime) = self.inner.runtime.clone() else {
            return;
        };
        let candidates = {
            let mut scanners = self
                .inner
                .dev_servers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !scanners.contains_key(workspace_id) {
                while scanners.len() >= MAX_DEV_SERVER_WORKSPACES {
                    let Some(evict_key) = scanners.keys().next().cloned() else {
                        break;
                    };
                    scanners.remove(&evict_key);
                }
            }
            scanners
                .entry(workspace_id.clone())
                .or_default()
                .push(chunk)
        };
        // `push` yields `(origin, host, port)` for every URL it has not
        // reported before.
        for (origin, host, port) in candidates {
            let service = self.clone();
            let workspace_id = workspace_id.clone();
            runtime.spawn(async move {
                if crate::devserver::probe_candidate(&host, port).await {
                    service.register_dev_server(workspace_id, origin).await;
                }
            });
        }
    }

    /// Records a dev server that answered on its port.
    async fn register_dev_server(&self, workspace_id: WorkspaceId, origin: String) {
        let origin = vibex_core::normalize_origin(&origin);
        let added = {
            let mut state = self.inner.state.lock().await;
            let known = state
                .dev_server_origins
                .entry(workspace_id.clone())
                .or_default();
            if known.iter().any(|existing| existing == &origin) {
                false
            } else {
                known.push(origin.clone());
                true
            }
        };
        if added {
            let _ = self
                .inner
                .events
                .send(BrowserServiceEvent::DevServerDetected {
                    workspace_id: Some(workspace_id),
                    origin,
                });
        }
    }

    /// Grants one origin for the lifetime of the runtime process. The approval
    /// card's "always allow" action is what calls this; the runtime keeps no
    /// permission policy store of its own.
    ///
    /// The grant is matched against the full origin, so approving a dev server
    /// does not open every other port on the same host.
    pub async fn grant_origin(&self, origin: &str) {
        let mut state = self.inner.state.lock().await;
        let origin = vibex_core::normalize_origin(origin);
        if !state.granted_origins.contains(&origin) {
            state.granted_origins.push(origin);
        }
    }

    /// Replaces the in-memory grants, seeding the durable allowlist at startup.
    pub async fn seed_origin_grants(&self, origins: Vec<String>) {
        let mut state = self.inner.state.lock().await;
        for origin in origins {
            let origin = vibex_core::normalize_origin(&origin);
            if !state.granted_origins.contains(&origin) {
                state.granted_origins.push(origin);
            }
        }
    }

    /// Revokes every origin grant.
    pub async fn clear_origin_grants(&self) {
        self.inner.state.lock().await.granted_origins.clear();
    }

    /// Origins positively identified as one workspace's development servers.
    ///
    /// Only these skip the private-network approval on loopback; the list is
    /// filled by the terminal detector, and an origin joins it only after its
    /// port answered.
    pub async fn dev_server_origins(&self, workspace_id: &WorkspaceId) -> Vec<String> {
        self.inner
            .state
            .lock()
            .await
            .dev_server_origins_for(Some(workspace_id))
    }

    /// Origins granted for this runtime process.
    pub async fn granted_origins(&self) -> Vec<String> {
        self.inner.state.lock().await.granted_origins.clone()
    }

    /// Returns the session for a key, registering an in-memory record without
    /// launching a browser process.
    ///
    /// MCP handshakes (`initialize`, `tools/list`) authenticate against the
    /// session before any browser tool is invoked. Launching Chrome during
    /// token resolution would both spawn a browser for sessions that never use
    /// it and turn a missing or disabled browser (such as on a headless remote
    /// host) into an HTTP 401 `Unauthorized` error. Actual browser actions
    /// launch Chrome lazily via [`Self::create_tab`] / [`Self::ensure_process`].
    pub async fn ensure_session_without_launch(
        &self,
        key: BrowserSessionKey,
        workspace_id: Option<WorkspaceId>,
    ) -> BrowserSessionId {
        let now = unix_timestamp_ms();
        let mut state = self.inner.state.lock().await;
        if let Some(session) = state.sessions.values().find(|session| session.key == key) {
            return session.session_id.clone();
        }
        let session_id = BrowserSessionId::new();
        state.sessions.insert(
            session_id.clone(),
            SessionRecord {
                session_id: session_id.clone(),
                key,
                workspace_id,
                tabs: Vec::new(),
                active_tab_id: None,
                agent_tab_id: None,
                execution_source: BrowserExecutionSource::User,
                user_engaged: false,
                ledger: VecDeque::new(),
                created_at_ms: now,
                last_activity_at_ms: now,
                recorder: BrowserRecorder::new(),
            },
        );
        state.last_activity_ms = now;
        session_id
    }

    /// Returns the session for a key, creating it if needed and ensuring the
    /// browser process is running.
    pub async fn ensure_session(
        &self,
        key: BrowserSessionKey,
        workspace_id: Option<WorkspaceId>,
    ) -> BrowserResult<BrowserSessionId> {
        self.ensure_process().await?;
        Ok(self.ensure_session_without_launch(key, workspace_id).await)
    }

    /// Drops a session and every tab it owns.
    pub async fn close_session(&self, session_id: &BrowserSessionId) -> BrowserResult<()> {
        let (tab_ids, agent_session_id) = {
            let mut state = self.inner.state.lock().await;
            let Some(session) = state.sessions.remove(session_id) else {
                return Ok(());
            };
            for tab_id in &session.tabs {
                state.tabs.remove(tab_id);
            }
            let agent_session_id = match session.key {
                BrowserSessionKey::Agent(id) => Some(id),
                _ => None,
            };
            (session.tabs, agent_session_id)
        };
        for tab_id in &tab_ids {
            let _ = self.close_target(tab_id).await;
        }
        for tab_id in tab_ids {
            let _ = self
                .inner
                .events
                .send(BrowserServiceEvent::TabClosed(tab_id));
        }
        if let Some(agent_session_id) = agent_session_id {
            self.emit_agent_control_changed(agent_session_id, false);
        }
        Ok(())
    }

    /// Snapshot of one session.
    pub async fn session_snapshot(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserResult<BrowserSessionSnapshot> {
        let state = self.inner.state.lock().await;
        let session = state.sessions.get(session_id).ok_or_else(|| {
            BrowserError::validation(
                "browser_session_not_found",
                "the browser session was not found",
            )
        })?;
        Ok(BrowserSessionSnapshot {
            session: session.snapshot(&state.tabs),
            ledger: session.ledger.iter().cloned().collect(),
            availability: state.availability.clone(),
        })
    }

    /// Every live session.
    pub async fn sessions(&self) -> Vec<BrowserSession> {
        let state = self.inner.state.lock().await;
        state
            .sessions
            .values()
            .map(|session| session.snapshot(&state.tabs))
            .collect()
    }

    /// Agent sessions currently marked as driving the embedded browser.
    ///
    /// A paused session reports [`BrowserExecutionSource::User`] or has an
    /// aborted tab, and an empty session has no active page left to drive.
    pub async fn active_agent_control_sessions(&self) -> Vec<VibexSessionId> {
        let state = self.inner.state.lock().await;
        state
            .sessions
            .values()
            .filter_map(|session| {
                let BrowserSessionKey::Agent(agent_session_id) = &session.key else {
                    return None;
                };
                if session.execution_source != BrowserExecutionSource::Agent {
                    return None;
                }
                let has_aborted_tab = session
                    .tabs
                    .iter()
                    .filter_map(|tab_id| state.tabs.get(tab_id))
                    .any(|tab| tab.aborted.load(Ordering::SeqCst));
                if has_aborted_tab {
                    return None;
                }
                let has_active_operation = session
                    .tabs
                    .iter()
                    .filter_map(|tab_id| state.tabs.get(tab_id))
                    .any(|tab| tab.active_operations.load(Ordering::SeqCst) > 0);
                (!session.tabs.is_empty() || has_active_operation).then(|| agent_session_id.clone())
            })
            .collect()
    }

    pub(crate) fn emit_agent_control_changed(
        &self,
        agent_session_id: VibexSessionId,
        active: bool,
    ) {
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::AgentControlChanged {
                agent_session_id,
                active,
            });
    }

    /// The session id for a key, if it already exists.
    pub async fn session_for_key(&self, key: &BrowserSessionKey) -> Option<BrowserSessionId> {
        self.inner
            .state
            .lock()
            .await
            .sessions
            .values()
            .find(|session| &session.key == key)
            .map(|session| session.session_id.clone())
    }

    /// The ledger for a session.
    pub async fn ledger(&self, session_id: &BrowserSessionId) -> Vec<BrowserActionRecord> {
        self.inner
            .state
            .lock()
            .await
            .sessions
            .get(session_id)
            .map(|session| session.ledger.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Subscribes to a tab's screencast frames and turns the stream on.
    ///
    /// `quality` is stored on the tab before the encoder starts, so a later
    /// restart — a viewport change, a recovered stream — keeps the reader's
    /// choice without the client having to repeat it.
    pub async fn subscribe_frames(
        &self,
        tab_id: &BrowserTabId,
        quality: BrowserCaptureQuality,
    ) -> BrowserResult<BrowserFrameSubscription> {
        let (receiver, session, connection, target_id) = {
            let mut state = self.inner.state.lock().await;
            let connection = state
                .process
                .as_ref()
                .map(BrowserProcess::connection)
                .ok_or_else(browser_not_running)?;
            let tab = state.tabs.get_mut(tab_id).ok_or_else(|| {
                BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
            })?;
            tab.frame_quality = quality;
            (
                tab.frame.subscribe(),
                CdpSession::new(
                    Arc::clone(&connection),
                    tab.session_id.clone(),
                    tab.target_id.clone(),
                ),
                connection,
                tab.target_id.clone(),
            )
        };
        // The panel is showing this tab now, so make it the browser's active
        // target the way clicking a tab in a real browser does. Chrome marks the
        // others hidden, and a page that believes it is hidden may pause its own
        // timers and animations — which is indistinguishable from a frozen tab.
        let _ = connection
            .command(
                "Target.activateTarget",
                json!({ "targetId": target_id }),
                Duration::from_millis(SHORT_TIMEOUT_MS),
            )
            .await;
        self.start_screencast(&session).await?;
        {
            let mut state = self.inner.state.lock().await;
            if let Some(tab) = state.tabs.get_mut(tab_id) {
                tab.screencast_active = true;
            }
        }
        Ok(BrowserFrameSubscription {
            tab_id: tab_id.clone(),
            receiver,
            inner: Arc::clone(&self.inner),
            last_sequence: 0,
            dropped: 0,
        })
    }

    /// Turns off screencast for a tab.
    ///
    /// The target stays alive and page state is preserved: switching panel tabs
    /// must never reload the page. Only the expensive part — encoding frames —
    /// stops.
    pub async fn stop_screencast(&self, tab_id: &BrowserTabId) {
        let session = {
            let mut state = self.inner.state.lock().await;
            let connection = state.process.as_ref().map(BrowserProcess::connection);
            let Some(tab) = state.tabs.get_mut(tab_id) else {
                return;
            };
            if !tab.screencast_active {
                return;
            }
            tab.screencast_active = false;
            connection.map(|connection| {
                CdpSession::new(connection, tab.session_id.clone(), tab.target_id.clone())
            })
        };
        if let Some(session) = session {
            let _ = cdp(&session, "Page.stopScreencast", json!({}), SHORT_TIMEOUT_MS).await;
        }
    }

    /// Applies a new viewport in CSS pixels. Debounced by the caller.
    ///
    /// Display density only controls raster resolution. Encoder limits must
    /// never shrink the layout viewport or change its aspect ratio.
    pub async fn set_viewport(
        &self,
        tab_id: &BrowserTabId,
        width: u32,
        height: u32,
        device_scale_factor: f64,
    ) -> BrowserResult<()> {
        let width = width.max(1);
        let height = height.max(1);
        let device_scale_factor = if device_scale_factor.is_finite() && device_scale_factor > 0.0 {
            device_scale_factor.clamp(0.25, 8.0)
        } else {
            1.0
        };
        let (session, screencast_active, host_device_scale_factor) = {
            let mut state = self.inner.state.lock().await;
            let connection = state
                .process
                .as_ref()
                .map(BrowserProcess::connection)
                .ok_or_else(browser_not_running)?;
            let tab = state.tabs.get_mut(tab_id).ok_or_else(|| {
                BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
            })?;
            if tab.viewport == (width, height, device_scale_factor) {
                return Ok(());
            }
            tab.viewport = (width, height, device_scale_factor);
            let screencast_active = tab.screencast_active;
            (
                CdpSession::new(connection, tab.session_id.clone(), tab.target_id.clone()),
                screencast_active,
                tab.host_device_scale_factor,
            )
        };
        apply_viewport(
            &session,
            (width, height, device_scale_factor),
            host_device_scale_factor,
        )
        .await?;
        if screencast_active {
            // The encoder budget follows the panel size so nothing larger than
            // the display is ever encoded.
            self.start_screencast(&session).await?;
        }
        Ok(())
    }

    /// Dispatches a panel input event to the page.
    ///
    /// Human input is not a takeover. A reader who scrolls, clicks or types
    /// while the Agent works is doing what a browser is for, and the Agent's
    /// next call must not fail because of it — the two only race when the human
    /// asks for the wheel, through the panel's pause control or
    /// `request_human_help`. The input still counts as activity, which is what
    /// keeps the idle reaper off a tab somebody is using.
    pub async fn dispatch_input(
        &self,
        tab_id: &BrowserTabId,
        mut input: BrowserInput,
    ) -> BrowserResult<()> {
        if let BrowserInput::Resize {
            width,
            height,
            device_scale_factor,
        } = input
        {
            return self
                .set_viewport(tab_id, width, height, device_scale_factor)
                .await;
        }
        let now = unix_timestamp_ms();
        let (session, input_scale) = {
            let mut state = self.inner.state.lock().await;
            let connection = state
                .process
                .as_ref()
                .map(BrowserProcess::connection)
                .ok_or_else(browser_not_running)?;
            let (session_id, target_id, input_scale) = {
                let tab = state.tabs.get_mut(tab_id).ok_or_else(|| {
                    BrowserError::validation(
                        "browser_tab_not_found",
                        "the browser tab was not found",
                    )
                })?;
                tab.last_activity_at_ms = now;
                (
                    tab.session_id.clone(),
                    tab.target_id.clone(),
                    tab.viewport.2 / tab.host_device_scale_factor,
                )
            };
            state.last_activity_ms = now;
            (
                CdpSession::new(connection, session_id, target_id),
                input_scale,
            )
        };
        // CDP mouse positions address the scaled host view. Public inputs and
        // DOM geometry remain CSS pixels. Wheel deltas already have CSS units
        // and must not be scaled along with the pointer's location.
        match &mut input {
            BrowserInput::MouseMove { x, y, .. }
            | BrowserInput::MouseDown { x, y, .. }
            | BrowserInput::MouseUp { x, y, .. }
            | BrowserInput::Wheel { x, y, .. } => {
                *x *= input_scale;
                *y *= input_scale;
            }
            _ => {}
        }
        let (method, params) = input_to_cdp(input);
        cdp(&session, method, params, BROWSER_CDP_COMMAND_TIMEOUT_MS).await?;
        Ok(())
    }

    /// Pauses the Agent's page actions on a tab at the human's request.
    ///
    /// The mirror of [`Self::resume_agent_operations`], and the only way a
    /// human pauses the Agent: the tab is marked aborted — every tool entry
    /// checks it and reports `browser_operation_aborted` — and the session is
    /// marked user-engaged so the panel and every other client can say why.
    /// `browser_request_help` uses the same pause when the Agent asks for a
    /// hand.
    pub async fn pause_agent_operations(&self, tab_id: &BrowserTabId) -> BrowserResult<()> {
        let now = unix_timestamp_ms();
        let (changed, agent_session_ids) = {
            let mut state = self.inner.state.lock().await;
            let Some(tab) = state.tabs.get_mut(tab_id) else {
                return Err(BrowserError::validation(
                    "browser_tab_not_found",
                    "the browser tab was not found",
                ));
            };
            tab.aborted.store(true, Ordering::SeqCst);
            tab.last_activity_at_ms = now;
            let session_ids = state.sessions_for_tab(tab_id);
            let mut agent_session_ids = Vec::new();
            for session_id in &session_ids {
                if let Some(session) = state.sessions.get_mut(session_id) {
                    session.execution_source = BrowserExecutionSource::User;
                    session.user_engaged = true;
                    session.last_activity_at_ms = now;
                    if let BrowserSessionKey::Agent(agent_session_id) = &session.key {
                        agent_session_ids.push(agent_session_id.clone());
                    }
                }
            }
            state.last_activity_ms = now;
            (session_ids, agent_session_ids)
        };
        for session_id in changed {
            let _ = self
                .inner
                .events
                .send(BrowserServiceEvent::SessionChanged(session_id));
        }
        for agent_session_id in agent_session_ids {
            self.emit_agent_control_changed(agent_session_id, false);
        }
        Ok(())
    }

    /// Hands a tab to the human because the Agent asked for help.
    ///
    /// The hand-over has to be real in both directions: the panel only shows the
    /// paused banner for a session that is `user_engaged`, and the Agent can
    /// only be said to be waiting if its next call on the tab is refused. That
    /// is what `tab.aborted` does — every tool entry checks it — so the Agent
    /// resumes exactly when the human hands the tab back. The human can also
    /// pause the Agent themselves, which is the same state.
    pub async fn request_human_help(&self, tab_id: &BrowserTabId) -> BrowserResult<()> {
        self.pause_agent_operations(tab_id).await
    }

    /// Marks every tab of a session as busy for the duration of one tool call.
    ///
    /// Returns a guard rather than a pair of calls so an early return or a panic
    /// cannot leave a tab marked busy forever.
    pub(crate) async fn begin_operation(
        &self,
        session_id: &BrowserSessionId,
    ) -> ActiveOperationGuard {
        let counters: Vec<Arc<AtomicU64>> = {
            let state = self.inner.state.lock().await;
            state
                .sessions
                .get(session_id)
                .map(|session| {
                    session
                        .tabs
                        .iter()
                        .filter_map(|tab_id| state.tabs.get(tab_id))
                        .map(|tab| Arc::clone(&tab.active_operations))
                        .collect()
                })
                .unwrap_or_default()
        };
        for counter in &counters {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        ActiveOperationGuard { counters }
    }

    /// Shuts the browser down. Called from the runtime's shutdown chain.
    pub async fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        if let Some(task) = self.inner.event_task.lock().await.take() {
            task.abort();
        }
        if let Some(task) = self.inner.reaper_task.lock().await.take() {
            task.abort();
        }
        let (process, agent_session_ids) = {
            let mut state = self.inner.state.lock().await;
            let agent_session_ids: Vec<VibexSessionId> = state
                .sessions
                .values()
                .filter_map(|session| match &session.key {
                    BrowserSessionKey::Agent(id) => Some(id.clone()),
                    _ => None,
                })
                .collect();
            state.tabs.clear();
            state.sessions.clear();
            (state.process.take(), agent_session_ids)
        };
        for agent_session_id in agent_session_ids {
            self.emit_agent_control_changed(agent_session_id, false);
        }
        if let Some(process) = process {
            process.shutdown().await;
        }
    }

    /// Evaluates a host-generated JavaScript snippet inside a tab to deliver
    /// an asynchronous UI surface bridge response (for example,
    /// `window.__vibexResolveBridge(...)`).
    pub async fn evaluate_ui_bridge_script(
        &self,
        tab_id: &BrowserTabId,
        expression: &str,
    ) -> BrowserResult<()> {
        let (_connection, session) = self.inner.tab_session(tab_id).await?;
        let _ = cdp(
            &session,
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": false,
                "awaitPromise": false,
            }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        Ok(())
    }

    /// What a click at this viewport point would open, when it lands on a
    /// single-choice `<select>`.
    ///
    /// Headless Chrome draws a select popup in browser UI, which the screencast
    /// never carries: without this the panel would swallow the click and show
    /// nothing. The element is located by its index among the page's selects so
    /// the choice can be applied by a later call.
    pub async fn select_menu_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserResult<Option<BrowserSelectMenu>> {
        let (_connection, session) = self.inner.tab_session(tab_id).await?;
        let script = format!(
            "(() => {{
               const el = document.elementFromPoint({x}, {y});
               if (!el || el.tagName !== 'SELECT' || el.multiple) return null;
               const index = Array.from(document.querySelectorAll('select')).indexOf(el);
               if (index < 0) return null;
               return {{
                 index,
                 value: el.value,
                 options: Array.from(el.options).map((option) => ({{
                   value: option.value,
                   label: option.text,
                 }})),
               }};
             }})()"
        );
        let result = cdp(
            &session,
            "Runtime.evaluate",
            json!({ "expression": script, "returnByValue": true }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        let value = result
            .get("result")
            .and_then(|result| result.get("value"))
            .cloned()
            .unwrap_or(Value::Null);
        if value.is_null() {
            return Ok(None);
        }
        let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
        let value_current = value
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let options = value
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .map(|option| BrowserSelectOption {
                        value: option
                            .get("value")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        label: option
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(BrowserSelectMenu {
            index,
            value: value_current,
            options,
        }))
    }

    /// Chooses an option on the select a menu was opened for.
    ///
    /// The page sees the same `input` and `change` events a real pick sends, so
    /// a form that listens for them reacts exactly as it would to a human.
    pub async fn choose_select_option(
        &self,
        tab_id: &BrowserTabId,
        index: u32,
        value: &str,
    ) -> BrowserResult<()> {
        let (_connection, session) = self.inner.tab_session(tab_id).await?;
        let script = format!(
            "(() => {{
               const el = document.querySelectorAll('select')[{index}];
               if (!el) return false;
               el.focus();
               el.value = {};
               el.dispatchEvent(new Event('input', {{ bubbles: true }}));
               el.dispatchEvent(new Event('change', {{ bubbles: true }}));
               return true;
             }})()",
            serde_json::to_string(value).unwrap_or_else(|_| "''".to_string())
        );
        cdp(
            &session,
            "Runtime.evaluate",
            json!({ "expression": script, "returnByValue": true }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        Ok(())
    }

    /// The page's current selection, for the panel's copy shortcut.
    ///
    /// Headless Chrome's clipboard is not the system clipboard, so a human's
    /// Ctrl+C has to be read out of the page and written by the panel.
    pub async fn selection_text(&self, tab_id: &BrowserTabId) -> BrowserResult<String> {
        let (_connection, session) = self.inner.tab_session(tab_id).await?;
        let result = cdp(
            &session,
            "Runtime.evaluate",
            json!({
                "expression": "window.getSelection().toString()",
                "returnByValue": true,
            }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        Ok(result
            .get("result")
            .and_then(|result| result.get("value"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    /// Answers a pending JavaScript dialog.
    pub async fn handle_dialog(
        &self,
        tab_id: &BrowserTabId,
        accept: bool,
        prompt_text: Option<&str>,
    ) -> BrowserResult<()> {
        let session = {
            let state = self.inner.state.lock().await;
            let tab = state.tabs.get(tab_id).ok_or_else(|| {
                BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
            })?;
            CdpSession::new(
                state
                    .process
                    .as_ref()
                    .map(BrowserProcess::connection)
                    .ok_or_else(browser_not_running)?,
                tab.session_id.clone(),
                tab.target_id.clone(),
            )
        };
        cdp(
            &session,
            "Page.handleJavaScriptDialog",
            json!({
                "accept": accept,
                "promptText": prompt_text.unwrap_or_default(),
            }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        {
            let mut state = self.inner.state.lock().await;
            if let Some(tab) = state.tabs.get_mut(tab_id) {
                tab.pending_dialog = None;
            }
        }
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::DialogClosed(tab_id.clone()));
        Ok(())
    }

    /// The dialog currently blocking a tab, if any.
    pub async fn pending_dialog(&self, tab_id: &BrowserTabId) -> Option<BrowserDialogRequest> {
        self.inner
            .state
            .lock()
            .await
            .tabs
            .get(tab_id)
            .and_then(|tab| tab.pending_dialog.clone())
    }

    /// Supplies the files a page requested through a file chooser.
    pub async fn resolve_file_chooser(
        &self,
        tab_id: &BrowserTabId,
        paths: &[PathBuf],
    ) -> BrowserResult<()> {
        let (session, backend_node_id) = {
            let state = self.inner.state.lock().await;
            let tab = state.tabs.get(tab_id).ok_or_else(|| {
                BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
            })?;
            (
                CdpSession::new(
                    state
                        .process
                        .as_ref()
                        .map(BrowserProcess::connection)
                        .ok_or_else(browser_not_running)?,
                    tab.session_id.clone(),
                    tab.target_id.clone(),
                ),
                tab.file_chooser_backend_node,
            )
        };
        let files: Vec<String> = paths
            .iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect();
        let params = match backend_node_id {
            Some(backend_node_id) => json!({ "files": files, "backendNodeId": backend_node_id }),
            None => json!({ "files": files }),
        };
        cdp(
            &session,
            "DOM.setFileInputFiles",
            params,
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        let mut state = self.inner.state.lock().await;
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.file_chooser_pending = false;
            tab.file_chooser_backend_node = None;
        }
        Ok(())
    }

    /// Names of the tools available at a tier.
    pub fn available_tool_names(tier: BrowserToolTier) -> Vec<String> {
        tools::tools_for_tier(tier)
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    /// Looks up a tool definition.
    pub fn tool_definition(name: &str) -> Option<BrowserToolDefinition> {
        tools::tool_by_name(name)
    }

    fn require_browser(&self) -> BrowserResult<()> {
        if discovery::cached_installations().is_empty() {
            return Err(BrowserError::capability(
                "browser_unavailable",
                policy::unavailable_detail(BrowserUnavailableReason::BrowserMissing),
            )
            .with_recovery_hint("Install a Chromium-based browser and retry."));
        }
        Ok(())
    }

    /// Starts the browser if it is not already running.
    pub(crate) async fn ensure_process(&self) -> BrowserResult<()> {
        if self.inner.shutting_down.load(Ordering::SeqCst) {
            return Err(BrowserError::process(
                "browser_shutting_down",
                "the runtime is shutting down",
            ));
        }
        {
            let state = self.inner.state.lock().await;
            if state.process.as_ref().is_some_and(BrowserProcess::is_alive) {
                return Ok(());
            }
        }
        let _guard = self.inner.launch_lock.lock().await;
        {
            let state = self.inner.state.lock().await;
            if state.process.as_ref().is_some_and(BrowserProcess::is_alive) {
                return Ok(());
            }
        }
        let config = self.inner.config.read().await.clone();
        if !config.enabled {
            return Err(BrowserError::capability(
                "browser_feature_disabled",
                policy::unavailable_detail(BrowserUnavailableReason::FeatureDisabled),
            ));
        }
        self.require_browser()?;
        let Some(installation) = discovery::installation_by_id(None) else {
            let availability = BrowserAvailability::unavailable(
                BrowserUnavailableReason::BrowserMissing,
                Some(policy::missing_browser_guidance(std::env::consts::OS)),
            );
            self.inner.state.lock().await.availability = availability.clone();
            let _ = self
                .inner
                .events
                .send(BrowserServiceEvent::Availability(availability));
            return Err(BrowserError::capability(
                "browser_unavailable",
                policy::unavailable_detail(BrowserUnavailableReason::BrowserMissing),
            ));
        };
        let profile_dir = config
            .home_dir
            .join("browser")
            .join("profiles")
            .join(profile_key(&installation.id));
        let mut launch =
            BrowserLaunchConfig::new(installation.clone(), profile_dir, preferred_transport());
        for flag in &config.extra_flags {
            launch = launch.with_extra_flag(flag.clone());
        }
        let process = crate::process::launch(&launch).await?;
        let connection = process.connection();
        let availability = BrowserAvailability::available(installation);
        {
            let mut state = self.inner.state.lock().await;
            state.process = Some(process);
            state.availability = availability.clone();
            state.last_activity_ms = unix_timestamp_ms();
        }
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::Availability(availability));
        self.start_event_pump(connection).await;
        Ok(())
    }

    async fn start_event_pump(&self, connection: Arc<CdpConnection>) {
        let mut guard = self.inner.event_task.lock().await;
        if let Some(task) = guard.take() {
            task.abort();
        }
        let mut receiver = connection.subscribe();
        let inner = Arc::clone(&self.inner);
        let connection_for_events = Arc::clone(&connection);
        *guard = Some(tokio::spawn(async move {
            loop {
                match receiver.recv().await {
                    Ok(event) => handle_cdp_event(&inner, &connection_for_events, event).await,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            target: "vibex_browser",
                            skipped,
                            "the browser event stream lagged; some diagnostics were dropped"
                        );
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }));
        // Target discovery is what makes a page-opened tab a tab: clicking
        // `target="_blank"` or calling `window.open` creates a page target, and
        // without discovery the runtime never hears about it and the panel sits
        // on the old page as if the click did nothing. The targets that already
        // exist are recorded first so the initial burst does not adopt the
        // browser's own startup target as a tab.
        if let Ok(existing) = connection
            .command(
                "Target.getTargets",
                json!({}),
                Duration::from_millis(BROWSER_CDP_COMMAND_TIMEOUT_MS),
            )
            .await
        {
            let mut state = self.inner.state.lock().await;
            for info in existing
                .get("targetInfos")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(target_id) = info.get("targetId").and_then(Value::as_str) {
                    state.ignored_targets.insert(target_id.to_string());
                }
            }
        }
        let _ = connection
            .command(
                "Target.setDiscoverTargets",
                json!({ "discover": true }),
                Duration::from_millis(BROWSER_CDP_COMMAND_TIMEOUT_MS),
            )
            .await;
    }

    async fn start_screencast(&self, session: &CdpSession) -> BrowserResult<()> {
        // Chrome answers a second `Page.startScreencast` on a tab whose
        // screencast is still running with "Screencast is already active", which
        // used to surface as a dead panel after a tab was closed and reopened.
        // Stopping first is harmless when nothing is running and makes the call
        // idempotent.
        let _ = cdp(session, "Page.stopScreencast", json!({}), SHORT_TIMEOUT_MS).await;
        // Capture at the panel's physical resolution. Fixed width/height caps
        // make Chrome downsample the whole viewport, losing detail that the
        // panel cannot recover when it stretches the frame to fill its bounds.
        let (width, height, quality) = {
            let state = self.inner.state.lock().await;
            state
                .tabs
                .values()
                .find(|tab| tab.session_id == session.session_id)
                .map(|tab| {
                    let scale = tab.viewport.2;
                    (
                        ((tab.viewport.0 as f64 * scale).round() as u32).max(1),
                        ((tab.viewport.1 as f64 * scale).round() as u32).max(1),
                        tab.frame_quality,
                    )
                })
                .unwrap_or((
                    DEFAULT_VIEWPORT_WIDTH,
                    DEFAULT_VIEWPORT_HEIGHT,
                    BrowserCaptureQuality::default(),
                ))
        };
        // PNG carries no quality knob; Chrome rejects one alongside it.
        let mut params = json!({
            "format": quality.cdp_format(),
            "maxWidth": width,
            "maxHeight": height,
            "everyNthFrame": 1,
        });
        if quality == BrowserCaptureQuality::Standard {
            params["quality"] = json!(SCREENCAST_JPEG_QUALITY);
        }
        cdp(
            session,
            "Page.startScreencast",
            params,
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await
        .map(|_| ())
    }

    /// Creates a tab in a session.
    pub async fn create_tab(
        &self,
        session_id: &BrowserSessionId,
        url: Option<&str>,
        owner: BrowserTabOwner,
    ) -> BrowserResult<BrowserTabId> {
        self.ensure_process().await?;
        let connection = self.connection().await?;
        let target_url = url.unwrap_or("about:blank");
        self.inner.creating_targets.fetch_add(1, Ordering::SeqCst);
        let created = connection
            .command(
                "Target.createTarget",
                json!({ "url": target_url }),
                Duration::from_millis(BROWSER_CDP_COMMAND_TIMEOUT_MS),
            )
            .await;
        self.inner.creating_targets.fetch_sub(1, Ordering::SeqCst);
        let created = created?;
        let target_id = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::cdp(
                    "browser_target_create_failed",
                    "the browser did not return a target id",
                )
            })?
            .to_string();
        // Remember the target so a discovery event that is already queued does
        // not adopt it as a page-opened tab.
        self.inner
            .state
            .lock()
            .await
            .ignored_targets
            .insert(target_id.clone());
        let attached = connection
            .command(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                Duration::from_millis(BROWSER_CDP_COMMAND_TIMEOUT_MS),
            )
            .await?;
        let cdp_session_id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::cdp(
                    "browser_target_attach_failed",
                    "the browser did not return a session for the new tab",
                )
            })?
            .to_string();
        let session = CdpSession::new(
            Arc::clone(&connection),
            cdp_session_id.clone(),
            target_id.clone(),
        );
        let downloads = {
            let downloads = self.inner.downloads.lock().await;
            download_behavior(downloads.enabled, &downloads.dir)
        };
        let viewport = (DEFAULT_VIEWPORT_WIDTH, DEFAULT_VIEWPORT_HEIGHT, 1.0);
        let host_device_scale_factor = read_host_device_scale_factor(&session).await?;
        prepare_tab_session(&session, downloads, viewport, host_device_scale_factor).await?;

        let now = unix_timestamp_ms();
        let tab_id = BrowserTabId::new();
        let (frame, _) = watch::channel(None);
        let agent_session_id = {
            let state = self.inner.state.lock().await;
            state
                .sessions
                .get(session_id)
                .and_then(|session| match &session.key {
                    BrowserSessionKey::Agent(agent) => Some(agent.clone()),
                    _ => None,
                })
        };
        let record = TabRecord {
            tab_id: tab_id.clone(),
            target_id,
            session_id: cdp_session_id,
            owner,
            agent_session_id,
            url: target_url.to_string(),
            title: String::new(),
            status: BrowserTabStatus::Loading,
            generation: 0,
            elements: Vec::new(),
            created_at_ms: now,
            last_activity_at_ms: now,
            frame,
            frame_sequence: Arc::new(AtomicU64::new(0)),
            frame_ack_session_id: None,
            screencast_active: false,
            frame_quality: BrowserCaptureQuality::default(),
            diagnostics: TabDiagnostics::default(),
            pending_requests: HashMap::new(),
            child_sessions: Vec::new(),
            active_operations: Arc::new(AtomicU64::new(0)),
            aborted: Arc::new(AtomicBool::new(false)),
            pending_dialog: None,
            file_chooser_pending: false,
            file_chooser_backend_node: None,
            viewport,
            host_device_scale_factor,
            can_go_back: false,
            can_go_forward: false,
        };
        {
            let mut state = self.inner.state.lock().await;
            state.tabs.insert(tab_id.clone(), record);
            let Some(session) = state.sessions.get_mut(session_id) else {
                state.tabs.remove(&tab_id);
                return Err(BrowserError::validation(
                    "browser_session_not_found",
                    "the browser session was not found",
                ));
            };
            session.tabs.push(tab_id.clone());
            if session.active_tab_id.is_none() {
                session.active_tab_id = Some(tab_id.clone());
            }
            if owner == BrowserTabOwner::Agent {
                session.agent_tab_id = Some(tab_id.clone());
            }
            session.last_activity_at_ms = now;
            state.last_activity_ms = now;
        }
        self.reclaim_tabs_if_needed(session_id).await;
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::SessionChanged(session_id.clone()));
        // A tab an Agent created is still a tab the human should be able to
        // watch: the panel owns a preview tab per runtime tab, and the binding
        // carries whichever session it belongs to. Without this the Agent's
        // pages lived in a session the panel never showed, which looks exactly
        // like an Agent that lied about opening a browser.
        let _ = self.inner.events.send(BrowserServiceEvent::TabOpened {
            session_id: session_id.clone(),
            tab_id: tab_id.clone(),
        });
        Ok(tab_id)
    }

    /// The live debugging channel, once the browser is running.
    pub(crate) async fn connection(&self) -> BrowserResult<Arc<CdpConnection>> {
        let state = self.inner.state.lock().await;
        state
            .process
            .as_ref()
            .map(BrowserProcess::connection)
            .ok_or_else(browser_not_running)
    }

    /// Closes a tab.
    pub async fn close_tab(&self, tab_id: &BrowserTabId) -> BrowserResult<()> {
        let (session, emptied_agents) = {
            let mut state = self.inner.state.lock().await;
            let Some(tab) = state.tabs.remove(tab_id) else {
                return Ok(());
            };
            let children = tab.child_sessions.clone();
            let mut emptied_agents = Vec::new();
            for record in state.sessions.values_mut() {
                let had_tab = record.tabs.iter().any(|id| id == tab_id);
                record.tabs.retain(|id| id != tab_id);
                if record.active_tab_id.as_ref() == Some(tab_id) {
                    record.active_tab_id = record.tabs.first().cloned();
                }
                if record.agent_tab_id.as_ref() == Some(tab_id) {
                    // The working tab is never silently replaced: the agent has
                    // to create or select one before acting again.
                    record.agent_tab_id = None;
                }
                if had_tab && record.tabs.is_empty() {
                    record.execution_source = BrowserExecutionSource::User;
                    if let BrowserSessionKey::Agent(agent_session_id) = &record.key {
                        emptied_agents.push(agent_session_id.clone());
                    }
                }
            }
            let session =
                state
                    .process
                    .as_ref()
                    .map(BrowserProcess::connection)
                    .map(|connection| {
                        (
                            CdpSession::new(
                                connection,
                                tab.session_id.clone(),
                                tab.target_id.clone(),
                            ),
                            children,
                        )
                    });
            (session, emptied_agents)
        };
        if let Some((session, children)) = session {
            for child in children {
                let _ = session
                    .connection()
                    .command_on(
                        Some(&child),
                        "Runtime.runIfWaitingForDebugger",
                        json!({}),
                        Duration::from_millis(SHORT_TIMEOUT_MS),
                    )
                    .await;
            }
            let _ = cdp(&session, "Page.stopScreencast", json!({}), SHORT_TIMEOUT_MS).await;
            let _ = cdp(
                &session,
                "Target.closeTarget",
                json!({ "targetId": session.target_id }),
                BROWSER_CDP_COMMAND_TIMEOUT_MS,
            )
            .await;
        }
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::TabClosed(tab_id.clone()));
        for agent_session_id in emptied_agents {
            self.emit_agent_control_changed(agent_session_id, false);
        }
        Ok(())
    }

    /// Closes the CDP target backing a tab without touching session state.
    async fn close_target(&self, tab_id: &BrowserTabId) {
        let connection = self.connection().await.ok();
        let Some(connection) = connection else {
            return;
        };
        // The tab record is already gone, so the target id is not available;
        // closing every remaining target is handled by the process teardown.
        let _ = (connection, tab_id);
    }

    /// Reclaims agent-owned idle tabs when a session exceeds the tab ceiling.
    ///
    /// User tabs are never closed automatically.
    async fn reclaim_tabs_if_needed(&self, session_id: &BrowserSessionId) {
        let victim = {
            let state = self.inner.state.lock().await;
            let Some(session) = state.sessions.get(session_id) else {
                return;
            };
            if session.tabs.len() <= BROWSER_MAX_TABS {
                return;
            }
            let excess = session.tabs.len() - BROWSER_MAX_TABS;
            let mut candidates: Vec<(i64, BrowserTabId)> = session
                .tabs
                .iter()
                .filter_map(|tab_id| state.tabs.get(tab_id))
                .filter(|tab| {
                    tab.owner == BrowserTabOwner::Agent
                        && tab.active_operations.load(Ordering::SeqCst) == 0
                        && Some(&tab.tab_id) != session.agent_tab_id.as_ref()
                })
                .map(|tab| (tab.last_activity_at_ms, tab.tab_id.clone()))
                .collect();
            candidates.sort_by_key(|(at, _)| *at);
            candidates.truncate(excess);
            candidates.into_iter().map(|(_, tab_id)| tab_id).next()
        };
        if let Some(tab_id) = victim {
            tracing::info!(
                target: "vibex_browser",
                "reclaimed an idle agent-owned browser tab at the session tab ceiling"
            );
            let _ = self.close_tab(&tab_id).await;
        }
    }

    /// Cancels the current agent run on a tab.
    ///
    /// Already-dispatched DevTools commands cannot be revoked; the error the
    /// agent receives says exactly that, so "stop" never implies a rollback.
    pub async fn abort_agent_operations(&self, tab_id: &BrowserTabId) {
        let mut state = self.inner.state.lock().await;
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.aborted.store(true, Ordering::SeqCst);
        }
    }

    /// Tells subscribers that a session's state moved.
    ///
    /// The panel renders execution source, hand-over and recording from the
    /// session snapshot, so a change made by a tool call has to be announced
    /// rather than waited for.
    pub async fn notify_session_changed(&self, session_id: &BrowserSessionId) {
        // Sending is all this does: a subscriber that no longer knows the
        // session ignores it, which is the same answer as a session that was
        // closed between the two calls.
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::SessionChanged(session_id.clone()));
    }

    /// True when the Agent's work on this session's tab has been stopped.
    ///
    /// The approval wait reads this: an approval card the human never sees must
    /// not hold a tool call that the user already stopped, and the browser
    /// layer's own timeout is the only other way out.
    pub async fn agent_operations_aborted(&self, session_id: &BrowserSessionId) -> bool {
        let state = self.inner.state.lock().await;
        let Some(session) = state.sessions.get(session_id) else {
            return true;
        };
        session
            .tabs
            .iter()
            .filter_map(|tab_id| state.tabs.get(tab_id))
            .any(|tab| tab.aborted.load(Ordering::SeqCst))
    }

    /// Lets an agent continue after a human handover.
    ///
    /// The page may have changed underneath the agent, so the caller must
    /// observe again; this only re-arms the cancellation flag.
    pub async fn resume_agent_operations(&self, session_id: &BrowserSessionId) {
        let agent_session_id = {
            let mut state = self.inner.state.lock().await;
            let tab_ids: Vec<BrowserTabId> = state
                .sessions
                .get(session_id)
                .map(|session| session.tabs.clone())
                .unwrap_or_default();
            for tab_id in &tab_ids {
                if let Some(tab) = state.tabs.get_mut(tab_id) {
                    tab.aborted.store(false, Ordering::SeqCst);
                }
            }
            if let Some(session) = state.sessions.get_mut(session_id) {
                session.execution_source = BrowserExecutionSource::Agent;
                match &session.key {
                    BrowserSessionKey::Agent(id) if !session.tabs.is_empty() => Some(id.clone()),
                    _ => None,
                }
            } else {
                None
            }
        };
        // Every client shows who is driving, so the hand-back is announced the
        // same way the takeover is.
        let _ = self
            .inner
            .events
            .send(BrowserServiceEvent::SessionChanged(session_id.clone()));
        if let Some(agent_session_id) = agent_session_id {
            self.emit_agent_control_changed(agent_session_id, true);
        }
    }

    /// Navigates a tab on behalf of the human driving the panel.
    ///
    /// No approval prompt: the person typed the URL, so there is nobody left to
    /// ask. Agent-initiated navigation goes through the tool path, where the
    /// policy check lives.
    pub async fn navigate(&self, tab_id: &BrowserTabId, url: &str) -> BrowserResult<()> {
        let (_, session) = self.inner.tab_session(tab_id).await?;
        cdp(
            &session,
            "Page.navigate",
            json!({ "url": url }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        let mut state = self.inner.state.lock().await;
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.url = url.to_string();
            tab.status = BrowserTabStatus::Loading;
            tab.last_activity_at_ms = unix_timestamp_ms();
            tab.generation = tab.generation.saturating_add(1);
            tab.elements.clear();
        }
        state.last_activity_ms = unix_timestamp_ms();
        Ok(())
    }

    /// Moves a tab through its navigation history.
    ///
    /// This is what the panel's back and forward buttons and the mouse's side
    /// buttons call. The history entry is addressed by id, so a page that
    /// rewrote its own history between the buttons being painted and clicked
    /// cannot make the runtime jump somewhere else.
    pub async fn navigate_history(
        &self,
        tab_id: &BrowserTabId,
        forward: bool,
    ) -> BrowserResult<()> {
        let (_, session) = self.inner.tab_session(tab_id).await?;
        let history = cdp(
            &session,
            "Page.getNavigationHistory",
            json!({}),
            SHORT_TIMEOUT_MS,
        )
        .await?;
        let index = history
            .get("currentIndex")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let target_index = if forward { index + 1 } else { index - 1 };
        let entry_id = (target_index >= 0)
            .then(|| {
                history
                    .get("entries")
                    .and_then(Value::as_array)
                    .and_then(|entries| entries.get(target_index as usize))
                    .and_then(|entry| entry.get("id"))
                    .cloned()
            })
            .flatten();
        let Some(entry_id) = entry_id else {
            // Nothing that way: the panel's button should have been disabled,
            // and a stale click is not an error.
            return Ok(());
        };
        cdp(
            &session,
            "Page.navigateToHistoryEntry",
            json!({ "entryId": entry_id }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        let _ = refresh_navigation_state(&self.inner, &session).await;
        Ok(())
    }

    pub async fn go_back(&self, tab_id: &BrowserTabId) -> BrowserResult<()> {
        self.navigate_history(tab_id, false).await
    }

    pub async fn go_forward(&self, tab_id: &BrowserTabId) -> BrowserResult<()> {
        self.navigate_history(tab_id, true).await
    }

    /// The page's icon, fetched by the runtime.
    ///
    /// The URL is read out of the page, but the bytes are fetched here: the
    /// panel must not need network access to the site, and with a paired runtime
    /// it has none. Every failure is a plain `None` — a missing icon is not an
    /// error worth showing anybody.
    pub async fn favicon(&self, tab_id: &BrowserTabId) -> BrowserResult<Option<BrowserFavicon>> {
        let (_, session) = self.inner.tab_session(tab_id).await?;
        let located = cdp(
            &session,
            "Runtime.evaluate",
            json!({
                "expression": "(() => { const link = document.querySelector('link[rel~=\"icon\"], link[rel=\"shortcut icon\"], link[rel=\"apple-touch-icon\"]'); return link && link.href ? link.href : ''; })()",
                "returnByValue": true,
            }),
            SHORT_TIMEOUT_MS,
        )
        .await?;
        let url = located
            .get("result")
            .and_then(|result| result.get("value"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if url.is_empty() {
            return Ok(None);
        }
        let page_url = {
            let state = self.inner.state.lock().await;
            state.tabs.get(tab_id).map(|tab| tab.url.clone())
        };
        if !favicon_allowed_for_page(page_url.as_deref(), &url) {
            return Ok(None);
        }
        fetch_favicon(&url).await
    }

    /// Reloads a tab.
    pub async fn reload(&self, tab_id: &BrowserTabId, ignore_cache: bool) -> BrowserResult<()> {
        let (_, session) = self.inner.tab_session(tab_id).await?;
        cdp(
            &session,
            "Page.reload",
            json!({ "ignoreCache": ignore_cache }),
            BROWSER_CDP_COMMAND_TIMEOUT_MS,
        )
        .await?;
        let mut state = self.inner.state.lock().await;
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.status = BrowserTabStatus::Loading;
            tab.last_activity_at_ms = unix_timestamp_ms();
        }
        Ok(())
    }

    /// Reflects a panel-driven tab selection.
    pub async fn select_tab(
        &self,
        session_id: &BrowserSessionId,
        tab_id: &BrowserTabId,
    ) -> BrowserResult<()> {
        let mut state = self.inner.state.lock().await;
        let session = state.sessions.get_mut(session_id).ok_or_else(|| {
            BrowserError::validation(
                "browser_session_not_found",
                "the browser session was not found",
            )
        })?;
        if !session.tabs.contains(tab_id) {
            return Err(BrowserError::validation(
                "browser_tab_not_in_session",
                "the tab does not belong to this browser session",
            ));
        }
        session.active_tab_id = Some(tab_id.clone());
        session.user_engaged = true;
        session.last_activity_at_ms = unix_timestamp_ms();
        Ok(())
    }

    /// Emits a tool-call outcome's ledger entries.
    pub(crate) async fn publish_records(&self, records: &[BrowserActionRecord]) {
        if records.is_empty() {
            return;
        }
        let mut state = self.inner.state.lock().await;
        for record in records {
            state.push_ledger(record.clone());
        }
        drop(state);
        for record in records {
            let _ = self
                .inner
                .events
                .send(BrowserServiceEvent::Action(Box::new(record.clone())));
        }
    }

    // ---------------------------------------------------------------------
    // Accessors used by the tool executor.
    // ---------------------------------------------------------------------

    /// Shared access to the service internals for the tool executor.
    pub(crate) fn inner(&self) -> &Arc<BrowserInner> {
        &self.inner
    }

    // ---------------------------------------------------------------------
    // Background reclamation
    // ---------------------------------------------------------------------

    /// Caps how many browser sessions may sit in the background.
    ///
    /// A session the panel is not showing is not free: it keeps its tabs and
    /// Chrome keeps a renderer for each. The oldest idle ones are closed. A
    /// session that is being watched, has a tool call in flight, or was active
    /// within the idle window is never a candidate — the ceiling must not take
    /// a page away from an Agent that is working on it.
    async fn reclaim_background_sessions(&self) {
        let now = unix_timestamp_ms();
        let victims = {
            let state = self.inner.state.lock().await;
            let mut background: Vec<(i64, BrowserSessionId)> = state
                .sessions
                .values()
                .filter(|session| {
                    let tabs = || {
                        session
                            .tabs
                            .iter()
                            .filter_map(|tab_id| state.tabs.get(tab_id))
                    };
                    let watched = tabs().any(|tab| tab.screencast_active);
                    let busy = tabs().any(|tab| tab.active_operations.load(Ordering::SeqCst) > 0);
                    !watched
                        && !busy
                        && now - session.last_activity_at_ms >= BROWSER_BACKGROUND_IDLE_MS
                })
                .map(|session| (session.last_activity_at_ms, session.session_id.clone()))
                .collect();
            if background.len() <= BROWSER_MAX_BACKGROUND_SESSIONS {
                return;
            }
            background.sort_by_key(|(at, _)| *at);
            let excess = background.len() - BROWSER_MAX_BACKGROUND_SESSIONS;
            background
                .into_iter()
                .take(excess)
                .map(|(_, session_id)| session_id)
                .collect::<Vec<_>>()
        };
        for session_id in victims {
            tracing::info!(
                target: "vibex_browser",
                "reclaimed an idle background browser session"
            );
            let _ = self.close_session(&session_id).await;
        }
    }

    /// Closes an idle browser that no session is using.
    async fn reap_idle(&self) {
        self.reclaim_background_sessions().await;
        let idle_for = unix_timestamp_ms() - self.inner.state.lock().await.last_activity_ms;
        if idle_for < BROWSER_IDLE_TIMEOUT_MS {
            return;
        }
        let (process, agent_session_ids) = {
            let mut state = self.inner.state.lock().await;
            // A session with tabs is in use even if it has been quiet.
            if state
                .sessions
                .values()
                .any(|session| !session.tabs.is_empty())
            {
                return;
            }
            let agent_session_ids: Vec<VibexSessionId> = state
                .sessions
                .values()
                .filter_map(|session| match &session.key {
                    BrowserSessionKey::Agent(id) => Some(id.clone()),
                    _ => None,
                })
                .collect();
            state.sessions.clear();
            (state.process.take(), agent_session_ids)
        };
        for agent_session_id in agent_session_ids {
            self.emit_agent_control_changed(agent_session_id, false);
        }
        if let Some(process) = process {
            tracing::info!(
                target: "vibex_browser",
                "closing the idle embedded browser"
            );
            process.shutdown().await;
        }
    }
}

impl BrowserService {
    /// Stops the browser process but leaves the service usable.
    ///
    /// Unlike [`BrowserService::shutdown`] this does not latch `shutting_down`:
    /// the next tab starts a fresh browser, which is what makes it safe to
    /// delete the profile directory underneath.
    pub async fn stop_browser(&self) {
        let (process, agent_session_ids) = {
            let mut state = self.inner.state.lock().await;
            let agent_session_ids: Vec<VibexSessionId> = state
                .sessions
                .values()
                .filter_map(|session| match &session.key {
                    BrowserSessionKey::Agent(id) => Some(id.clone()),
                    _ => None,
                })
                .collect();
            state.tabs.clear();
            state.sessions.clear();
            (state.process.take(), agent_session_ids)
        };
        for agent_session_id in agent_session_ids {
            self.emit_agent_control_changed(agent_session_id, false);
        }
        if let Some(process) = process {
            process.shutdown().await;
        }
        self.inner.state.lock().await.availability = discovery::availability();
    }

    /// Deletes the isolated browser profile: cookies, localStorage, IndexedDB,
    /// caches, service workers and permissions.
    ///
    /// One directory is the whole answer, because everything the browser owns
    /// lives under it. The browser is stopped first -- Windows will not delete a
    /// directory whose files are open -- and the next tab recreates the profile
    /// from scratch.
    pub async fn clear_browser_data(&self) -> BrowserResult<BrowserDataClearReport> {
        if self.inner.import_in_progress.load(Ordering::SeqCst) {
            return Err(BrowserError::conflict(
                "browser_import_in_progress",
                "a login-state import is still running",
            ));
        }
        let home_dir = self.inner.config.read().await.home_dir.clone();
        self.stop_browser().await;
        let browser_dir = home_dir.join("browser");
        tokio::task::spawn_blocking(move || {
            let (removed_files, reclaimed_bytes) = tree_usage(&browser_dir);
            match std::fs::remove_dir_all(&browser_dir) {
                Ok(()) => Ok(BrowserDataClearReport {
                    removed_files,
                    reclaimed_bytes,
                }),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Ok(BrowserDataClearReport::default())
                }
                Err(error) => Err(BrowserError::storage(
                    "browser_data_clear_failed",
                    format!("the browser profile could not be removed: {error}"),
                )),
            }
        })
        .await
        .map_err(|error| {
            BrowserError::storage(
                "browser_data_clear_failed",
                format!("clearing the browser profile did not finish: {error}"),
            )
        })?
    }
}

/// Cookies per `Network.setCookies` call.
///
/// One round trip for a whole profile makes a single rejected cookie lose the
/// batch, and the payload has to fit the transport's buffer.
#[cfg(feature = "profile-import")]
const IMPORT_COOKIE_BATCH: usize = 200;
/// How long one origin is given to commit its document before its localStorage
/// is written off as unreachable.
#[cfg(feature = "profile-import")]
const IMPORT_ORIGIN_TIMEOUT: Duration = Duration::from_secs(4);
/// Poll interval while waiting for a document to commit.
#[cfg(feature = "profile-import")]
const IMPORT_ORIGIN_POLL: Duration = Duration::from_millis(50);
/// Largest seed script one origin may need. Chrome's own localStorage quota is
/// smaller than this, so a bigger origin could not be restored anyway.
#[cfg(feature = "profile-import")]
const IMPORT_MAX_SEED_BYTES: usize = 4 * 1024 * 1024;
/// Command timeout for the import's own CDP calls. The default is tuned for a
/// page that may be wedged; an import talks to a browser it just started.
#[cfg(feature = "profile-import")]
const IMPORT_COMMAND_TIMEOUT: Duration = Duration::from_secs(8);

/// A tab the runtime opens for itself, which the panel never shows.
#[cfg(feature = "profile-import")]
struct ImportTab {
    target_id: String,
    session: CdpSession,
}

/// What one localStorage pass restored.
#[cfg(feature = "profile-import")]
#[derive(Default)]
struct LocalStorageOutcome {
    entries: u64,
    origins: u64,
    skipped: u64,
    bytes: u64,
}

#[cfg(feature = "profile-import")]
impl BrowserService {
    /// Every Chromium-family profile on the runtime host an import can read.
    ///
    /// This touches the user's own browser directory, so it is read-only and
    /// cheap: a SQLite count per profile and a directory size for localStorage.
    /// Nothing is decrypted and nothing is copied until an import is confirmed.
    pub async fn browser_profile_sources(&self) -> BrowserResult<Vec<BrowserProfileSource>> {
        tokio::task::spawn_blocking(crate::profile_import::discover_sources)
            .await
            .map_err(|error| {
                BrowserError::storage(
                    "browser_profile_scan_failed",
                    format!("the browser profile scan did not finish: {error}"),
                )
            })
    }

    /// Copies one profile's login state into the isolated Vibex profile.
    ///
    /// Cookies and localStorage are read from *copies* of the source stores and
    /// written through the running browser's own CDP session. The source
    /// browser's files are never modified, and every copy this creates is
    /// deleted before the call returns.
    pub async fn import_login_state(
        &self,
        request: BrowserLoginImportRequest,
    ) -> BrowserResult<BrowserLoginImportReport> {
        if self.inner.import_in_progress.swap(true, Ordering::SeqCst) {
            return Err(BrowserError::conflict(
                "browser_import_in_progress",
                "another login-state import is already running",
            ));
        }
        let outcome = self.import_login_state_guarded(request).await;
        self.inner.import_in_progress.store(false, Ordering::SeqCst);
        outcome
    }

    async fn import_login_state_guarded(
        &self,
        request: BrowserLoginImportRequest,
    ) -> BrowserResult<BrowserLoginImportReport> {
        let started = Instant::now();
        self.require_browser()?;
        let source =
            crate::profile_import::resolve_source(&request.browser_id, &request.profile_dir)?;
        let staging_root = self
            .inner
            .config
            .read()
            .await
            .home_dir
            .join("browser")
            .join("import");
        let staging = crate::profile_import::staging_directory(&staging_root)?;
        let outcome = self
            .import_from_source(&request, &source, &staging, started)
            .await;
        // The staging tree holds a copy of the user's cookie store: it never
        // outlives the call, including when the call failed.
        crate::profile_import::sweep_staged_copies(&staging_root);
        outcome
    }

    /// Copies one source profile into the isolated profile.
    ///
    /// Split out of [`BrowserService::import_login_state`] so a test can point
    /// it at a profile it built itself; the public entry resolves the source
    /// from the host's real browser directories first.
    #[cfg(feature = "profile-import")]
    pub(crate) async fn import_from_source(
        &self,
        request: &BrowserLoginImportRequest,
        source: &crate::profile_import::SourceProfile,
        staging: &Path,
        started: Instant,
    ) -> BrowserResult<BrowserLoginImportReport> {
        let outcome = self
            .import_from_source_inner(request, source, staging, started)
            .await;
        // The staging tree holds a copy of the user's cookie store, so nothing
        // it staged outlives the call -- including when the call failed.
        let _ = std::fs::remove_dir_all(staging);
        outcome
    }

    async fn import_from_source_inner(
        &self,
        request: &BrowserLoginImportRequest,
        source: &crate::profile_import::SourceProfile,
        staging: &Path,
        started: Instant,
    ) -> BrowserResult<BrowserLoginImportReport> {
        let mut report = BrowserLoginImportReport::default();
        let cookies = if request.include_cookies {
            crate::profile_import::export_cookies(staging, source).await?
        } else {
            Vec::new()
        };
        let storages = if request.include_local_storage {
            let staging = staging.to_path_buf();
            let source = source.clone();
            tokio::task::spawn_blocking(move || {
                crate::profile_import::export_local_storage(&staging, &source)
            })
            .await
            .map_err(|error| {
                BrowserError::storage(
                    "browser_local_storage_read_failed",
                    format!("the localStorage read did not finish: {error}"),
                )
            })??
        } else {
            Vec::new()
        };

        self.ensure_process().await?;
        let connection = self.connection().await?;
        let tab = self.open_import_tab(&connection).await?;
        let injected = self
            .inject_login_state(&tab, &cookies, &storages, &mut report)
            .await;
        self.close_import_tab(&connection, &tab).await;
        injected?;

        {
            let mut state = self.inner.state.lock().await;
            state.last_activity_ms = unix_timestamp_ms();
        }
        report.duration_ms = started.elapsed().as_millis() as u64;
        // Counts and names only: an imported cookie's value is a live
        // credential and never reaches a log line.
        tracing::info!(
            target: "vibex_browser",
            browser = %source.browser_id,
            profile_dir = %source.profile_dir,
            profile = %source.display_name,
            cookies = report.cookies_imported,
            sites = report.sites_imported,
            local_storage_entries = report.local_storage_entries,
            local_storage_origins = report.local_storage_origins,
            local_storage_origins_skipped = report.local_storage_origins_skipped,
            duration_ms = report.duration_ms,
            "imported login state into the isolated browser profile"
        );
        Ok(report)
    }

    async fn inject_login_state(
        &self,
        tab: &ImportTab,
        cookies: &[crate::profile_import::ExportedCookie],
        storages: &[crate::profile_import::ExportedStorage],
        report: &mut BrowserLoginImportReport,
    ) -> BrowserResult<()> {
        tab.session
            .command("Page.enable", json!({}), IMPORT_COMMAND_TIMEOUT)
            .await?;
        if !cookies.is_empty() {
            tab.session
                .command("Network.enable", json!({}), IMPORT_COMMAND_TIMEOUT)
                .await?;
            let (imported, sites) = self.set_cookies(&tab.session, cookies).await;
            report.cookies_imported = imported;
            report.sites_imported = sites;
        }
        if !storages.is_empty() {
            let outcome = self.seed_local_storage(&tab.session, storages).await;
            report.local_storage_entries = outcome.entries;
            report.local_storage_origins = outcome.origins;
            report.local_storage_origins_skipped = outcome.skipped;
            report.local_storage_bytes = outcome.bytes;
        }
        Ok(())
    }

    /// Opens a page target the panel must not adopt as one of its own tabs.
    async fn open_import_tab(&self, connection: &Arc<CdpConnection>) -> BrowserResult<ImportTab> {
        self.inner.creating_targets.fetch_add(1, Ordering::SeqCst);
        let created = connection
            .command(
                "Target.createTarget",
                json!({ "url": "about:blank" }),
                IMPORT_COMMAND_TIMEOUT,
            )
            .await;
        self.inner.creating_targets.fetch_sub(1, Ordering::SeqCst);
        let created = created?;
        let target_id = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::cdp(
                    "browser_target_create_failed",
                    "the browser did not return a target id",
                )
            })?
            .to_string();
        // Remembered before the discovery event can arrive, exactly as
        // `create_tab` does: without it the panel shows the import's own tab.
        self.inner
            .state
            .lock()
            .await
            .ignored_targets
            .insert(target_id.clone());
        let attached = connection
            .command(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                IMPORT_COMMAND_TIMEOUT,
            )
            .await?;
        let session_id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::cdp(
                    "browser_target_attach_failed",
                    "the browser did not return a session for the import tab",
                )
            })?
            .to_string();
        Ok(ImportTab {
            target_id: target_id.clone(),
            session: CdpSession::new(Arc::clone(connection), session_id, target_id),
        })
    }

    async fn close_import_tab(&self, connection: &Arc<CdpConnection>, tab: &ImportTab) {
        let _ = connection
            .command(
                "Target.closeTarget",
                json!({ "targetId": tab.target_id }),
                Duration::from_millis(SHORT_TIMEOUT_MS),
            )
            .await;
        self.inner
            .state
            .lock()
            .await
            .ignored_targets
            .remove(&tab.target_id);
    }

    /// Writes every cookie, isolating the ones the browser refuses.
    ///
    /// A batch that fails is split until the offending cookie is alone: a
    /// browser rejects a whole batch for one bad entry, and dropping the batch
    /// would silently lose hundreds of good cookies. Returns how many landed
    /// and how many distinct hosts they cover.
    async fn set_cookies(
        &self,
        session: &CdpSession,
        cookies: &[crate::profile_import::ExportedCookie],
    ) -> (u64, u64) {
        let mut imported = 0u64;
        let mut hosts: HashSet<String> = HashSet::new();
        let mut pending: Vec<&[crate::profile_import::ExportedCookie]> =
            cookies.chunks(IMPORT_COOKIE_BATCH).collect();
        // Depth-first rather than recursive: a rejected batch halves at most
        // log2(batch) times, and the stack keeps that explicit.
        while let Some(batch) = pending.pop() {
            match self.set_cookie_batch(session, batch).await {
                true => {
                    imported += batch.len() as u64;
                    for cookie in batch {
                        hosts.insert(cookie.domain.trim_start_matches('.').to_string());
                    }
                }
                false if batch.len() > 1 => {
                    let (left, right) = batch.split_at(batch.len() / 2);
                    pending.push(left);
                    pending.push(right);
                }
                false => {}
            }
        }
        (imported, hosts.len() as u64)
    }

    async fn set_cookie_batch(
        &self,
        session: &CdpSession,
        batch: &[crate::profile_import::ExportedCookie],
    ) -> bool {
        let parameters: Vec<Value> = batch.iter().map(cookie_parameter).collect();
        session
            .command(
                "Network.setCookies",
                json!({ "cookies": parameters }),
                IMPORT_COMMAND_TIMEOUT,
            )
            .await
            .is_ok()
    }

    /// Restores localStorage by loading each origin once.
    ///
    /// `DOMStorage.setDOMStorageItem` refuses an origin no frame has loaded
    /// (`Frame not found for the given storage id`), so the storage area has to
    /// be created by a document. The entries are seeded from a document-start
    /// script, which is what makes a site that reads its token at boot see the
    /// restored session on the very first load.
    async fn seed_local_storage(
        &self,
        session: &CdpSession,
        storages: &[crate::profile_import::ExportedStorage],
    ) -> LocalStorageOutcome {
        let mut outcome = LocalStorageOutcome::default();
        for storage in storages {
            let bytes: u64 = storage
                .entries
                .iter()
                .map(|(key, value)| key.len() as u64 + value.len() as u64)
                .sum();
            match self.seed_origin(session, storage).await {
                Some(seeded) if seeded > 0 => {
                    outcome.origins += 1;
                    outcome.entries += seeded;
                    outcome.bytes += bytes;
                }
                // An origin that did not load, a third-party storage partition
                // (`origin^nonce`), or a page the browser refused to store for.
                _ => outcome.skipped += 1,
            }
        }
        outcome
    }

    async fn seed_origin(
        &self,
        session: &CdpSession,
        storage: &crate::profile_import::ExportedStorage,
    ) -> Option<u64> {
        if !origin_is_loadable(&storage.origin) {
            return None;
        }
        let script = seed_script(storage)?;
        let registered = session
            .command(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": script }),
                IMPORT_COMMAND_TIMEOUT,
            )
            .await
            .ok()?;
        let identifier = registered
            .get("identifier")
            .and_then(Value::as_str)
            .map(str::to_string)?;
        // A refused navigation can still commit the origin's storage area, so
        // the navigation result is not the answer -- the document's own origin
        // is, and `await_seeded` reads that.
        let _ = session
            .command(
                "Page.navigate",
                json!({ "url": storage.origin }),
                IMPORT_ORIGIN_TIMEOUT,
            )
            .await;
        let seeded = self.await_seeded(session, &storage.origin).await;
        let _ = session
            .command(
                "Page.removeScriptToEvaluateOnNewDocument",
                json!({ "identifier": identifier }),
                Duration::from_millis(SHORT_TIMEOUT_MS),
            )
            .await;
        seeded
    }

    /// Waits for the document to commit, then reads how many entries the
    /// document-start script managed to write.
    /// Waits for the document to commit, then reads how many entries the
    /// document-start script managed to write.
    async fn await_seeded(&self, session: &CdpSession, origin: &str) -> Option<u64> {
        let deadline = Instant::now() + IMPORT_ORIGIN_TIMEOUT;
        while Instant::now() < deadline {
            // The command helper answers with the CDP result payload already
            // unwrapped, so the probe's value sits one level in.
            if let Ok(answer) = session
                .command(
                    "Runtime.evaluate",
                    json!({
                        "expression": "JSON.stringify({o: location.origin, n: window.__vibexLoginSeed ?? -1})",
                        "returnByValue": true,
                    }),
                    Duration::from_millis(SHORT_TIMEOUT_MS),
                )
                .await
                && let Some(value) = answer.pointer("/result/value").and_then(Value::as_str)
                && let Ok(parsed) = serde_json::from_str::<Value>(value)
                && parsed.get("o").and_then(Value::as_str) == Some(origin)
            {
                let seeded = parsed.get("n").and_then(Value::as_i64).unwrap_or(-1);
                return if seeded < 0 {
                    None
                } else {
                    Some(seeded as u64)
                };
            }
            tokio::time::sleep(IMPORT_ORIGIN_POLL).await;
        }
        None
    }
}

/// One cookie in the shape `Network.setCookies` expects.
///
/// A session cookie carries no `expires` at all: passing the `-1` the reader
/// reported would expire it immediately.
#[cfg(feature = "profile-import")]
fn cookie_parameter(cookie: &crate::profile_import::ExportedCookie) -> Value {
    let mut parameter = json!({
        "name": cookie.name,
        "value": cookie.value,
        "domain": cookie.domain,
        "path": cookie.path,
        "httpOnly": cookie.http_only,
        "secure": cookie.secure,
    });
    if cookie.expires > 0.0 {
        parameter["expires"] = json!(cookie.expires);
    }
    if let Some(same_site) = &cookie.same_site {
        parameter["sameSite"] = json!(same_site);
    }
    if let Some(partition) = &cookie.partition_key {
        parameter["partitionKey"] = json!({
            "topLevelSite": partition.top_level_site,
            "hasCrossSiteAncestor": partition.has_cross_site_ancestor,
        });
    }
    parameter
}

/// A storage key an import can restore by loading it as a top-level document.
///
/// A third-party partition is written as `<origin>^<nonce>` and an extension or
/// `file:` origin has no server to load; neither can be restored this way.
#[cfg(feature = "profile-import")]
fn origin_is_loadable(origin: &str) -> bool {
    if origin.contains('^') {
        return false;
    }
    matches!(
        url::Url::parse(origin).map(|parsed| parsed.scheme().to_string()),
        Ok(scheme) if scheme == "http" || scheme == "https"
    )
}

/// The document-start script that seeds one origin's localStorage.
///
/// It runs on every new document while it is registered, so it checks the
/// origin first. Each write is guarded: one oversized value must not cost the
/// rest of the origin's entries, and the browser's quota is per origin.
#[cfg(feature = "profile-import")]
fn seed_script(storage: &crate::profile_import::ExportedStorage) -> Option<String> {
    let entries = serde_json::to_string(&storage.entries).ok()?;
    if entries.len() > IMPORT_MAX_SEED_BYTES {
        return None;
    }
    let origin = serde_json::to_string(&storage.origin).ok()?;
    Some(format!(
        "(() => {{ if (location.origin !== {origin}) return; \
         window.__vibexLoginSeed = 0; \
         for (const [key, value] of {entries}) {{ \
           try {{ localStorage.setItem(key, value); window.__vibexLoginSeed += 1; }} \
           catch (error) {{ break; }} \
         }} }})()"
    ))
}

impl BrowserInner {
    /// Latest frames and session bookkeeping accessors for the executor.
    pub(crate) async fn tab_session(
        &self,
        tab_id: &BrowserTabId,
    ) -> BrowserResult<(Arc<CdpConnection>, CdpSession)> {
        let state = self.state.lock().await;
        let tab = state.tabs.get(tab_id).ok_or_else(|| {
            BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
        })?;
        let connection = state
            .process
            .as_ref()
            .map(BrowserProcess::connection)
            .ok_or_else(browser_not_running)?;
        Ok((
            Arc::clone(&connection),
            CdpSession::new(connection, tab.session_id.clone(), tab.target_id.clone()),
        ))
    }

    /// The CDP session a reference's element lives in.
    ///
    /// The tab's own session for the page, or the child session of the
    /// cross-origin frame the element came from. A `DOM.*` call about a frame's
    /// node on the parent session fails with "node not found", which is what
    /// made an element merged from an iframe unusable.
    pub(crate) async fn element_session(
        &self,
        tab_id: &BrowserTabId,
        reference: &str,
    ) -> BrowserResult<CdpSession> {
        let state = self.state.lock().await;
        let tab = state.tabs.get(tab_id).ok_or_else(|| {
            BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
        })?;
        let element = crate::ax::resolve_reference(reference, tab.generation, &tab.elements)
            .map_err(|rejection| crate::execute::reference_error(rejection, tab.generation))?;
        let connection = state
            .process
            .as_ref()
            .map(BrowserProcess::connection)
            .ok_or_else(browser_not_running)?;
        Ok(match element.frame_session.clone() {
            Some(frame_session) => CdpSession::new(connection, frame_session, String::new()),
            None => CdpSession::new(connection, tab.session_id.clone(), tab.target_id.clone()),
        })
    }

    async fn ack_frame(&self, tab_id: &BrowserTabId) -> BrowserResult<()> {
        let (session, ack_session_id) = {
            let state = self.state.lock().await;
            let Some(tab) = state.tabs.get(tab_id) else {
                return Ok(());
            };
            let Some(connection) = state.process.as_ref().map(BrowserProcess::connection) else {
                return Ok(());
            };
            (
                CdpSession::new(connection, tab.session_id.clone(), tab.target_id.clone()),
                tab.frame_ack_session_id,
            )
        };
        let Some(ack_session_id) = ack_session_id else {
            return Ok(());
        };
        cdp(
            &session,
            "Page.screencastFrameAck",
            json!({ "sessionId": ack_session_id }),
            SHORT_TIMEOUT_MS,
        )
        .await?;
        Ok(())
    }
}

fn browser_not_running() -> BrowserError {
    BrowserError::process("browser_not_running", "the embedded browser is not running")
}

/// Files and bytes under one directory, without following symbolic links.
///
/// The walk is bounded: a browser profile holds tens of thousands of files, and
/// the figure only ever feeds a size in the settings card.
pub(crate) fn tree_usage(path: &Path) -> (u64, u64) {
    /// Enough for a Chrome profile tree, small enough to stay a quick walk.
    const MAX_ENTRIES: usize = 200_000;
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut pending = vec![path.to_path_buf()];
    let mut seen = 0usize;
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return (files, bytes);
            }
            // `DirEntry::metadata` does not follow a symlink, so a link cannot
            // pull an unrelated tree into either figure.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    (files, bytes)
}

/// The debugging channel the runtime prefers on this platform.
///
/// Crate-visible because the login-state import launches its own throwaway
/// browser, and it must use the same transport as the panel's browser.
pub(crate) fn preferred_transport() -> CdpTransportKind {
    #[cfg(unix)]
    {
        CdpTransportKind::Pipe
    }
    #[cfg(not(unix))]
    {
        CdpTransportKind::WebSocket
    }
}

/// Stable, non-reversible profile directory name for a browser family.
///
/// The profile is keyed by browser family rather than by workspace because
/// Chrome supports exactly one persistent `user-data-dir` per process: a
/// per-workspace profile would mean one browser process per workspace.
fn profile_key(browser_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(browser_id.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    digest[..16].to_string()
}

pub(crate) async fn cdp(
    session: &CdpSession,
    method: &str,
    params: Value,
    timeout_ms: u64,
) -> BrowserResult<Value> {
    session
        .command(method, params, Duration::from_millis(timeout_ms))
        .await
}

/// Read before device emulation changes what the page reports as its density.
async fn read_host_device_scale_factor(session: &CdpSession) -> BrowserResult<f64> {
    let result = cdp(
        session,
        "Runtime.evaluate",
        json!({ "expression": "window.devicePixelRatio", "returnByValue": true }),
        BROWSER_CDP_COMMAND_TIMEOUT_MS,
    )
    .await?;
    result
        .pointer("/result/value")
        .and_then(Value::as_f64)
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .ok_or_else(|| {
            BrowserError::cdp(
                "browser_display_scale_unavailable",
                "the browser did not report its native display scale",
            )
        })
}

/// Scale the live viewport without pinning capture to a document-space clip.
///
/// CDP's `viewport` override cancels document scrolling and translates fixed
/// content when the page repaints. Use ordinary emulation scale instead, with
/// a separately sized compositor surface so HiDPI still gets native pixels.
async fn apply_viewport(
    session: &CdpSession,
    (width, height, device_scale_factor): (u32, u32, f64),
    host_device_scale_factor: f64,
) -> BrowserResult<()> {
    let scale = device_scale_factor / host_device_scale_factor;
    cdp(
        session,
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": width,
            "height": height,
            "deviceScaleFactor": device_scale_factor,
            "mobile": false,
            "scale": scale,
            "dontSetVisibleSize": true,
        }),
        BROWSER_CDP_COMMAND_TIMEOUT_MS,
    )
    .await?;
    cdp(
        session,
        "Emulation.setVisibleSize",
        json!({
            "width": ((width as f64 * scale).round() as u32).max(1),
            "height": ((height as f64 * scale).round() as u32).max(1),
        }),
        BROWSER_CDP_COMMAND_TIMEOUT_MS,
    )
    .await
    .map(|_| ())
}

/// The `Browser.setDownloadBehavior` params for a download policy.
///
/// `allowAndName` writes each file under the guid Chrome reports, so the
/// runtime keeps control of the final name: it renames the file once the
/// download completes. `allow` would let the page's own suggested name reach
/// the disk, which is exactly the filename the policy exists to sanitize.
///
/// Events stay on while downloads are denied. They are how the runtime learns
/// that a page tried to save something: without them the refusal was silent,
/// and a click that produced no file and no message read as a broken panel.
fn download_behavior(enabled: bool, dir: &Path) -> Value {
    if enabled {
        json!({
            "behavior": "allowAndName",
            "downloadPath": dir.to_string_lossy(),
            "eventsEnabled": true,
        })
    } else {
        json!({ "behavior": "deny", "eventsEnabled": true })
    }
}

/// Enables the domains a tab needs for observation, diagnostics and the
/// browser-shell replacements a headless browser cannot provide natively.
async fn prepare_tab_session(
    session: &CdpSession,
    downloads: Value,
    viewport: (u32, u32, f64),
    host_device_scale_factor: f64,
) -> BrowserResult<()> {
    for (method, params) in [
        ("Page.enable", json!({})),
        ("Runtime.enable", json!({})),
        ("Runtime.addBinding", json!({ "name": "__vibexBridge" })),
        ("Log.enable", json!({})),
        ("Network.enable", json!({})),
        ("DOM.enable", json!({})),
        ("Accessibility.enable", json!({})),
        ("Overlay.enable", json!({})),
        // The runtime answers the chooser itself: there is no native dialog to
        // show, and a page must never pick its own file.
        (
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": true }),
        ),
        // HTTP auth challenges and permission prompts have no headless UI to
        // answer them. Chrome declines both itself and the load settles, so no
        // `Fetch` interception is installed: `Fetch.authRequired` only fires for
        // requests the patterns match, and enabling it without patterns pauses
        // every request. The behaviour is pinned by the live transport test.
        // Downloads default to denied. A page never chooses a write path;
        // when they are allowed the file lands in the runtime's own directory
        // under a name the runtime sanitized.
        ("Browser.setDownloadBehavior", downloads),
        // A headless browser has no window focus, and Blink only runs the text
        // selection gesture in a frame it believes is focused — dragging across
        // a paragraph selected nothing without this. Puppeteer enables it for
        // the same reason.
        (
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        ),
        // Cross-origin iframes live in their own target. Auto-attaching on the
        // tab's own session scopes the child session to this tab, which is what
        // lets the accessibility tree reach into it.
        (
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
        ),
    ] {
        cdp(session, method, params, BROWSER_CDP_COMMAND_TIMEOUT_MS).await?;
    }
    // Apply the initial size too: a panel matching the default viewport skips
    // an otherwise redundant resize request.
    apply_viewport(session, viewport, host_device_scale_factor).await
}

/// The CDP `buttons` bitmask for one button name.
pub(crate) fn button_mask(button: &str) -> i32 {
    match button {
        "left" => 1,
        "right" => 2,
        "middle" => 4,
        _ => 0,
    }
}

/// Converts a panel input event into a CDP command.
/// The button a CDP `buttons` bitmask says is held.
///
/// CDP's masks are Left 1, Right 2, Middle 4, Back 8, Forward 16.
fn held_button(buttons: i32) -> &'static str {
    if buttons & 1 != 0 {
        "left"
    } else if buttons & 2 != 0 {
        "right"
    } else if buttons & 4 != 0 {
        "middle"
    } else if buttons & 8 != 0 {
        "back"
    } else if buttons & 16 != 0 {
        "forward"
    } else {
        "none"
    }
}

pub(crate) fn input_to_cdp(input: BrowserInput) -> (&'static str, Value) {
    match input {
        BrowserInput::MouseMove { x, y, buttons } => (
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseMoved",
                "x": x,
                "y": y,
                // While a button is held, the move has to name it: Blink only
                // runs the selection gesture — dragging across a paragraph —
                // when the moved button is the pressed one. `none` here clicked
                // and scrolled fine but selected nothing.
                "button": held_button(buttons),
                "buttons": buttons,
                "pointerType": "mouse",
            }),
        ),
        BrowserInput::MouseDown {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => (
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": button,
                "buttons": button_mask(&button),
                "clickCount": click_count,
                "modifiers": modifiers,
            }),
        ),
        BrowserInput::MouseUp {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => (
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased",
                "x": x,
                "y": y,
                "button": button,
                // Released: the button is no longer held.
                "buttons": 0,
                "clickCount": click_count,
                "modifiers": modifiers,
            }),
        ),
        BrowserInput::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => (
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseWheel",
                "x": x,
                "y": y,
                "deltaX": delta_x,
                "deltaY": delta_y,
            }),
        ),
        BrowserInput::Key {
            event_type,
            key,
            code,
            text,
            modifiers,
            windows_key_code,
        } => {
            let mut params = json!({
                "type": event_type,
                "key": key,
                "code": code,
                "modifiers": modifiers,
                "windowsVirtualKeyCode": windows_key_code,
                "nativeVirtualKeyCode": windows_key_code,
            });
            if let Some(text) = text {
                params["text"] = Value::String(text);
            }
            ("Input.dispatchKeyEvent", params)
        }
        BrowserInput::InsertText { text } => ("Input.insertText", json!({ "text": text })),
        // Resize is handled before this point; kept total for the type system.
        BrowserInput::Resize { .. } => ("Page.bringToFront", json!({})),
    }
}

/// Routes one CDP event into the service state.
async fn handle_cdp_event(
    inner: &Arc<BrowserInner>,
    connection: &Arc<CdpConnection>,
    event: CdpEvent,
) {
    // Target lifecycle events arrive on the browser session, before any tab
    // session exists for the target they describe.
    match event.method.as_str() {
        "Target.targetCreated" if event.session_id.is_none() => {
            adopt_discovered_target(inner, connection, &event.params, true).await;
            return;
        }
        "Target.targetInfoChanged" if event.session_id.is_none() => {
            adopt_discovered_target(inner, connection, &event.params, false).await;
            return;
        }
        "Target.targetDestroyed" if event.session_id.is_none() => {
            handle_target_destroyed(inner, &event.params).await;
            return;
        }
        _ => {}
    }
    // `Browser.*` events are browser-level: they carry no session id, so the
    // early return below would drop them. Downloads are the only ones the
    // runtime subscribes to today.
    match event.method.as_str() {
        "Browser.downloadWillBegin" => {
            handle_download_will_begin(inner, &event.params).await;
            return;
        }
        "Browser.downloadProgress" => {
            handle_download_progress(inner, &event.params).await;
            return;
        }
        _ => {}
    }
    let Some(session_id) = event.session_id.clone() else {
        return;
    };
    match event.method.as_str() {
        "Page.screencastFrame" => {
            handle_screencast_frame(inner, &session_id, &event.params).await;
        }
        "Page.javascriptDialogOpening" => {
            let request = BrowserDialogRequest {
                tab_id: BrowserTabId::new(),
                dialog_type: event
                    .params
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("alert")
                    .to_string(),
                message: event
                    .params
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                default_prompt: event
                    .params
                    .get("defaultPrompt")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                at_ms: unix_timestamp_ms(),
            };
            let mut state = inner.state.lock().await;
            let Some(tab) = state.tab_by_cdp_session(&session_id) else {
                return;
            };
            let request = BrowserDialogRequest {
                tab_id: tab.tab_id.clone(),
                ..request
            };
            tab.pending_dialog = Some(request.clone());
            drop(state);
            let _ = inner
                .events
                .send(BrowserServiceEvent::DialogOpened(Box::new(request)));
        }
        "Page.fileChooserOpened" => {
            let backend_node_id = event.params.get("backendNodeId").and_then(Value::as_i64);
            let mut state = inner.state.lock().await;
            let Some(tab) = state.tab_by_cdp_session(&session_id) else {
                return;
            };
            tab.file_chooser_pending = true;
            tab.file_chooser_backend_node = backend_node_id;
            let tab_id = tab.tab_id.clone();
            drop(state);
            let _ = inner
                .events
                .send(BrowserServiceEvent::FileChooserOpened(tab_id));
        }
        "Page.frameNavigated" => {
            let frame = event.params.get("frame");
            let url = frame
                .and_then(|frame| frame.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let is_main = frame
                .and_then(|frame| frame.get("parentId"))
                .map(Value::is_null)
                .unwrap_or(true);
            if !is_main {
                return;
            }
            let (tab_id, session_ids) = {
                let mut state = inner.state.lock().await;
                let Some(tab) = state.tab_by_cdp_session(&session_id) else {
                    return;
                };
                // A failed navigation lands on Chrome's own error page. Adopting
                // its internal URL would replace what the human typed — and what
                // an Agent asked for — with `chrome-error://chromewebdata/`, so
                // the requested URL stays; the failure itself is already in the
                // network diagnostics.
                if let Some(url) = url.filter(|url| !is_chrome_error_page(url)) {
                    tab.url = url;
                }
                // A navigation invalidates every ref issued before it.
                tab.generation = tab.generation.saturating_add(1);
                tab.elements.clear();
                tab.status = BrowserTabStatus::Loading;
                let tab_id = tab.tab_id.clone();
                (tab_id.clone(), state.sessions_for_tab(&tab_id))
            };
            for session_id in session_ids {
                let _ = inner
                    .events
                    .send(BrowserServiceEvent::SessionChanged(session_id));
            }
            let _ = inner.events.send(BrowserServiceEvent::TabChanged(tab_id));
            // The back and forward buttons are enabled from the history, so a
            // navigation has to refresh it.
            let session =
                CdpSession::new(Arc::clone(connection), session_id.clone(), String::new());
            let _ = refresh_navigation_state(inner, &session).await;
        }
        "Page.loadEventFired" | "Page.domContentEventFired" => {
            let tab_id = {
                let mut state = inner.state.lock().await;
                state.tab_by_cdp_session(&session_id).map(|tab| {
                    tab.status = BrowserTabStatus::Ready;
                    tab.last_activity_at_ms = unix_timestamp_ms();
                    tab.tab_id.clone()
                })
            };
            if let Some(tab_id) = tab_id {
                let _ = inner.events.send(BrowserServiceEvent::TabChanged(tab_id));
            }
        }
        "Runtime.bindingCalled" => {
            if event.params.get("name").and_then(Value::as_str) == Some("__vibexBridge")
                && let Some(payload) = event.params.get("payload").and_then(Value::as_str)
            {
                let tab_id = {
                    let state = inner.state.lock().await;
                    state
                        .tabs
                        .values()
                        .find(|tab| {
                            tab.session_id == session_id
                                || tab.child_sessions.iter().any(|child| child == &session_id)
                        })
                        .map(|tab| tab.tab_id.clone())
                };
                if let Some(tab_id) = tab_id {
                    let _ = inner.events.send(BrowserServiceEvent::UiBridgeMessage {
                        tab_id,
                        payload: payload.to_string(),
                    });
                }
            }
        }
        "Runtime.consoleAPICalled" => {
            let level = event
                .params
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("log")
                .to_string();
            let text = event
                .params
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(|arg| {
                            arg.get("value").map(render_console_value).or_else(|| {
                                arg.get("description")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            push_console(inner, &session_id, level, text, None, None).await;
        }
        "Runtime.exceptionThrown" => {
            let details = event.params.get("exceptionDetails");
            let text = details
                .and_then(|details| details.get("exception"))
                .and_then(|exception| exception.get("description"))
                .and_then(Value::as_str)
                .or_else(|| {
                    details
                        .and_then(|details| details.get("text"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("uncaught exception")
                .to_string();
            let url = details
                .and_then(|details| details.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let line = details
                .and_then(|details| details.get("lineNumber"))
                .and_then(Value::as_u64)
                .and_then(|line| u32::try_from(line).ok());
            push_console(inner, &session_id, "error".to_string(), text, url, line).await;
        }
        "Log.entryAdded" => {
            let entry = &event.params["entry"];
            let level = entry
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_string();
            let text = entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let url = entry.get("url").and_then(Value::as_str).map(str::to_string);
            let line = entry
                .get("lineNumber")
                .and_then(Value::as_u64)
                .and_then(|line| u32::try_from(line).ok());
            push_console(inner, &session_id, level, text, url, line).await;
        }
        "Network.requestWillBeSent" => {
            let request_id = event
                .params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let url = event.params["request"]
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let method = event.params["request"]
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .to_string();
            let resource_type = event
                .params
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut state = inner.state.lock().await;
            let Some(tab) = state.tab_by_cdp_session(&session_id) else {
                return;
            };
            let tab_id = tab.tab_id.clone();
            tab.diagnostics.push_network(BrowserNetworkEntry {
                tab_id,
                method,
                url,
                status: None,
                failure: None,
                at_ms: unix_timestamp_ms(),
                sequence: 0,
                resource_type,
            });
            let sequence = tab.diagnostics.network_sequence;
            tab.pending_requests.insert(request_id, sequence);
        }
        "Network.loadingFailed" => {
            let request_id = event
                .params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let failure = event
                .params
                .get("errorText")
                .and_then(Value::as_str)
                .unwrap_or("request failed")
                .to_string();
            let mut state = inner.state.lock().await;
            let Some(tab) = state.tab_by_cdp_session(&session_id) else {
                return;
            };
            if let Some(sequence) = tab.pending_requests.remove(&request_id)
                && let Some(entry) = tab
                    .diagnostics
                    .network
                    .iter_mut()
                    .find(|entry| entry.sequence == sequence)
            {
                entry.failure = Some(failure);
            }
        }
        "Network.responseReceived" => {
            let status = event.params["response"]
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|status| u16::try_from(status).ok());
            if !status.is_some_and(|status| status >= 400) {
                return;
            }
            let request_id = event
                .params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut state = inner.state.lock().await;
            let Some(tab) = state.tab_by_cdp_session(&session_id) else {
                return;
            };
            if let Some(sequence) = tab.pending_requests.remove(&request_id)
                && let Some(entry) = tab
                    .diagnostics
                    .network
                    .iter_mut()
                    .find(|entry| entry.sequence == sequence)
            {
                entry.status = status;
            }
        }
        "Target.attachedToTarget" => {
            // A cross-origin iframe lives in its own target. Attaching lets the
            // accessibility tree reach content the main frame cannot see.
            let child_session = event.params["sessionInfo"]
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if child_session.is_empty() {
                return;
            }
            // A page target attached here is a tab the page opened, not a child
            // frame: target discovery adopts it as a tab of its own. Let the
            // automatic session go so the tab owns exactly one session.
            if event.params["sessionInfo"]["targetInfo"]["type"].as_str() == Some("page") {
                let _ = connection
                    .command(
                        "Target.detachFromTarget",
                        json!({ "sessionId": child_session }),
                        Duration::from_millis(SHORT_TIMEOUT_MS),
                    )
                    .await;
                return;
            }
            let child =
                CdpSession::new(Arc::clone(connection), child_session.clone(), String::new());
            for method in ["Page.enable", "Accessibility.enable", "Runtime.enable"] {
                let _ = cdp(&child, method, json!({}), BROWSER_CDP_COMMAND_TIMEOUT_MS).await;
            }
            let _ = cdp(
                &child,
                "Runtime.addBinding",
                json!({ "name": "__vibexBridge" }),
                BROWSER_CDP_COMMAND_TIMEOUT_MS,
            )
            .await;
            let mut state = inner.state.lock().await;
            if let Some(tab) = state.tab_by_cdp_session(&session_id) {
                tab.child_sessions.push(child_session);
            }
        }
        _ => {}
    }
}

/// Adopts a page target the browser discovered as a tab of this runtime.
///
/// `target="_blank"` and `window.open` create a page target of their own. A real
/// browser shows it as a new tab; without adopting it the panel keeps rendering
/// the opener and the click looks like it did nothing.
async fn adopt_discovered_target(
    inner: &Arc<BrowserInner>,
    connection: &Arc<CdpConnection>,
    params: &Value,
    created: bool,
) {
    if created && inner.creating_targets.load(Ordering::SeqCst) > 0 {
        return;
    }
    let info = &params["targetInfo"];
    if info.get("type").and_then(Value::as_str) != Some("page") {
        return;
    }
    let Some(target_id) = info.get("targetId").and_then(Value::as_str) else {
        return;
    };
    let url = info
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("about:blank")
        .to_string();
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let opener_id = info
        .get("openerId")
        .and_then(Value::as_str)
        .map(str::to_string);

    // A tab this runtime already knows: the event is a title or URL update.
    let known = {
        let mut state = inner.state.lock().await;
        if let Some(tab) = state
            .tabs
            .values_mut()
            .find(|tab| tab.target_id == target_id)
        {
            let changed = tab.url != url || tab.title != title;
            // A failed load lands on Chrome's error page; the tab keeps showing
            // what was actually requested.
            if !is_chrome_error_page(&url) {
                tab.url = url.clone();
            }
            tab.title = title.clone();
            Some((tab.tab_id.clone(), changed))
        } else {
            // Targets that existed before discovery was switched on are not
            // tabs; the initial burst must not adopt them.
            if created && state.ignored_targets.remove(target_id) {
                return;
            }
            None
        }
    };
    if let Some((tab_id, changed)) = known {
        if changed {
            let _ = inner.events.send(BrowserServiceEvent::TabChanged(tab_id));
        }
        return;
    }
    if !created {
        return;
    }

    // The opener decides which panel session the tab belongs to and how large
    // it is drawn: the popup takes the opener's place in the same panel.
    let (session_id, viewport, host_device_scale_factor) = {
        let state = inner.state.lock().await;
        let opener = opener_id
            .as_deref()
            .and_then(|opener| state.tabs.values().find(|tab| tab.target_id == opener));
        let session_id = opener
            .and_then(|tab| {
                state
                    .sessions
                    .iter()
                    .find(|(_, session)| session.tabs.contains(&tab.tab_id))
                    .map(|(id, _)| id.clone())
            })
            .or_else(|| {
                (state.sessions.len() == 1)
                    .then(|| state.sessions.keys().next().cloned())
                    .flatten()
            });
        let viewport = opener.map(|tab| tab.viewport).unwrap_or((
            DEFAULT_VIEWPORT_WIDTH,
            DEFAULT_VIEWPORT_HEIGHT,
            1.0,
        ));
        (
            session_id,
            viewport,
            opener.map(|tab| tab.host_device_scale_factor),
        )
    };
    let Some(session_id) = session_id else {
        return;
    };

    let Ok(attached) = connection
        .command(
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            Duration::from_millis(BROWSER_CDP_COMMAND_TIMEOUT_MS),
        )
        .await
    else {
        return;
    };
    let Some(cdp_session_id) = attached.get("sessionId").and_then(Value::as_str) else {
        return;
    };
    let cdp_session_id = cdp_session_id.to_string();
    let session = CdpSession::new(
        Arc::clone(connection),
        cdp_session_id.clone(),
        target_id.to_string(),
    );
    let downloads = {
        let downloads = inner.downloads.lock().await;
        download_behavior(downloads.enabled, &downloads.dir)
    };
    let host_device_scale_factor = match host_device_scale_factor {
        Some(scale) => scale,
        None => {
            let Ok(scale) = read_host_device_scale_factor(&session).await else {
                return;
            };
            scale
        }
    };
    let _ = prepare_tab_session(&session, downloads, viewport, host_device_scale_factor).await;

    let now = unix_timestamp_ms();
    let tab_id = BrowserTabId::new();
    let (frame, _) = watch::channel(None);
    let agent_session_id = {
        let state = inner.state.lock().await;
        state
            .sessions
            .get(&session_id)
            .and_then(|session| match &session.key {
                BrowserSessionKey::Agent(agent) => Some(agent.clone()),
                _ => None,
            })
    };
    let record = TabRecord {
        tab_id: tab_id.clone(),
        target_id: target_id.to_string(),
        session_id: cdp_session_id,
        owner: BrowserTabOwner::User,
        agent_session_id,
        url,
        title,
        status: BrowserTabStatus::Loading,
        generation: 0,
        elements: Vec::new(),
        created_at_ms: now,
        last_activity_at_ms: now,
        frame,
        frame_sequence: Arc::new(AtomicU64::new(0)),
        frame_ack_session_id: None,
        screencast_active: false,
        frame_quality: BrowserCaptureQuality::default(),
        diagnostics: TabDiagnostics::default(),
        pending_requests: HashMap::new(),
        child_sessions: Vec::new(),
        active_operations: Arc::new(AtomicU64::new(0)),
        aborted: Arc::new(AtomicBool::new(false)),
        pending_dialog: None,
        file_chooser_pending: false,
        file_chooser_backend_node: None,
        viewport,
        host_device_scale_factor,
        can_go_back: false,
        can_go_forward: false,
    };
    let inserted = {
        let mut state = inner.state.lock().await;
        if state.tabs.values().any(|tab| tab.target_id == target_id) {
            // A racing event already adopted it.
            false
        } else {
            state.tabs.insert(tab_id.clone(), record);
            match state.sessions.get_mut(&session_id) {
                Some(session) => {
                    session.tabs.push(tab_id.clone());
                    // The new tab is what the panel and the human look at, the
                    // same as a real browser foregrounding a link's target.
                    session.active_tab_id = Some(tab_id.clone());
                    session.last_activity_at_ms = now;
                    state.last_activity_ms = now;
                    true
                }
                None => {
                    state.tabs.remove(&tab_id);
                    false
                }
            }
        }
    };
    if !inserted {
        return;
    }
    let _ = inner
        .events
        .send(BrowserServiceEvent::TabOpened { session_id, tab_id });
}

/// Reads a tab's position in its navigation history into its record.
///
/// The panel's back and forward buttons are enabled from this, so it runs after
/// every navigation and after a history move, and only reports a change when the
/// answer actually changed.
async fn refresh_navigation_state(
    inner: &Arc<BrowserInner>,
    session: &CdpSession,
) -> BrowserResult<()> {
    let history = cdp(
        session,
        "Page.getNavigationHistory",
        json!({}),
        SHORT_TIMEOUT_MS,
    )
    .await?;
    let index = history
        .get("currentIndex")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let entries = history
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0) as i64;
    let can_go_back = index > 0;
    let can_go_forward = index + 1 < entries;
    let changed = {
        let mut state = inner.state.lock().await;
        match state.tab_by_cdp_session(&session.session_id) {
            Some(tab) if tab.can_go_back != can_go_back || tab.can_go_forward != can_go_forward => {
                tab.can_go_back = can_go_back;
                tab.can_go_forward = can_go_forward;
                Some(tab.tab_id.clone())
            }
            _ => None,
        }
    };
    if let Some(tab_id) = changed {
        let _ = inner.events.send(BrowserServiceEvent::TabChanged(tab_id));
    }
    Ok(())
}

/// Largest icon the runtime will carry back to the panel.
const MAX_FAVICON_BYTES: usize = 512 * 1024;
/// Upper bound on base64-encoded `data:` favicon payload length before decoding.
const MAX_FAVICON_DATA_BASE64_LEN: usize = (MAX_FAVICON_BYTES * 4) / 3 + 16;
/// Maximum number of HTTP redirects followed when fetching a favicon.
const MAX_FAVICON_REDIRECTS: usize = 5;

fn is_local_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || a == 0
        || ip.is_broadcast()
        || (a == 100 && (64..=127).contains(&b))
}

fn is_local_or_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_local_or_private_ipv4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
}

fn is_local_or_private_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || matches!(
                    host.as_str(),
                    "metadata.google.internal" | "metadata.goog" | "instance-data"
                )
        }
        Some(url::Host::Ipv4(ip)) => is_local_or_private_ipv4(ip),
        Some(url::Host::Ipv6(ip)) => is_local_or_private_ipv6(ip),
        None => false,
    }
}

fn favicon_allowed_for_page(page_url: Option<&str>, icon_url: &str) -> bool {
    let Ok(icon) = url::Url::parse(icon_url) else {
        return true;
    };
    if !matches!(icon.scheme(), "http" | "https") {
        return true;
    }
    let Some(page_raw) = page_url else {
        return true;
    };
    let Ok(page) = url::Url::parse(page_raw) else {
        return true;
    };
    !(matches!(page.scheme(), "http" | "https")
        && !is_local_or_private_host(&page)
        && is_local_or_private_host(&icon))
}

fn favicon_redirect_allowed(previous: &[url::Url], target: &url::Url) -> Result<(), &'static str> {
    if previous.len() > MAX_FAVICON_REDIRECTS {
        return Err("too many favicon redirects");
    }
    if !matches!(target.scheme(), "http" | "https") {
        return Err("unsupported favicon redirect scheme");
    }
    if let Some(prev) = previous.last()
        && !is_local_or_private_host(prev)
        && is_local_or_private_host(target)
    {
        return Err("cross-network favicon redirect blocked");
    }
    Ok(())
}

fn favicon_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match favicon_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

/// Shared pooled HTTP client for favicon fetches so TLS roots and connection
/// pools are initialized once rather than per page navigation.
fn favicon_http_client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .redirect(favicon_redirect_policy())
                .build()
                .ok()
        })
        .as_ref()
}

/// Fetches an icon URL the page named.
async fn fetch_favicon(url: &str) -> BrowserResult<Option<BrowserFavicon>> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (meta, data) = rest.split_once(',').unwrap_or((rest, ""));
        if !meta.contains("base64") {
            return Ok(None);
        }
        let encoded = data.trim();
        if encoded.is_empty() || encoded.len() > MAX_FAVICON_DATA_BASE64_LEN {
            return Ok(None);
        }
        let mime = meta
            .split(';')
            .next()
            .filter(|mime| !mime.is_empty())
            .unwrap_or("image/png")
            .to_string();
        let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
        else {
            return Ok(None);
        };
        if bytes.is_empty() || bytes.len() > MAX_FAVICON_BYTES {
            return Ok(None);
        }
        return Ok(Some(BrowserFavicon { bytes, mime }));
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return Ok(None);
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Ok(None);
    }
    let Some(client) = favicon_http_client() else {
        return Ok(None);
    };
    let Ok(mut response) = client.get(parsed).send().await else {
        return Ok(None);
    };
    if !response.status().is_success() {
        return Ok(None);
    }
    if let Some(content_length) = response.content_length()
        && content_length > MAX_FAVICON_BYTES as u64
    {
        return Ok(None);
    }
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("image/png")
        .split(';')
        .next()
        .unwrap_or("image/png")
        .to_string();
    let initial_capacity = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(MAX_FAVICON_BYTES).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_capacity);
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > MAX_FAVICON_BYTES {
                    return Ok(None);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return Ok(None),
        }
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(BrowserFavicon { bytes, mime }))
}

/// Removes a tab whose target went away on its own, such as `window.close()`.
async fn handle_target_destroyed(inner: &Arc<BrowserInner>, params: &Value) {
    let Some(target_id) = params.get("targetId").and_then(Value::as_str) else {
        return;
    };
    let (closed, cleared_agent_sessions) = {
        let mut state = inner.state.lock().await;
        if state.ignored_targets.remove(target_id) {
            return;
        }
        let Some(tab_id) = state
            .tabs
            .values()
            .find(|tab| tab.target_id == target_id)
            .map(|tab| tab.tab_id.clone())
        else {
            return;
        };
        state.tabs.remove(&tab_id);
        let mut cleared_agent_sessions = Vec::new();
        for record in state.sessions.values_mut() {
            let had_tab = record.tabs.iter().any(|id| id == &tab_id);
            record.tabs.retain(|id| id != &tab_id);
            if record.active_tab_id.as_ref() == Some(&tab_id) {
                record.active_tab_id = record.tabs.first().cloned();
            }
            if record.agent_tab_id.as_ref() == Some(&tab_id) {
                record.agent_tab_id = None;
            }
            if had_tab && record.tabs.is_empty() {
                record.execution_source = BrowserExecutionSource::User;
                if let BrowserSessionKey::Agent(agent_session_id) = &record.key {
                    cleared_agent_sessions.push(agent_session_id.clone());
                }
            }
        }
        (tab_id, cleared_agent_sessions)
    };
    let _ = inner.events.send(BrowserServiceEvent::TabClosed(closed));
    for agent_session_id in cleared_agent_sessions {
        let _ = inner.events.send(BrowserServiceEvent::AgentControlChanged {
            agent_session_id,
            active: false,
        });
    }
}

fn render_console_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// True for the internal URL Chrome navigates to when a page fails to load.
///
/// The error page itself is worth showing — the panel renders it as a frame —
/// but the URL is not: `chrome-error://chromewebdata/` is not something a human
/// typed or an Agent can act on.
fn is_chrome_error_page(url: &str) -> bool {
    url.starts_with("chrome-error://")
}

async fn push_console(
    inner: &Arc<BrowserInner>,
    cdp_session_id: &str,
    level: String,
    text: String,
    url: Option<String>,
    line: Option<u32>,
) {
    let mut state = inner.state.lock().await;
    if let Some(tab) = state.tab_by_cdp_session(cdp_session_id) {
        let entry = BrowserConsoleEntry {
            tab_id: tab.tab_id.clone(),
            level,
            text,
            at_ms: unix_timestamp_ms(),
            url,
            line,
            sequence: 0,
        };
        tab.diagnostics.push_console(entry);
    }
}

/// Records a download the page started.
///
/// The name is decided here, not by the page: `sanitize_download_filename`
/// keeps the write inside the runtime's download directory, and the guid Chrome
/// actually writes under is only an implementation detail of the rename.
///
/// A refused download is announced too — the page gets no file either way, and
/// the human is the only one who can turn the policy on.
async fn handle_download_will_begin(inner: &Arc<BrowserInner>, params: &Value) {
    let Some(guid) = params.get("guid").and_then(Value::as_str) else {
        return;
    };
    let url = params
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let suggested = params
        .get("suggestedFilename")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let file_name = crate::policy::sanitize_download_filename(suggested, unix_timestamp_ms());
    // Chrome reports the frame, not the target, and the runtime does not track
    // frame ids. A download starts from the page the human or the Agent just
    // touched, which is the tab the state already calls most recently active.
    let tab = {
        let state = inner.state.lock().await;
        state
            .tabs
            .values()
            .max_by_key(|tab| tab.last_activity_at_ms)
            .map(|tab| (tab.tab_id.clone(), tab.session_id.clone()))
    };
    let Some((tab_id, session_id)) = tab else {
        return;
    };
    let (record, directory) = {
        let mut downloads = inner.downloads.lock().await;
        // The same download is announced once per session that carries a
        // download behaviour, and both the browser-level policy and the tab's
        // own settings are in force. The second announcement is the same
        // download; answering it again would toast it twice.
        if downloads.announced.iter().any(|seen| seen == guid) {
            return;
        }
        downloads.announced.push(guid.to_string());
        if downloads.announced.len() > MAX_ANNOUNCED_DOWNLOADS {
            downloads.announced.remove(0);
        }
        let directory = downloads.dir.clone();
        if !downloads.enabled {
            // The behaviour was already denied at the browser, so nothing is
            // written. The panel is told anyway: a click that saves nothing
            // and says nothing looks like the panel is broken.
            drop(downloads);
            let _ = inner
                .events
                .send(BrowserServiceEvent::Download(Box::new(BrowserDownload {
                    guid: guid.to_string(),
                    tab_id,
                    file_name,
                    url,
                    received_bytes: 0,
                    total_bytes: 0,
                    state: BrowserDownloadState::Blocked,
                    path: None,
                    directory,
                })));
            return;
        }
        downloads.pending.insert(
            guid.to_string(),
            PendingDownload {
                tab_id: tab_id.clone(),
                session_id: session_id.clone(),
                file_name: file_name.clone(),
                url: url.clone(),
                received_bytes: 0,
                total_bytes: 0,
            },
        );
        (
            download_record(
                &session_id,
                &tab_id,
                format!("started a download named {file_name}"),
                // Chrome accepted it and is writing the file; nothing is
                // verified until `Browser.downloadProgress` says completed.
                vibex_core::BrowserOperationStatus::Dispatched,
                &url,
            ),
            directory,
        )
    };
    inner.state.lock().await.push_ledger(record);
    let _ = inner
        .events
        .send(BrowserServiceEvent::Download(Box::new(BrowserDownload {
            guid: guid.to_string(),
            tab_id,
            file_name,
            url,
            received_bytes: 0,
            total_bytes: 0,
            state: BrowserDownloadState::InProgress,
            path: None,
            directory,
        })));
}

/// Moves a finished download into place and records it.
///
/// Progress events are forwarded as they arrive; only the terminal ones write a
/// ledger row or move the file.
async fn handle_download_progress(inner: &Arc<BrowserInner>, params: &Value) {
    let Some(guid) = params.get("guid").and_then(Value::as_str) else {
        return;
    };
    let state_name = params
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let received_bytes = params
        .get("receivedBytes")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0) as u64;
    let total_bytes = params
        .get("totalBytes")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0) as u64;
    if state_name == "inProgress" {
        let download = {
            let mut downloads = inner.downloads.lock().await;
            let Some(pending) = downloads.pending.get_mut(guid) else {
                return;
            };
            pending.received_bytes = received_bytes;
            pending.total_bytes = total_bytes;
            BrowserDownload {
                guid: guid.to_string(),
                tab_id: pending.tab_id.clone(),
                file_name: pending.file_name.clone(),
                url: pending.url.clone(),
                received_bytes,
                total_bytes,
                state: BrowserDownloadState::InProgress,
                path: None,
                directory: downloads.dir.clone(),
            }
        };
        let _ = inner
            .events
            .send(BrowserServiceEvent::Download(Box::new(download)));
        return;
    }
    if state_name != "completed" && state_name != "canceled" {
        return;
    }
    let (dir, pending) = {
        let mut downloads = inner.downloads.lock().await;
        let pending = downloads.pending.remove(guid);
        (downloads.dir.clone(), pending)
    };
    let Some(pending) = pending else {
        return;
    };
    let (summary, status, state, path) = if state_name == "completed" {
        // The guid is what Chrome wrote; the reader gets the sanitized name.
        let destination = unique_download_path(&dir, &pending.file_name);
        let _ = tokio::fs::rename(dir.join(guid), &destination).await;
        (
            format!("saved a download as {}", pending.file_name),
            vibex_core::BrowserOperationStatus::Verified,
            BrowserDownloadState::Completed,
            Some(destination),
        )
    } else {
        (
            format!("a download of {} was canceled", pending.file_name),
            vibex_core::BrowserOperationStatus::Failed,
            BrowserDownloadState::Canceled,
            None,
        )
    };
    let record = download_record(
        &pending.session_id,
        &pending.tab_id,
        summary,
        status,
        &pending.url,
    );
    inner.state.lock().await.push_ledger(record);
    let _ = inner
        .events
        .send(BrowserServiceEvent::Download(Box::new(BrowserDownload {
            guid: guid.to_string(),
            tab_id: pending.tab_id,
            file_name: pending.file_name,
            url: pending.url,
            received_bytes: if state == BrowserDownloadState::Completed {
                total_bytes.max(pending.received_bytes)
            } else {
                pending.received_bytes
            },
            total_bytes: total_bytes.max(pending.total_bytes),
            state,
            path,
            directory: dir,
        })));
}

/// Builds the ledger row a download produces.
fn download_record(
    session_id: &str,
    tab_id: &BrowserTabId,
    summary: String,
    status: vibex_core::BrowserOperationStatus,
    url: &str,
) -> vibex_core::BrowserActionRecord {
    vibex_core::BrowserActionRecord {
        id: next_download_record_id(),
        session_id: BrowserSessionId::parse(session_id).unwrap_or_default(),
        tab_id: tab_id.clone(),
        kind: vibex_core::BrowserActionKind::Download,
        summary,
        at_ms: unix_timestamp_ms(),
        status,
        domain: url::Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_string)),
        execution_source: vibex_core::BrowserExecutionSource::User,
    }
}

/// A ledger id for a download, which no tool call produced.
fn next_download_record_id() -> String {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    format!(
        "braction_dl_{}_{}",
        unix_timestamp_ms(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    )
}

/// A path in `dir` that does not overwrite an existing file.
///
/// Two downloads of `report.pdf` are two files, not one: silently replacing the
/// first would lose something the reader asked to keep.
fn unique_download_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("download");
    let extension = path.extension().and_then(|extension| extension.to_str());
    for suffix in 1..=9999u32 {
        let name = match extension {
            Some(extension) => format!("{stem} ({suffix}).{extension}"),
            None => format!("{stem} ({suffix})"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(file_name)
}

async fn handle_screencast_frame(inner: &Arc<BrowserInner>, cdp_session_id: &str, params: &Value) {
    use base64::Engine as _;
    let Some(data) = params.get("data").and_then(Value::as_str) else {
        return;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return;
    };
    if bytes.len() > BROWSER_MAX_FRAME_BYTES {
        tracing::warn!(
            target: "vibex_browser",
            "dropped an oversized screencast frame"
        );
        return;
    }
    let mut state = inner.state.lock().await;
    let Some(tab) = state.tab_by_cdp_session(cdp_session_id) else {
        return;
    };
    let metadata = params.get("metadata").cloned().unwrap_or(Value::Null);
    let frame_metadata = BrowserFrameMetadata {
        offset_top: metadata
            .get("offsetTop")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        page_scale_factor: metadata
            .get("pageScaleFactor")
            .and_then(Value::as_f64)
            .unwrap_or(1.0),
        // Chrome reports the scaled compositor surface as deviceWidth/Height.
        // Clients and DOM geometry use the logical CSS viewport; conversion
        // into the host view belongs to dispatch_input, once, at the CDP edge.
        device_width: tab.viewport.0 as f64,
        device_height: tab.viewport.1 as f64,
        scroll_offset_x: metadata
            .get("scrollOffsetX")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        scroll_offset_y: metadata
            .get("scrollOffsetY")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        timestamp: metadata.get("timestamp").and_then(Value::as_f64),
    };
    let ack_session = params.get("sessionId").and_then(Value::as_i64);

    let sequence = tab.frame_sequence.fetch_add(1, Ordering::SeqCst) + 1;
    tab.frame_ack_session_id = ack_session;
    let frame = BrowserFrame {
        tab_id: tab.tab_id.clone(),
        sequence,
        // The format follows the encoder the tab was started with, so the
        // client's decoder is told the truth instead of sniffing bytes.
        format: tab.frame_quality.frame_format(),
        bytes,
        metadata: frame_metadata,
    };
    // Latest-value semantics: a new frame overwrites whatever was waiting. The
    // consumer only ever gets the freshest picture, and the credit-based ack
    // means Chrome never runs ahead of it.
    let _ = tab.frame.send(Some(frame));
}

/// Reads the pruned accessibility tree for a tab, refreshing generation and
/// element refs in the process.
pub(crate) async fn observe_tab(
    inner: &Arc<BrowserInner>,
    tab_id: &BrowserTabId,
    max_elements: usize,
    depth: u16,
    filter: Option<(Option<String>, Option<String>)>,
) -> BrowserResult<ObservedTab> {
    let (connection, session) = inner.tab_session(tab_id).await?;
    let result = cdp(
        &session,
        "Accessibility.getFullAXTree",
        json!({ "depth": depth }),
        vibex_core::BROWSER_OBSERVE_TIMEOUT_MS,
    )
    .await?;
    let nodes = result
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut pruned = prune_ax_tree(&nodes, max_elements, depth);
    // A cross-origin iframe is a target of its own, so the main frame's tree
    // cannot see inside it. Each attached child session is read separately and
    // merged, which is what makes a third-party login, payment or consent form
    // visible to the Agent at all.
    let child_sessions = {
        let state = inner.state.lock().await;
        state
            .tabs
            .get(tab_id)
            .map(|tab| tab.child_sessions.clone())
            .unwrap_or_default()
    };
    let mut frames = Vec::new();
    for child in &child_sessions {
        let budget = max_elements.saturating_sub(pruned.elements.len());
        if budget == 0 {
            break;
        }
        let child_session = CdpSession::new(Arc::clone(&connection), child.clone(), String::new());
        let Ok(result) = cdp(
            &child_session,
            "Accessibility.getFullAXTree",
            json!({ "depth": depth }),
            vibex_core::BROWSER_OBSERVE_TIMEOUT_MS,
        )
        .await
        else {
            // A frame that will not answer must not fail the whole
            // observation: the page's own tree is still worth returning.
            continue;
        };
        let nodes = result
            .get("nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if crate::ax::merge_frame_elements(&mut pruned, &nodes, child, budget, depth) > 0 {
            frames.push(child.clone());
        }
    }
    if let Some((role_filter, name_filter)) = filter {
        pruned.elements.retain(|element| {
            let role_matches = role_filter
                .as_deref()
                .map(|role| element.role.eq_ignore_ascii_case(role))
                .unwrap_or(true);
            let name_matches = name_filter
                .as_deref()
                .map(|name| {
                    element
                        .name
                        .to_ascii_lowercase()
                        .contains(&name.to_ascii_lowercase())
                })
                .unwrap_or(true);
            role_matches && name_matches
        });
    }

    let (url, title, generation) = {
        let mut state = inner.state.lock().await;
        let tab = state.tabs.get_mut(tab_id).ok_or_else(|| {
            BrowserError::validation("browser_tab_not_found", "the browser tab was not found")
        })?;
        tab.generation = tab.generation.saturating_add(1);
        tab.elements = pruned.elements.clone();
        tab.last_activity_at_ms = unix_timestamp_ms();
        (tab.url.clone(), tab.title.clone(), tab.generation)
    };
    Ok(ObservedTab {
        observation: vibex_core::BrowserObservation {
            tab_id: tab_id.clone(),
            url,
            title,
            generation,
            // Assignment happens here so the public DTO is the one the callers
            // hand on: refs are part of the observation contract, not a detail
            // of how the tool formats it.
            elements: crate::ax::assign_references(&pruned.elements, generation),
            truncated: pruned.truncated,
            // Frames that answered with elements are the ones the model can
            // actually reach; a frame that contributed nothing is not worth
            // listing, because its refs do not exist.
            frames,
        },
        elements: pruned.elements,
    })
}

/// One tab's observation, with the raw elements kept for ref assignment.
///
/// The public [`vibex_core::BrowserObservation`] is the contract; the pruned
/// elements stay alongside it because reference assignment needs the frame each
/// element came from, which the public DTO deliberately does not carry.
pub(crate) struct ObservedTab {
    pub(crate) observation: vibex_core::BrowserObservation,
    pub(crate) elements: Vec<PrunedElement>,
}

/// Refreshes a tab's title from the document.
pub(crate) async fn refresh_tab_title(inner: &Arc<BrowserInner>, tab_id: &BrowserTabId) {
    let Ok((_, session)) = inner.tab_session(tab_id).await else {
        return;
    };
    let Ok(result) = cdp(
        &session,
        "Runtime.evaluate",
        json!({ "expression": "document.title", "returnByValue": true }),
        SHORT_TIMEOUT_MS,
    )
    .await
    else {
        return;
    };
    let Some(title) = result
        .get("result")
        .and_then(|result| result.get("value"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let mut state = inner.state.lock().await;
    if let Some(tab) = state.tabs.get_mut(tab_id) {
        tab.title = title.to_string();
    }
}

/// Reads the current effective observation settings, for the executor.
pub(crate) fn observation_settings(max_elements: Option<u32>, extended: bool) -> (usize, u16) {
    (clamp_max_elements(max_elements), resolve_depth(extended))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_are_denied_until_the_setting_says_otherwise() {
        let dir = std::path::Path::new("/tmp/vibex-downloads");
        assert_eq!(
            download_behavior(false, dir),
            json!({ "behavior": "deny", "eventsEnabled": true }),
            "a page never chooses a write path, and a refused save is still announced"
        );
        assert_eq!(
            download_behavior(true, dir),
            json!({
                "behavior": "allowAndName",
                "downloadPath": "/tmp/vibex-downloads",
                "eventsEnabled": true,
            }),
            "an allowed download is named by the runtime, not the page"
        );
    }

    #[tokio::test]
    async fn the_download_policy_defaults_to_denied_and_is_remembered() {
        let service = BrowserService::new(BrowserServiceConfig::new(
            std::env::temp_dir().join("vibex-browser-downloads-test"),
        ));
        assert!(!service.downloads_enabled().await);
        assert_eq!(
            service.downloads_dir().await,
            std::env::temp_dir()
                .join("vibex-browser-downloads-test")
                .join("downloads")
        );
        service.set_downloads_enabled(true).await;
        assert!(service.downloads_enabled().await);
        service.set_downloads_enabled(false).await;
        assert!(!service.downloads_enabled().await);
    }

    #[test]
    fn two_downloads_of_the_same_name_do_not_replace_each_other() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-download-paths-{}-{}",
            std::process::id(),
            unix_timestamp_ms()
        ));
        std::fs::create_dir_all(&dir).expect("the download directory");
        let first = unique_download_path(&dir, "report.pdf");
        assert_eq!(first, dir.join("report.pdf"));
        std::fs::write(&first, b"one").expect("the first file");
        let second = unique_download_path(&dir, "report.pdf");
        assert_eq!(second, dir.join("report (1).pdf"));
        std::fs::write(&second, b"two").expect("the second file");
        assert_eq!(
            unique_download_path(&dir, "report.pdf"),
            dir.join("report (2).pdf")
        );
        // A name with no extension still gets a distinct path.
        std::fs::write(dir.join("notes"), b"x").expect("a file with no extension");
        assert_eq!(unique_download_path(&dir, "notes"), dir.join("notes (1)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A dev server only joins the allow-list once its port answers, and the
    /// runtime is told exactly once.
    #[tokio::test]
    async fn a_listening_dev_server_is_detected_and_announced() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let port = listener.local_addr().expect("the listener address").port();
        let service = BrowserService::new(BrowserServiceConfig::new(
            std::env::temp_dir().join("vibex-browser-detector-test"),
        ));
        let mut events = service.subscribe();
        let workspace = WorkspaceId::new();

        // Vite prints its banner before it listens; the scanner must not care.
        service.observe_terminal_output(&workspace, "  VITE v5.4.0  ready in 320 ms\n");
        service.observe_terminal_output(
            &workspace,
            &format!("  ➜  Local:   http://127.0.0.1:{port}/\n"),
        );

        let announced = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match events.recv().await {
                    Ok(BrowserServiceEvent::DevServerDetected { origin, .. }) => return origin,
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => panic!("the event stream closed"),
                }
            }
        })
        .await
        .expect("the dev server is announced");
        assert_eq!(announced, format!("http://127.0.0.1:{port}"));

        // The origin is what lets the panel and the Agent reach the project's
        // own server without a domain approval.
        assert!(
            service
                .dev_server_origins(&workspace)
                .await
                .iter()
                .any(|known| known == &announced),
            "the detected origin joins the workspace allow-list"
        );
        // The exemption is scoped to the workspace that printed the URL: a
        // server detected in one project must not open loopback for another.
        assert!(
            service
                .dev_server_origins(&WorkspaceId::new())
                .await
                .is_empty(),
            "another workspace inherits no dev-server exemption"
        );

        service.observe_terminal_output(&workspace, &format!("http://127.0.0.1:{port}/ again\n"));
        let second = tokio::time::timeout(Duration::from_millis(300), events.recv()).await;
        assert!(
            !matches!(
                second,
                Ok(Ok(BrowserServiceEvent::DevServerDetected { .. }))
            ),
            "a reprinted banner must not announce the same server twice"
        );
        drop(listener);
    }

    #[test]
    fn profile_key_is_stable_and_bounded() {
        let key = profile_key("chrome");
        assert_eq!(key, profile_key("chrome"));
        assert_ne!(key, profile_key("edge"));
        assert_eq!(key.len(), 16);
        assert!(!key.contains("chrome"));
    }

    #[test]
    fn preferred_transport_is_the_pipe_on_unix() {
        if cfg!(unix) {
            assert_eq!(preferred_transport(), CdpTransportKind::Pipe);
        } else {
            assert_eq!(preferred_transport(), CdpTransportKind::WebSocket);
        }
    }

    #[test]
    fn input_conversion_matches_cdp_shapes() {
        let (method, params) = input_to_cdp(BrowserInput::MouseMove {
            x: 1.0,
            y: 2.0,
            buttons: 0,
        });
        assert_eq!(method, "Input.dispatchMouseEvent");
        assert_eq!(params["type"], "mouseMoved");
        assert_eq!(params["x"], 1.0);

        let (method, params) = input_to_cdp(BrowserInput::MouseDown {
            x: 3.0,
            y: 4.0,
            button: "left".to_string(),
            click_count: 1,
            modifiers: 0,
        });
        assert_eq!(method, "Input.dispatchMouseEvent");
        assert_eq!(params["type"], "mousePressed");
        assert_eq!(params["button"], "left");

        let (method, params) = input_to_cdp(BrowserInput::Wheel {
            x: 0.0,
            y: 0.0,
            delta_x: 0.0,
            delta_y: -120.0,
        });
        assert_eq!(params["deltaY"], -120.0);
        assert_eq!(method, "Input.dispatchMouseEvent");

        let (method, params) = input_to_cdp(BrowserInput::Key {
            event_type: "keyDown".to_string(),
            key: "Enter".to_string(),
            code: "Enter".to_string(),
            text: Some("\r".to_string()),
            modifiers: 0,
            windows_key_code: 13,
        });
        assert_eq!(method, "Input.dispatchKeyEvent");
        assert_eq!(params["key"], "Enter");
        assert_eq!(params["windowsVirtualKeyCode"], 13);
        assert_eq!(params["text"], "\r");

        let (method, params) = input_to_cdp(BrowserInput::InsertText {
            text: "こんにちは".to_string(),
        });
        assert_eq!(method, "Input.insertText");
        assert_eq!(params["text"], "こんにちは");
    }

    #[test]
    fn mouse_events_carry_the_held_button_mask() {
        // Chrome starts a drag only when the move says a button is down; a
        // scrollbar or a text selection otherwise never receives one.
        let (_, dragging) = input_to_cdp(BrowserInput::MouseMove {
            x: 1.0,
            y: 2.0,
            buttons: 1,
        });
        assert_eq!(dragging["buttons"], 1);
        // The move has to name the button that is down: Blink only runs the
        // selection gesture when the moved button is the pressed one, so
        // `none` here dragged nothing.
        assert_eq!(dragging["button"], "left");
        let (_, released_move) = input_to_cdp(BrowserInput::MouseMove {
            x: 1.0,
            y: 2.0,
            buttons: 0,
        });
        assert_eq!(released_move["button"], "none");
        assert_eq!(held_button(2), "right");
        assert_eq!(held_button(4), "middle");
        assert_eq!(held_button(0), "none");

        let (_, pressed) = input_to_cdp(BrowserInput::MouseDown {
            x: 1.0,
            y: 2.0,
            button: "left".to_string(),
            click_count: 1,
            modifiers: 0,
        });
        assert_eq!(pressed["buttons"], 1);

        let (_, released) = input_to_cdp(BrowserInput::MouseUp {
            x: 1.0,
            y: 2.0,
            button: "left".to_string(),
            click_count: 1,
            modifiers: 0,
        });
        assert_eq!(released["buttons"], 0);

        assert_eq!(button_mask("right"), 2);
        assert_eq!(button_mask("middle"), 4);
        assert_eq!(button_mask("none"), 0);
    }

    #[test]
    fn key_events_without_text_omit_the_field() {
        let (_, params) = input_to_cdp(BrowserInput::Key {
            event_type: "keyUp".to_string(),
            key: "Shift".to_string(),
            code: "ShiftLeft".to_string(),
            text: None,
            modifiers: 8,
            windows_key_code: 16,
        });
        assert!(params.get("text").is_none());
        assert_eq!(params["modifiers"], 8);
    }

    #[test]
    fn observation_settings_are_clamped() {
        let (max, depth) = observation_settings(None, false);
        assert_eq!(max, vibex_core::BROWSER_OBSERVE_DEFAULT_MAX_ELEMENTS);
        assert_eq!(depth, vibex_core::BROWSER_OBSERVE_AX_DEPTH);
        let (_, depth) = observation_settings(Some(10), true);
        assert_eq!(depth, vibex_core::BROWSER_OBSERVE_EXTENDED_AX_DEPTH);
    }

    #[test]
    fn console_values_render_strings_without_quotes() {
        assert_eq!(render_console_value(&json!("hello")), "hello");
        assert_eq!(render_console_value(&json!(42)), "42");
    }

    #[test]
    fn only_the_error_page_url_is_refused_as_a_tab_url() {
        // The requested URL survives a failed load; Chrome's internal error URL
        // never becomes the tab's address.
        assert!(is_chrome_error_page("chrome-error://chromewebdata/"));
        assert!(!is_chrome_error_page("https://example.com/"));
        assert!(!is_chrome_error_page("chrome://version/"));
    }

    #[tokio::test]
    async fn ensure_session_without_launch_works_when_browser_is_disabled() {
        let home = tempfile::tempdir().expect("temp home");
        let mut config = BrowserServiceConfig::new(home.path());
        config.enabled = false;
        let service = BrowserService::new(config);

        let eager = service
            .ensure_session(BrowserSessionKey::Anonymous, None)
            .await
            .expect_err("eager ensure_session should still fail when browser is disabled");
        assert_eq!(eager.code, "browser_feature_disabled");

        let session_id = service
            .ensure_session_without_launch(BrowserSessionKey::Anonymous, None)
            .await;
        let same_session = service
            .ensure_session_without_launch(BrowserSessionKey::Anonymous, None)
            .await;
        assert_eq!(session_id, same_session);

        let ctx = BrowserToolContext {
            session_id: session_id.clone(),
            agent_session_id: None,
            workspace_id: None,
            authorized_roots: Vec::new(),
            tier: BrowserToolTier::Fine,
            approved_origins: vec!["https://example.com".to_string()],
        };
        let listed = service
            .call_tool_checked(&ctx, "browser_list_tabs", &json!({}))
            .await
            .expect("listing tabs on an empty lazy session succeeds without launching Chrome");
        assert!(!listed.is_error);

        let nav_error = service
            .call_tool_checked(
                &ctx,
                "browser_navigate",
                &json!({ "url": "https://example.com" }),
            )
            .await
            .expect_err("navigating triggers lazy launch and surfaces the real browser error");
        assert_eq!(nav_error.code, "browser_feature_disabled");
    }

    #[tokio::test]
    async fn agent_control_changed_tracks_dispatch_and_close_session() {
        let home = tempfile::tempdir().expect("temp home");
        let mut config = BrowserServiceConfig::new(home.path());
        config.enabled = false;
        let service = BrowserService::new(config);

        let agent_session_id = VibexSessionId::new();
        let browser_session_id = service
            .ensure_session_without_launch(BrowserSessionKey::Agent(agent_session_id.clone()), None)
            .await;

        let mut events = service.subscribe();
        let ctx = BrowserToolContext {
            session_id: browser_session_id.clone(),
            agent_session_id: Some(agent_session_id.clone()),
            workspace_id: None,
            authorized_roots: Vec::new(),
            tier: BrowserToolTier::Fine,
            approved_origins: Vec::new(),
        };

        let listed = service
            .call_tool_checked(&ctx, "browser_list_tabs", &json!({}))
            .await
            .expect("browser_list_tabs succeeds on lazy session");
        assert!(!listed.is_error);

        let mut control_events = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let BrowserServiceEvent::AgentControlChanged {
                agent_session_id: id,
                active,
            } = event
            {
                control_events.push((id, active));
            }
        }
        assert_eq!(control_events, vec![(agent_session_id.clone(), true)]);

        service
            .close_session(&browser_session_id)
            .await
            .expect("closing session succeeds");
        control_events.clear();
        while let Ok(event) = events.try_recv() {
            if let BrowserServiceEvent::AgentControlChanged {
                agent_session_id: id,
                active,
            } = event
            {
                control_events.push((id, active));
            }
        }
        assert_eq!(control_events, vec![(agent_session_id, false)]);
        assert!(service.active_agent_control_sessions().await.is_empty());
    }

    #[tokio::test]
    async fn fetch_favicon_reuses_pooled_client_and_fetches_valid_http_icon() {
        let first = favicon_http_client().expect("pooled favicon client");
        let second = favicon_http_client().expect("pooled favicon client");
        assert!(std::ptr::eq(first, second));

        let payload = b"\x89PNG\r\n\x1a\nfavicon-bytes".to_vec();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind favicon test server");
        let addr = listener.local_addr().unwrap();
        let expected = payload.clone();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png; charset=binary\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    expected.len()
                );
                let _ = socket.write_all(headers.as_bytes()).await;
                let _ = socket.write_all(&expected).await;
                let _ = socket.shutdown().await;
            }
        });

        let icon = fetch_favicon(&format!("http://{addr}/favicon.png"))
            .await
            .expect("fetch_favicon should not error")
            .expect("valid HTTP favicon should be returned");
        assert_eq!(icon.mime, "image/png");
        assert_eq!(icon.bytes, payload);

        server.abort();
    }

    #[tokio::test]
    async fn fetch_favicon_rejects_oversized_content_length_without_reading_body() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind oversized content-length favicon server");
        let addr = listener.local_addr().unwrap();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                // Advertise a 100 MiB body and deliberately withhold it so
                // any attempt to read the body would stall until timeout.
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    100 * 1024 * 1024
                );
                let _ = socket.write_all(headers.as_bytes()).await;
                let _ = socket.flush().await;
                let _ = done_rx.await;
            }
        });

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            fetch_favicon(&format!("http://{addr}/huge.png")),
        )
        .await
        .expect("oversized Content-Length should be rejected immediately without reading body")
        .expect("fetch_favicon should return Ok(None)");
        assert!(result.is_none());

        let _ = done_tx.send(());
        server.abort();
    }

    #[tokio::test]
    async fn fetch_favicon_rejects_oversized_chunked_stream_at_cap() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind chunked favicon server");
        let addr = listener.local_addr().unwrap();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                let headers = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: image/x-icon\r\n",
                    "Transfer-Encoding: chunked\r\n",
                    "Connection: close\r\n\r\n"
                );
                let _ = socket.write_all(headers.as_bytes()).await;
                let chunk = vec![b'x'; 64 * 1024];
                let chunk_prefix = format!("{:x}\r\n", chunk.len());
                // Write 9 * 64 KiB = 576 KiB (> 512 KiB MAX_FAVICON_BYTES)
                // without sending the terminating `0\r\n\r\n` so an unbounded
                // `response.bytes().await` would hang instead of rejecting early.
                for _ in 0..9 {
                    if socket.write_all(chunk_prefix.as_bytes()).await.is_err()
                        || socket.write_all(&chunk).await.is_err()
                        || socket.write_all(b"\r\n").await.is_err()
                    {
                        break;
                    }
                }
                let _ = socket.flush().await;
                let _ = done_rx.await;
            }
        });

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            fetch_favicon(&format!("http://{addr}/stream.ico")),
        )
        .await
        .expect("oversized chunked favicon stream should be rejected as soon as cap is exceeded")
        .expect("fetch_favicon should return Ok(None)");
        assert!(result.is_none());

        let _ = done_tx.send(());
        server.abort();
    }

    #[tokio::test]
    async fn fetch_favicon_rejects_oversized_data_uri_up_front() {
        let valid_payload = b"small-icon";
        let valid_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, valid_payload);
        let valid = fetch_favicon(&format!("data:image/svg+xml;base64,{valid_b64}"))
            .await
            .expect("valid data URI should not error")
            .expect("valid data URI should decode");
        assert_eq!(valid.mime, "image/svg+xml");
        assert_eq!(valid.bytes, valid_payload);

        // Exceeds the pre-decode base64 upper bound and is rejected before decoding.
        let huge_encoded = "A".repeat(MAX_FAVICON_DATA_BASE64_LEN + 32);
        let huge = fetch_favicon(&format!("data:image/png;base64,{huge_encoded}"))
            .await
            .expect("oversized data URI should return Ok(None)");
        assert!(huge.is_none());

        // Exact boundary: MAX_FAVICON_BYTES succeeds, MAX_FAVICON_BYTES + 1 is rejected.
        let at_limit_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            vec![0xABu8; MAX_FAVICON_BYTES],
        );
        let at_limit = fetch_favicon(&format!("data:image/png;base64,{at_limit_b64}"))
            .await
            .expect("at-limit data URI should not error")
            .expect("at-limit data URI should succeed");
        assert_eq!(at_limit.bytes.len(), MAX_FAVICON_BYTES);

        let over_limit_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            vec![0xABu8; MAX_FAVICON_BYTES + 1],
        );
        let over_limit = fetch_favicon(&format!("data:image/png;base64,{over_limit_b64}"))
            .await
            .expect("over-limit data URI should return Ok(None)");
        assert!(over_limit.is_none());
    }

    #[tokio::test]
    async fn dev_servers_recovers_poisoned_mutex_and_caps_workspace_cardinality() {
        let home = tempfile::tempdir().unwrap();
        let service = BrowserService::new(BrowserServiceConfig::new(home.path()));

        let poisoned_inner = Arc::clone(&service.inner);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_inner.dev_servers.lock().unwrap();
            panic!("intentional dev_servers poison");
        })
        .join();
        assert!(service.inner.dev_servers.is_poisoned());

        let mut last_ws = WorkspaceId::new();
        for i in 0..(MAX_DEV_SERVER_WORKSPACES + 32) {
            let ws = WorkspaceId::new();
            service.observe_terminal_output(&ws, &format!("plain output {i}\n"));
            last_ws = ws;
        }
        // Re-observing an existing workspace must not grow past the cap.
        service.observe_terminal_output(&last_ws, "more output\n");

        let scanners = service
            .inner
            .dev_servers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(scanners.len(), MAX_DEV_SERVER_WORKSPACES);
        assert!(scanners.contains_key(&last_ws));
    }

    #[test]
    fn is_local_or_private_host_and_page_favicon_pna_policy() {
        for local in [
            "http://localhost/icon.png",
            "http://app.localhost:5173/icon.png",
            "http://localhost./icon.png",
            "http://127.0.0.1:8080/icon.png",
            "http://127.255.0.1/icon.png",
            "http://10.0.0.1/icon.png",
            "http://172.16.0.1/icon.png",
            "http://172.31.255.254/icon.png",
            "http://192.168.1.1/icon.png",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/icon.png",
            "http://100.127.255.254/icon.png",
            "http://0.0.0.0/icon.png",
            "http://0.1.2.3/icon.png",
            "http://255.255.255.255/icon.png",
            "http://[::1]:3000/icon.png",
            "http://[::]/icon.png",
            "http://[fc00::1]/icon.png",
            "http://[fd12:3456::1]/icon.png",
            "http://[fe80::1]/icon.png",
            "http://[::ffff:127.0.0.1]/icon.png",
            "http://[::ffff:169.254.169.254]/icon.png",
            "http://[::ffff:10.0.0.1]/icon.png",
        ] {
            let parsed = url::Url::parse(local).expect(local);
            assert!(
                is_local_or_private_host(&parsed),
                "expected {local} to be classified as local/private"
            );
        }

        for public in [
            "https://example.com/favicon.ico",
            "https://cdn.attacker.example/icon.png",
            "https://1.1.1.1/favicon.ico",
            "https://8.8.8.8/favicon.ico",
            "https://172.32.0.1/favicon.ico",
            "https://100.63.255.255/favicon.ico",
            "https://100.128.0.1/favicon.ico",
            "https://[2606:4700:4700::1111]/favicon.ico",
            "https://[::ffff:1.1.1.1]/favicon.ico",
        ] {
            let parsed = url::Url::parse(public).expect(public);
            assert!(
                !is_local_or_private_host(&parsed),
                "expected {public} to be classified as public"
            );
        }

        // Public page pointing link.href at loopback / cloud metadata is blocked.
        assert!(!favicon_allowed_for_page(
            Some("https://attacker.example/index.html"),
            "http://127.0.0.1:8080/secret.png",
        ));
        assert!(!favicon_allowed_for_page(
            Some("https://attacker.example/index.html"),
            "http://169.254.169.254/latest/meta-data/",
        ));
        assert!(!favicon_allowed_for_page(
            Some("https://attacker.example/index.html"),
            "http://[::ffff:127.0.0.1]:9000/icon.png",
        ));
        // Public page pointing at public CDN or inline data URI is allowed.
        assert!(favicon_allowed_for_page(
            Some("https://attacker.example/index.html"),
            "https://cdn.example.net/favicon.png",
        ));
        assert!(favicon_allowed_for_page(
            Some("https://attacker.example/index.html"),
            "data:image/png;base64,AAAA",
        ));
        // Local dev-server page pointing at loopback/local favicon continues to work.
        assert!(favicon_allowed_for_page(
            Some("http://localhost:5173/dashboard"),
            "http://127.0.0.1:5173/favicon.ico",
        ));
        assert!(favicon_allowed_for_page(
            Some("http://192.168.1.42:3000/"),
            "http://192.168.1.42:3000/favicon.svg",
        ));
    }

    #[tokio::test]
    async fn fetch_favicon_redirect_policy_blocks_public_to_private_and_allows_local_redirects() {
        let public_src = url::Url::parse("https://attacker.example/icon.png").unwrap();
        let public_cdn = url::Url::parse("https://cdn.example.net/icon.png").unwrap();
        let local_a = url::Url::parse("http://127.0.0.1:3000/old.ico").unwrap();
        let local_b = url::Url::parse("http://127.0.0.1:3000/new.png").unwrap();
        let metadata = url::Url::parse("http://169.254.169.254/latest/meta-data/").unwrap();
        let file_url = url::Url::parse("file:///etc/passwd").unwrap();

        assert!(favicon_redirect_allowed(std::slice::from_ref(&public_src), &public_cdn).is_ok());
        assert!(favicon_redirect_allowed(std::slice::from_ref(&local_a), &local_b).is_ok());
        assert!(favicon_redirect_allowed(std::slice::from_ref(&public_src), &local_b).is_err());
        assert!(favicon_redirect_allowed(std::slice::from_ref(&public_src), &metadata).is_err());
        assert!(
            favicon_redirect_allowed(&[local_a.clone(), public_src.clone()], &local_b).is_err()
        );
        assert!(favicon_redirect_allowed(std::slice::from_ref(&public_src), &file_url).is_err());
        assert!(
            favicon_redirect_allowed(
                &[
                    public_src.clone(),
                    public_cdn.clone(),
                    public_src.clone(),
                    public_cdn.clone(),
                    public_src.clone(),
                    public_cdn.clone(),
                ],
                &public_src,
            )
            .is_err()
        );

        // End-to-end: same-local 302 redirect succeeds via `fetch_favicon`.
        let payload = b"\x89PNG\r\n\x1a\nredirected-local-favicon".to_vec();
        let local_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind local redirect favicon server");
        let local_addr = local_listener.local_addr().unwrap();
        let expected_payload = payload.clone();
        let local_server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            for _ in 0..2 {
                if let Ok((mut socket, _)) = local_listener.accept().await {
                    let mut req = [0u8; 2048];
                    let n = socket.read(&mut req).await.unwrap_or(0);
                    let req_text = String::from_utf8_lossy(&req[..n]);
                    if req_text.starts_with("GET /old.ico") {
                        let resp = format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://{local_addr}/new.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else {
                        let headers = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            expected_payload.len()
                        );
                        let _ = socket.write_all(headers.as_bytes()).await;
                        let _ = socket.write_all(&expected_payload).await;
                    }
                    let _ = socket.shutdown().await;
                }
            }
        });

        let local_icon = fetch_favicon(&format!("http://{local_addr}/old.ico"))
            .await
            .expect("same-local redirect should not error")
            .expect("same-local redirect should return favicon");
        assert_eq!(local_icon.bytes, payload);
        local_server.abort();

        // End-to-end: public host redirecting 302 -> 127.0.0.1 is blocked before
        // connecting to the internal loopback listener.
        let secret_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind secret loopback listener");
        let secret_addr = secret_listener.local_addr().unwrap();
        let secret_hits = Arc::new(AtomicUsize::new(0));
        let secret_hits_clone = Arc::clone(&secret_hits);
        let secret_server = tokio::spawn(async move {
            while secret_listener.accept().await.is_ok() {
                secret_hits_clone.fetch_add(1, Ordering::SeqCst);
            }
        });

        let attacker_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind simulated public host listener");
        let attacker_addr = attacker_listener.local_addr().unwrap();
        let attacker_server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut socket, _)) = attacker_listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{secret_addr}/secret.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .resolve("attacker.example", attacker_addr)
            .redirect(favicon_redirect_policy())
            .build()
            .expect("build favicon test client");
        let err = client
            .get(format!(
                "http://attacker.example:{}/icon.png",
                attacker_addr.port()
            ))
            .send()
            .await
            .expect_err("public -> loopback 302 redirect must be blocked");
        assert!(err.is_redirect(), "expected redirect error, got {err}");
        assert_eq!(
            secret_hits.load(Ordering::SeqCst),
            0,
            "blocked redirect must never connect to loopback target"
        );

        attacker_server.abort();
        secret_server.abort();
    }
}
