//! Cloud Assistant runtime service, connector abstraction, and sync engine.
//!
//! Cloud Assistants (`BotBackingKind::CloudAssistant`) connect external hosted
//! personal/work assistants into Vibex Bot Space without ever exposing local
//! workspaces, Git repos, terminals, local MCP servers, or Model Provider keys.

#[cfg(test)]
pub mod manus;
pub mod plugin_bridge;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use vibex_agent::AgentManager;
use vibex_bot::{
    BotHomeFs, build_cloud_handoff_timeline_event, evaluate_cloud_handoff_redaction,
    format_cloud_handoff_return_wake_prompt, narrow_cloud_approval_options,
    normalize_cloud_echo_text_sha256, sha256_hex, truncate_utf8_bytes, validate_public_https_url,
};
use vibex_config_switch::PluginConfigService;
#[cfg(not(test))]
use vibex_config_switch::secrets::{
    delete_cloud_assistant_secret, resolve_cloud_assistant_secret, store_cloud_assistant_secret,
};
use vibex_core::{
    AgentId, AgentMessagePayload, AgentSession, AgentSessionSafety, AgentSessionState,
    BOT_TIMELINE_EVENT_CORRELATION_PREFIX, BotAutonomyPreset, BotAvatar, BotAvatarColor,
    BotAvatarKind, BotBackingKind, BotEvent, BotExecutionPolicy, BotExpressionState, BotId,
    BotInboxMarkState, BotLookAroundConfig, BotMemoryConfig, BotNeedsYouEntry, BotPeerLinkPreset,
    BotRecord, BotReplyStyle, BotSessionKind, BotSessionLink, BotWait, BotWaitId, BotWaitKind,
    BotWaitStatus, CLOUD_ASSISTANT_DEFAULT_HANDOFF_TTL_MS, CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES,
    CLOUD_ASSISTANT_MAX_HANDOFF_PROMPT_BYTES, CLOUD_ASSISTANT_MAX_HANDOFF_RESULT_BYTES,
    CLOUD_ASSISTANT_MAX_HANDOFF_SUMMARY_BYTES, CLOUD_ASSISTANT_PENDING_ECHO_TTL_MS,
    CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID, CloudAssistantAccountId, CloudAssistantAccountRecord,
    CloudAssistantAccountUpdateRequest, CloudAssistantAccountView, CloudAssistantApprovalOption,
    CloudAssistantApprovalTicket, CloudAssistantApprovalTicketStatus, CloudAssistantAuthKind,
    CloudAssistantCapabilities, CloudAssistantConnectRequest, CloudAssistantConnectResult,
    CloudAssistantConnectionState, CloudAssistantConnectorId, CloudAssistantConnectorSummary,
    CloudAssistantConversationRecord, CloudAssistantConversationView,
    CloudAssistantHandoffConsentDecision, CloudAssistantHandoffConversationMode,
    CloudAssistantHandoffGrant, CloudAssistantHandoffGrantRequest, CloudAssistantHandoffOrigin,
    CloudAssistantHandoffPhase, CloudAssistantHandoffRecord, CloudAssistantMessageOrigin,
    CloudAssistantNeedsYouKind, CloudAssistantNeedsYouPayload,
    CloudAssistantOpenConversationRequest, CloudAssistantOpenConversationResult,
    CloudAssistantPollProfile, CloudAssistantReconnectRequest,
    CloudAssistantResolveApprovalRequest, CloudAssistantResolveHandoffConsentRequest,
    CloudAssistantSubtask, CloudAssistantSubtaskStatus, ErrorCategory, MessageAttachment,
    MessageProvenance, PluginId, PluginLifecycleState, ReasoningPayload, SessionToolSettings,
    SystemNoticeLevel, SystemNoticePayload, TimelineErrorPayload, TimelineItem, TimelineItemId,
    TimelinePayload, TimelineRedactionState, TimelineSource, ToolCallPayload, ToolCallStatus,
    UserMessageDelivery, UserMessagePayload, VibexError, VibexResult, VibexSessionId,
    WorkspaceMode, encode_cloud_message_correlation, unix_timestamp_ms,
};
use vibex_db::{
    BotRepository, BotWaitRepository, CloudAssistantPendingEchoRecord, CloudAssistantRepository,
    DbConnectionPool, PooledDbConnection, SessionRepository, TimelineRepository,
    WorkspaceRepository,
};

const CLOUD_ASSISTANT_AGENT_ID: &str = "cloud-assistant";
const INITIAL_SYNC_LIMIT: usize = 200;
const INCREMENTAL_SYNC_LIMIT: usize = 50;
const IDLE_WATCH_WINDOW_MS: i64 = 14 * 24 * 60 * 60 * 1000;
const IDLE_WATCH_MAX_CONVERSATIONS: usize = 6;
const MIN_CONV_LIST_POLL_INTERVAL_MS: i64 = 60_000;
const OPEN_CONVERSATION_FRESH_SYNC_WINDOW_MS: i64 = 10_000;
const MIN_BACKOFF_MS: u64 = 10_000;
const MAX_BACKOFF_MS: u64 = 300_000;
const LONG_TURN_POLL_MS: u64 = 10_000;
const MAX_TURN_FOLLOW_DURATION: Duration = Duration::from_secs(30 * 60);
const CLOUD_HANDOFF_MAX_TITLE_CHARS: usize = 160;
const CLOUD_ASSISTANT_MAX_ROUTINE_RUNS_PER_DAY: u32 = 20;
const CLOUD_ASSISTANT_ROUTINE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const CLOUD_HANDOFF_EMPTY_SETTLE_GRACE_MS: i64 = 20_000;

/// Per-call runtime credentials and opaque connector metadata.
#[derive(Debug, Clone)]
pub struct CloudConnectorContext {
    pub account_id: CloudAssistantAccountId,
    pub api_key: Option<String>,
    pub meta_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudRemoteAccountInfo {
    pub remote_account_id: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudRemoteConversation {
    pub remote_conversation_id: String,
    pub title: String,
    pub updated_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAttachment {
    pub name: String,
    pub mime_type: String,
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudNormalizedMessageKind {
    User {
        text: String,
        attachments: Vec<CloudAttachment>,
        client_ref: Option<String>,
    },
    Assistant {
        text: String,
        attachments: Vec<CloudAttachment>,
        streaming: bool,
        proactive: bool,
    },
    Thought {
        text: String,
    },
    Step {
        title: String,
        detail: String,
        status: CloudAssistantSubtaskStatus,
    },
    Subtask(CloudAssistantSubtask),
    Error {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudNormalizedMessage {
    pub remote_message_id: String,
    pub at_ms: Option<i64>,
    pub kind: CloudNormalizedMessageKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudPendingApproval {
    pub remote_ask_id: String,
    pub remote_ask_kind: String,
    pub title: String,
    pub detail: String,
    pub options: Vec<CloudAssistantApprovalOption>,
    pub external_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudConversationRead {
    pub title: Option<String>,
    pub messages: Vec<CloudNormalizedMessage>,
    pub working: Option<bool>,
    pub approvals: Vec<CloudPendingApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudOutboundImage {
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub filename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudOutboundMessage {
    pub text: String,
    pub images: Vec<CloudOutboundImage>,
    pub client_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudSendReceipt {
    pub remote_conversation_id: String,
    pub remote_message_id: Option<String>,
    pub client_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudApprovalDecision {
    pub option_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudConnectorError {
    SignedOut(String),
    DisabledByAdvisory(String),
    Unreachable(String),
    RateLimited(String),
    UnknownOutcome(String),
    NotFound(String),
    Refused(String),
    SsrfBlocked(String),
    Unsupported(String),
}

impl CloudConnectorError {
    pub fn into_vibex_error(self) -> VibexError {
        match self {
            Self::SignedOut(msg) => VibexError::permission("cloud_assistant_signed_out", msg),
            Self::DisabledByAdvisory(msg) => {
                VibexError::permission("cloud_assistant_advisory_disabled", msg)
            }
            Self::Unreachable(msg) => {
                VibexError::new(ErrorCategory::Remote, "cloud_assistant_unreachable", msg)
            }
            Self::RateLimited(msg) => {
                VibexError::new(ErrorCategory::Remote, "cloud_assistant_rate_limited", msg)
            }
            Self::UnknownOutcome(msg) => VibexError::new(
                ErrorCategory::Remote,
                "cloud_assistant_send_unknown_outcome",
                msg,
            ),
            Self::NotFound(msg) => VibexError::storage("cloud_assistant_not_found", msg),
            Self::Refused(msg) => VibexError::validation("cloud_assistant_refused", msg),
            Self::SsrfBlocked(msg) => VibexError::permission("cloud_assistant_ssrf_blocked", msg),
            Self::Unsupported(msg) => VibexError::capability("cloud_assistant_unsupported", msg),
        }
    }
}

/// Connector protocol implemented by built-in and plugin-contributed Cloud Assistants.
#[async_trait]
pub trait CloudAssistantConnector: Send + Sync {
    fn summary(&self) -> CloudAssistantConnectorSummary;
    fn capabilities(&self) -> CloudAssistantCapabilities;
    fn poll_profile(&self) -> CloudAssistantPollProfile;

    async fn verify_account(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<CloudRemoteAccountInfo, CloudConnectorError>;

    async fn list_conversations(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError>;

    async fn read_conversation(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        limit: usize,
    ) -> Result<CloudConversationRead, CloudConnectorError>;

    async fn send_message(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: Option<&str>,
        payload: CloudOutboundMessage,
    ) -> Result<CloudSendReceipt, CloudConnectorError>;

    async fn cancel_turn(
        &self,
        _ctx: &CloudConnectorContext,
        _remote_conversation_id: &str,
    ) -> Result<(), CloudConnectorError> {
        Err(CloudConnectorError::Unsupported(
            "This Cloud Assistant does not support canceling an in-flight turn".to_string(),
        ))
    }

    async fn resolve_approval(
        &self,
        _ctx: &CloudConnectorContext,
        _remote_conversation_id: &str,
        _remote_ask_id: &str,
        _remote_ask_kind: &str,
        _decision: CloudApprovalDecision,
    ) -> Result<(), CloudConnectorError> {
        Err(CloudConnectorError::Unsupported(
            "This Cloud Assistant does not support in-app approvals".to_string(),
        ))
    }

    async fn fetch_attachment(
        &self,
        _ctx: &CloudConnectorContext,
        _source: &str,
        _max_bytes: usize,
    ) -> Result<Vec<u8>, CloudConnectorError> {
        Err(CloudConnectorError::Unsupported(
            "This Cloud Assistant does not support attachment downloads".to_string(),
        ))
    }

    /// Optional anti-wake probe for connectors whose remote environments scale
    /// to zero on HTTP reads. Returning `Ok(true)` skips background polling.
    async fn check_asleep(
        &self,
        _ctx: &CloudConnectorContext,
    ) -> Result<bool, CloudConnectorError> {
        Ok(false)
    }
}

/// Host callbacks attached by `BotHandle` to avoid circular runtime locks.
pub struct CloudAssistantCallbacks {
    pub emit_bot_event: Arc<dyn Fn(BotEvent) + Send + Sync>,
    pub wake_bot_info_only: Arc<dyn Fn(BotId, VibexSessionId, String) + Send + Sync>,
    pub deliver_room_handoff:
        Arc<dyn Fn(String, CloudAssistantHandoffRecord, Option<String>) + Send + Sync>,
}

#[derive(Default)]
struct AccountSyncBackoff {
    failures: u32,
    next_allowed_at_ms: i64,
}

/// Summary of a plugin Cloud Assistant connector synchronization pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginConnectorSyncReport {
    pub registered_connectors: usize,
    pub transitioned_accounts: usize,
}

#[derive(Clone)]
pub struct CloudAssistantHandle {
    service: Arc<CloudAssistantService>,
}

type AsyncLock = Arc<tokio::sync::Mutex<()>>;
type AccountMirrorLockMap = HashMap<CloudAssistantAccountId, AsyncLock>;
type ConversationSyncLockMap = HashMap<(CloudAssistantAccountId, String), AsyncLock>;

struct CloudAssistantService {
    home_dir: PathBuf,
    home_fs: BotHomeFs,
    db_path: PathBuf,
    db_pool: DbConnectionPool,
    manager: Arc<AgentManager>,
    vibex_use: RwLock<Option<Weak<crate::vibex_use::VibexUseService>>>,
    connectors: RwLock<HashMap<CloudAssistantConnectorId, Arc<dyn CloudAssistantConnector>>>,
    callbacks: RwLock<Option<CloudAssistantCallbacks>>,
    backoff: Mutex<HashMap<CloudAssistantAccountId, AccountSyncBackoff>>,
    last_conv_list_at_ms: Mutex<HashMap<CloudAssistantAccountId, i64>>,
    active_turn_pollers: Mutex<HashSet<(CloudAssistantAccountId, String)>>,
    active_title_refreshes: Mutex<HashSet<(CloudAssistantAccountId, String)>>,
    account_mirror_locks: Mutex<AccountMirrorLockMap>,
    conversation_sync_locks: Mutex<ConversationSyncLockMap>,
    #[cfg(test)]
    test_secrets: Mutex<HashMap<String, String>>,
    bg_started: AtomicBool,
    shutting_down: AtomicBool,
    shutdown_notify: Notify,
}

impl CloudAssistantHandle {
    pub fn new(home_dir: PathBuf, db_path: PathBuf, manager: Arc<AgentManager>) -> Self {
        let connectors: HashMap<CloudAssistantConnectorId, Arc<dyn CloudAssistantConnector>> =
            HashMap::new();
        let db_pool = if manager.database_path() == db_path {
            manager.database_pool().clone()
        } else {
            DbConnectionPool::new(&db_path)
        };

        Self {
            service: Arc::new(CloudAssistantService {
                home_fs: BotHomeFs::new(home_dir.clone()),
                home_dir,
                db_path,
                db_pool,
                manager,
                vibex_use: RwLock::new(None),
                connectors: RwLock::new(connectors),
                callbacks: RwLock::new(None),
                backoff: Mutex::new(HashMap::new()),
                last_conv_list_at_ms: Mutex::new(HashMap::new()),
                active_turn_pollers: Mutex::new(HashSet::new()),
                active_title_refreshes: Mutex::new(HashSet::new()),
                account_mirror_locks: Mutex::new(HashMap::new()),
                conversation_sync_locks: Mutex::new(HashMap::new()),
                #[cfg(test)]
                test_secrets: Mutex::new(HashMap::new()),
                bg_started: AtomicBool::new(false),
                shutting_down: AtomicBool::new(false),
                shutdown_notify: Notify::new(),
            }),
        }
    }

    pub fn attach_vibex_use(&self, vibex_use: &Arc<crate::vibex_use::VibexUseService>) {
        let mut guard = self
            .service
            .vibex_use
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *guard = Some(Arc::downgrade(vibex_use));
    }

    /// Reconciles all plugin-contributed Cloud Assistant connectors and
    /// atomically transitions connected accounts when plugins are enabled,
    /// disabled, revoked by security advisory, upgraded, or uninstalled.
    pub fn sync_plugin_connectors(&self) -> VibexResult<PluginConnectorSyncReport> {
        self.service.sync_plugin_connectors()
    }

    pub fn attach_callbacks(&self, callbacks: CloudAssistantCallbacks) {
        let mut guard = self
            .service
            .callbacks
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *guard = Some(callbacks);
    }

    pub fn register_connector(&self, connector: Arc<dyn CloudAssistantConnector>) {
        let id = connector.summary().connector_id;
        let mut guard = self
            .service
            .connectors
            .write()
            .unwrap_or_else(|p| p.into_inner());
        guard.insert(id, connector);
    }

    /// Starts the background idle poll & handoff-expiry loop (offline-safe:
    /// never blocks boot or performs network calls synchronously on startup).
    pub fn start_background_sync(&self) {
        if self
            .service
            .bg_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let service = Arc::clone(&self.service);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                service.background_idle_loop().await;
            });
        }
    }

    pub fn shutdown(&self) {
        self.service.shutting_down.store(true, Ordering::Release);
        self.service.shutdown_notify.notify_waiters();
    }

    pub fn list_connectors(&self) -> Vec<CloudAssistantConnectorSummary> {
        self.service.list_connectors()
    }

    pub fn list_accounts(&self) -> VibexResult<Vec<CloudAssistantAccountView>> {
        self.service.list_accounts()
    }

    pub async fn connect_account(
        &self,
        request: CloudAssistantConnectRequest,
    ) -> VibexResult<CloudAssistantConnectResult> {
        self.service.connect_account(request).await
    }

    pub async fn reconnect_account(
        &self,
        request: CloudAssistantReconnectRequest,
    ) -> VibexResult<CloudAssistantAccountView> {
        self.service.reconnect_account(request).await
    }

    pub async fn disconnect_account(
        &self,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<bool> {
        self.service.disconnect_account(account_id).await
    }

    pub fn update_account(
        &self,
        request: CloudAssistantAccountUpdateRequest,
    ) -> VibexResult<CloudAssistantAccountView> {
        self.service.update_account(request)
    }

    pub async fn list_conversations(
        &self,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<Vec<CloudAssistantConversationView>> {
        self.service.list_conversations(account_id).await
    }

    pub async fn open_conversation(
        &self,
        request: CloudAssistantOpenConversationRequest,
    ) -> VibexResult<CloudAssistantOpenConversationResult> {
        self.service.open_conversation(request).await
    }

    pub async fn retry_sync(
        &self,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<CloudAssistantAccountView> {
        self.service.retry_sync(account_id).await
    }

    pub async fn cancel_turn(
        &self,
        account_id: &CloudAssistantAccountId,
        session_id: Option<&VibexSessionId>,
    ) -> VibexResult<()> {
        self.service.cancel_turn(account_id, session_id).await
    }

    pub fn list_handoffs(
        &self,
        bot_id: Option<&BotId>,
        active_only: bool,
    ) -> VibexResult<Vec<CloudAssistantHandoffRecord>> {
        let conn = self.service.open()?;
        CloudAssistantRepository::list_handoffs(&conn, bot_id, active_only)
    }

    pub async fn resolve_approval(
        &self,
        request: CloudAssistantResolveApprovalRequest,
    ) -> VibexResult<CloudAssistantApprovalTicket> {
        self.service.resolve_approval(request).await
    }

    pub async fn resolve_handoff_consent(
        &self,
        request: CloudAssistantResolveHandoffConsentRequest,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        self.service.resolve_handoff_consent(request).await
    }

    pub async fn cancel_handoff(
        &self,
        handoff_id: &str,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        self.service.cancel_handoff(handoff_id).await
    }

    pub fn list_handoff_grants(
        &self,
        target_account_id: Option<&CloudAssistantAccountId>,
    ) -> VibexResult<Vec<CloudAssistantHandoffGrant>> {
        let conn = self.service.open()?;
        CloudAssistantRepository::list_handoff_grants(&conn, target_account_id)
    }

    pub fn update_handoff_grant(
        &self,
        request: CloudAssistantHandoffGrantRequest,
    ) -> VibexResult<CloudAssistantHandoffGrant> {
        let mut conn = self.service.open()?;
        let now = unix_timestamp_ms();
        let grant = CloudAssistantHandoffGrant {
            source_bot_id: request.source_bot_id,
            target_account_id: request.target_account_id,
            auto_approve_handoff: request.auto_approve_handoff,
            allow_in_routines: request.allow_in_routines,
            max_routine_runs_day: request
                .max_routine_runs_day
                .clamp(1, CLOUD_ASSISTANT_MAX_ROUTINE_RUNS_PER_DAY),
            granted_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::upsert_handoff_grant(&mut conn, &grant)
    }

    pub async fn send_direct_message(
        &self,
        bot_id: &BotId,
        session_id: Option<VibexSessionId>,
        text: String,
        attachments: Vec<MessageAttachment>,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.service
            .send_direct_message(bot_id, session_id, text, attachments)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn initiate_handoff(
        &self,
        source_bot_id: Option<BotId>,
        source_session_id: VibexSessionId,
        source_origin: CloudAssistantHandoffOrigin,
        target_bot_ref: &str,
        title: String,
        prompt: String,
        context_summary: String,
        conversation_mode: CloudAssistantHandoffConversationMode,
        idempotency_key: Option<String>,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        self.service
            .initiate_handoff_internal(
                source_bot_id,
                source_session_id,
                None,
                source_origin,
                target_bot_ref,
                title,
                prompt,
                context_summary,
                conversation_mode,
                idempotency_key,
            )
            .await
    }

    /// Initiates a durable `BotRoom`-bound handoff to a Cloud Assistant so its
    /// streaming updates, approvals, and final reply (or failure notice) are
    /// delivered directly back into `source_room_id` rather than a private DM.
    #[allow(clippy::too_many_arguments)]
    pub async fn initiate_room_handoff(
        &self,
        source_bot_id: Option<BotId>,
        source_session_id: VibexSessionId,
        source_room_id: String,
        source_origin: CloudAssistantHandoffOrigin,
        target_bot_ref: &str,
        title: String,
        prompt: String,
        context_summary: String,
        conversation_mode: CloudAssistantHandoffConversationMode,
        idempotency_key: Option<String>,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        self.service
            .initiate_handoff_internal(
                source_bot_id,
                source_session_id,
                Some(source_room_id),
                source_origin,
                target_bot_ref,
                title,
                prompt,
                context_summary,
                conversation_mode,
                idempotency_key,
            )
            .await
    }

    pub fn resolve_target_bot_id(&self, target_bot_ref: &str) -> VibexResult<BotId> {
        let conn = self.service.open()?;
        let (_account, bot) = self
            .service
            .resolve_target_cloud_assistant(&conn, target_bot_ref)?;
        Ok(bot.id)
    }

    pub fn list_cloud_assistants_for_tool(&self) -> VibexResult<Vec<serde_json::Value>> {
        self.service.list_cloud_assistants_for_tool()
    }

    pub fn build_cloud_assistants_prompt_section(&self) -> String {
        self.service.build_cloud_assistants_prompt_section()
    }

    pub fn list_needs_you_entries(
        &self,
        bot_id_filter: Option<&BotId>,
        marks: &HashMap<String, BotInboxMarkState>,
    ) -> VibexResult<Vec<BotNeedsYouEntry>> {
        self.service.list_needs_you_entries(bot_id_filter, marks)
    }

    pub async fn reconcile_handoff_wait(&self, wait: &BotWait) -> VibexResult<()> {
        self.service.reconcile_handoff_wait(wait).await
    }

    pub fn cleanup_deleted_cloud_bot(&self, bot: &BotRecord) {
        self.service.cleanup_deleted_cloud_bot(bot);
    }

    pub async fn sync_conversation_once(
        &self,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        during_turn: bool,
    ) -> VibexResult<bool> {
        self.service
            .sync_conversation(account_id, remote_conversation_id, during_turn)
            .await
    }

    pub async fn poll_idle_tick_once(&self) -> VibexResult<usize> {
        self.service.poll_idle_tick().await
    }

    #[cfg(test)]
    pub(crate) fn is_turn_poller_active(
        &self,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> bool {
        self.service
            .active_turn_pollers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&(account_id.clone(), remote_conversation_id.to_string()))
    }

    #[cfg(test)]
    pub(crate) fn is_title_refresh_active(
        &self,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> bool {
        self.service
            .active_title_refreshes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&(account_id.clone(), remote_conversation_id.to_string()))
    }
}

impl CloudAssistantService {
    fn open(&self) -> VibexResult<PooledDbConnection> {
        self.db_pool.open()
    }

    fn emit(&self, event: BotEvent) {
        let cb = self
            .callbacks
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|c| Arc::clone(&c.emit_bot_event));
        if let Some(emit) = cb {
            emit(event);
        }
    }

    fn wake_bot_info_only(&self, bot_id: BotId, session_id: VibexSessionId, prompt: String) {
        let cb = self
            .callbacks
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|c| Arc::clone(&c.wake_bot_info_only));
        if let Some(wake) = cb {
            wake(bot_id, session_id, prompt);
        }
    }

    fn deliver_room_handoff(
        &self,
        room_id: String,
        handoff: CloudAssistantHandoffRecord,
        full_reply_text: Option<String>,
    ) {
        let cb = self
            .callbacks
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|c| Arc::clone(&c.deliver_room_handoff));
        if let Some(deliver) = cb {
            deliver(room_id, handoff, full_reply_text);
        }
    }

    fn get_connector(
        &self,
        connector_id: &CloudAssistantConnectorId,
    ) -> VibexResult<Arc<dyn CloudAssistantConnector>> {
        self.connectors
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(connector_id)
            .cloned()
            .ok_or_else(|| {
                VibexError::capability(
                    "cloud_assistant_connector_not_found",
                    format!("Cloud Assistant connector '{connector_id}' is not registered"),
                )
            })
    }

    fn list_connectors(&self) -> Vec<CloudAssistantConnectorSummary> {
        let mut out: Vec<CloudAssistantConnectorSummary> = self
            .connectors
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .map(|c| c.summary())
            .collect();
        out.sort_by(|a, b| {
            b.is_builtin
                .cmp(&a.is_builtin)
                .then_with(|| a.display_name.cmp(&b.display_name))
                .then_with(|| a.connector_id.cmp(&b.connector_id))
        });
        out
    }

    fn sync_plugin_connectors(&self) -> VibexResult<PluginConnectorSyncReport> {
        let plugin_svc =
            PluginConfigService::with_pool(self.home_dir.clone(), self.db_pool.clone());
        let installed = plugin_svc.list_installed_plugins()?;
        let vibex_use_weak = self
            .vibex_use
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .unwrap_or_default();

        let mut advisory_reasons: HashMap<String, String> = HashMap::new();
        for adv in &installed.advisories {
            if !adv.reason.trim().is_empty() {
                advisory_reasons
                    .entry(adv.plugin_id.as_str().to_string())
                    .or_insert_with(|| adv.reason.trim().to_string());
            }
        }

        let mut plugins_by_id = HashMap::with_capacity(installed.plugins.len());
        let mut next_plugin_connectors: HashMap<
            CloudAssistantConnectorId,
            Arc<dyn CloudAssistantConnector>,
        > = HashMap::new();

        for plugin in installed.plugins {
            if plugin.lifecycle_state == PluginLifecycleState::Enabled {
                for contrib in &plugin.manifest.contributes.cloud_assistants {
                    match plugin_bridge::PluginCloudAssistantBridge::new(
                        self.home_dir.clone(),
                        self.db_path.clone(),
                        &plugin,
                        contrib.clone(),
                        vibex_use_weak.clone(),
                    ) {
                        Ok(bridge) => {
                            let id = bridge.summary().connector_id;
                            next_plugin_connectors.insert(id, Arc::new(bridge));
                        }
                        Err(err) => {
                            tracing::warn!(
                                target: "vibex_cloud_assistant",
                                plugin_id = %plugin.plugin_id,
                                contribution_id = %contrib.id,
                                error_code = %err.code,
                                "Skipping invalid plugin Cloud Assistant contribution: {}",
                                err.message
                            );
                        }
                    }
                }
            }
            plugins_by_id.insert(plugin.plugin_id.as_str().to_string(), plugin);
        }

        let registered_connectors = next_plugin_connectors.len();
        {
            let mut guard = self.connectors.write().unwrap_or_else(|p| p.into_inner());
            guard.retain(|id, _| id.plugin_parts().is_none());
            guard.extend(next_plugin_connectors);
        }

        // Reconcile persisted accounts bound to plugins.
        let mut conn = self.open()?;
        let plugin_accounts = CloudAssistantRepository::list_plugin_accounts(&conn)?;
        let mut seen_plugins: HashSet<String> = HashSet::new();
        let mut changed_views: Vec<CloudAssistantAccountView> = Vec::new();
        let mut stop_polling_accounts: Vec<CloudAssistantAccountId> = Vec::new();

        for account in &plugin_accounts {
            let Some(plugin_id) = account.plugin_id.as_deref() else {
                continue;
            };
            if !seen_plugins.insert(plugin_id.to_string()) {
                continue;
            }

            match plugins_by_id.get(plugin_id) {
                Some(plugin)
                    if plugin.lifecycle_state == PluginLifecycleState::DisabledByAdvisory =>
                {
                    let reason = advisory_reasons
                        .get(plugin_id)
                        .cloned()
                        .or_else(|| plugin.last_error_message.clone())
                        .unwrap_or_else(|| {
                            "Connector plugin was disabled by a security advisory".to_string()
                        });
                    let updated = CloudAssistantRepository::transition_plugin_accounts_state(
                        &mut conn,
                        plugin_id,
                        None,
                        CloudAssistantConnectionState::DisabledByAdvisory,
                        Some(&reason),
                        None,
                    )?;
                    for rec in updated {
                        stop_polling_accounts.push(rec.account_id.clone());
                        changed_views.push(self.build_account_view(&conn, &rec));
                    }
                }
                Some(plugin) if plugin.lifecycle_state != PluginLifecycleState::Enabled => {
                    let detail = match plugin.lifecycle_state {
                        PluginLifecycleState::Disabled => {
                            "Connector plugin is disabled".to_string()
                        }
                        PluginLifecycleState::PendingApproval => {
                            "Connector plugin is awaiting permission approval".to_string()
                        }
                        PluginLifecycleState::Incompatible | PluginLifecycleState::Error => plugin
                            .last_error_message
                            .clone()
                            .unwrap_or_else(|| "Connector plugin is unavailable".to_string()),
                        PluginLifecycleState::Enabled
                        | PluginLifecycleState::DisabledByAdvisory => unreachable!(),
                    };
                    let updated = CloudAssistantRepository::transition_plugin_accounts_state(
                        &mut conn,
                        plugin_id,
                        Some(&[
                            CloudAssistantConnectionState::Ready,
                            CloudAssistantConnectionState::Unreachable,
                        ]),
                        CloudAssistantConnectionState::Paused,
                        Some(&detail),
                        None,
                    )?;
                    for rec in updated {
                        stop_polling_accounts.push(rec.account_id.clone());
                        changed_views.push(self.build_account_view(&conn, &rec));
                    }
                }
                Some(plugin) => {
                    // Plugin is Enabled: restore accounts that were suspended by
                    // plugin disable / advisory (preserving user-initiated pause),
                    // or mark SignedOut if the upgraded plugin removed the slug.
                    let accounts_for_plugin =
                        CloudAssistantRepository::list_accounts_by_plugin(&conn, plugin_id)?;
                    let valid_ids: HashSet<CloudAssistantConnectorId> = plugin
                        .manifest
                        .contributes
                        .cloud_assistants
                        .iter()
                        .filter_map(|c| c.connector_id(&plugin.plugin_id).ok())
                        .collect();
                    let now = unix_timestamp_ms();
                    for mut rec in accounts_for_plugin {
                        if !valid_ids.contains(&rec.connector_id) {
                            if rec.connection_state != CloudAssistantConnectionState::SignedOut {
                                rec.connection_state = CloudAssistantConnectionState::SignedOut;
                                rec.state_detail = Some(
                                    "Connector was removed in the updated plugin version"
                                        .to_string(),
                                );
                                rec.plugin_version = Some(plugin.installed_version.clone());
                                rec.updated_at_ms = now;
                                CloudAssistantRepository::update_account(&mut conn, &rec)?;
                                stop_polling_accounts.push(rec.account_id.clone());
                                changed_views.push(self.build_account_view(&conn, &rec));
                            }
                            continue;
                        }

                        let user_paused =
                            BotRepository::get(&conn, &rec.bot_id)?.is_some_and(|bot| bot.paused);
                        let should_restore = match rec.connection_state {
                            CloudAssistantConnectionState::DisabledByAdvisory => true,
                            CloudAssistantConnectionState::Paused => !user_paused,
                            _ => false,
                        };
                        let version_stale = rec.plugin_version.as_deref()
                            != Some(plugin.installed_version.as_str());

                        if should_restore || version_stale {
                            if should_restore {
                                rec.connection_state = CloudAssistantConnectionState::Ready;
                                rec.state_detail = None;
                            }
                            rec.plugin_version = Some(plugin.installed_version.clone());
                            rec.updated_at_ms = now;
                            CloudAssistantRepository::update_account(&mut conn, &rec)?;
                            changed_views.push(self.build_account_view(&conn, &rec));
                        }
                    }
                }
                None => {
                    // Plugin was uninstalled: mark accounts SignedOut while keeping
                    // mirrored conversations readable in Bot Space.
                    let updated = CloudAssistantRepository::transition_plugin_accounts_state(
                        &mut conn,
                        plugin_id,
                        None,
                        CloudAssistantConnectionState::SignedOut,
                        Some("Connector plugin was uninstalled"),
                        None,
                    )?;
                    for rec in updated {
                        stop_polling_accounts.push(rec.account_id.clone());
                        changed_views.push(self.build_account_view(&conn, &rec));
                    }
                }
            }
        }
        drop(conn);

        if !stop_polling_accounts.is_empty() {
            let stop_set: HashSet<CloudAssistantAccountId> =
                stop_polling_accounts.into_iter().collect();
            self.active_turn_pollers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(acc, _)| !stop_set.contains(acc));
            self.active_title_refreshes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(acc, _)| !stop_set.contains(acc));
            self.backoff
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|acc, _| !stop_set.contains(acc));
            self.last_conv_list_at_ms
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|acc, _| !stop_set.contains(acc));
            self.account_mirror_locks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|acc, _| !stop_set.contains(acc));
            self.conversation_sync_locks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(acc, _), _| !stop_set.contains(acc));
        }

        let transitioned_accounts = changed_views.len();
        for view in changed_views {
            self.emit(BotEvent::CloudAssistantAccountUpdated {
                account: Box::new(view),
            });
        }

        Ok(PluginConnectorSyncReport {
            registered_connectors,
            transitioned_accounts,
        })
    }

    fn resolve_plugin_version_for_connector(&self, plugin_id: Option<&str>) -> Option<String> {
        let raw_id = plugin_id?;
        let parsed = PluginId::parse(raw_id).ok()?;
        PluginConfigService::with_pool(self.home_dir.clone(), self.db_pool.clone())
            .get_plugin_detail(&parsed)
            .ok()
            .map(|detail| detail.plugin.installed_version)
    }

    fn build_account_view(
        &self,
        conn: &rusqlite::Connection,
        record: &CloudAssistantAccountRecord,
    ) -> CloudAssistantAccountView {
        let summary = self
            .connectors
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(&record.connector_id)
            .map(|c| c.summary());
        let active_handoff_count =
            CloudAssistantRepository::count_active_handoffs_for_account(conn, &record.account_id)
                .unwrap_or(0);
        let pending_approval_count =
            CloudAssistantRepository::count_pending_approvals_for_account(conn, &record.account_id)
                .unwrap_or(0);
        CloudAssistantAccountView {
            account_id: record.account_id.clone(),
            connector_id: record.connector_id.clone(),
            connector_display_name: summary
                .as_ref()
                .map(|s| s.display_name.clone())
                .unwrap_or_else(|| record.connector_id.to_string()),
            plugin_id: record.plugin_id.clone(),
            plugin_version: record.plugin_version.clone(),
            bot_id: record.bot_id.clone(),
            remote_account_id: record.remote_account_id.clone(),
            display_name: record.display_name.clone(),
            account_email: record.account_email.clone(),
            accent_color: record.accent_color.clone(),
            connection_state: record.connection_state,
            state_detail: record.state_detail.clone(),
            receive_proactive: record.receive_proactive,
            last_synced_at_ms: record.last_synced_at_ms,
            capabilities: summary.as_ref().map(|s| s.capabilities).unwrap_or_default(),
            service_home_url: summary.and_then(|s| s.service_home_url),
            active_handoff_count,
            pending_approval_count,
            created_at_ms: record.created_at_ms,
            updated_at_ms: record.updated_at_ms,
        }
    }

    fn list_accounts(&self) -> VibexResult<Vec<CloudAssistantAccountView>> {
        let conn = self.open()?;
        let accounts = CloudAssistantRepository::list_accounts(&conn)?;
        Ok(accounts
            .iter()
            .map(|acc| self.build_account_view(&conn, acc))
            .collect())
    }

    fn store_secret(&self, secret_ref: &str, secret: &str) -> VibexResult<()> {
        #[cfg(test)]
        {
            self.test_secrets
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(secret_ref.to_string(), secret.to_string());
            Ok(())
        }
        #[cfg(not(test))]
        {
            store_cloud_assistant_secret(secret_ref, secret).map_err(|err| {
                VibexError::storage(
                    "cloud_assistant_secret_store_failed",
                    format!("failed to save Cloud Assistant credential: {err}"),
                )
            })
        }
    }

    fn resolve_secret(&self, secret_ref: &str) -> VibexResult<Option<String>> {
        #[cfg(test)]
        {
            Ok(self
                .test_secrets
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(secret_ref)
                .cloned())
        }
        #[cfg(not(test))]
        {
            resolve_cloud_assistant_secret(secret_ref).map_err(|err| {
                VibexError::storage(
                    "cloud_assistant_secret_read_failed",
                    format!("failed to read saved Cloud Assistant credential: {err}"),
                )
            })
        }
    }

    fn delete_secret(&self, secret_ref: &str) {
        #[cfg(test)]
        {
            self.test_secrets
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(secret_ref);
        }
        #[cfg(not(test))]
        {
            let _ = delete_cloud_assistant_secret(secret_ref);
        }
    }

    fn load_connector_context(
        &self,
        account: &CloudAssistantAccountRecord,
    ) -> VibexResult<CloudConnectorContext> {
        let secret = match account.secret_ref.as_deref() {
            Some(secret_ref) => self.resolve_secret(secret_ref)?,
            None => None,
        };
        Ok(CloudConnectorContext {
            account_id: account.account_id.clone(),
            api_key: secret,
            meta_json: account.connector_meta_json.clone(),
        })
    }

    fn allocate_unique_slug(&self, conn: &rusqlite::Connection, name: &str) -> VibexResult<String> {
        let base: String = name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let base = if base.is_empty() {
            "cloud-assistant".to_string()
        } else {
            base
        };
        let existing: HashSet<String> = BotRepository::list(conn, true)?
            .into_iter()
            .map(|b| b.slug)
            .collect();
        if !existing.contains(&base) {
            return Ok(base);
        }
        for idx in 2..1000 {
            let candidate = format!("{base}-{idx}");
            if !existing.contains(&candidate) {
                return Ok(candidate);
            }
        }
        Ok(format!(
            "{base}-{}",
            CloudAssistantAccountId::new().as_str()
        ))
    }

    fn account_mirror_lock(
        &self,
        account_id: &CloudAssistantAccountId,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .account_mirror_locks
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .entry(account_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn conversation_sync_lock(
        &self,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .conversation_sync_locks
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .entry((account_id.clone(), remote_conversation_id.to_string()))
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn create_cloud_mirror_session(
        &self,
        conn: &mut rusqlite::Connection,
        bot: &BotRecord,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        title: &str,
        is_primary: bool,
        remote_updated_at_ms: Option<i64>,
    ) -> VibexResult<(AgentSession, CloudAssistantConversationRecord, bool)> {
        let now = unix_timestamp_ms();
        let activity_ts = remote_updated_at_ms.filter(|&ts| ts > 0).unwrap_or(now);
        let (project, workspace) = WorkspaceRepository::get(conn, &bot.home_workspace_id)?
            .ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_workspace_missing",
                    "cloud assistant home workspace not found",
                )
            })?;
        let session_id = VibexSessionId::new();
        let clean_title = vibex_core::normalize_agent_session_title(title).unwrap_or_else(|| {
            if is_primary {
                bot.name.clone()
            } else {
                remote_conversation_id.to_string()
            }
        });
        let session = AgentSession {
            id: session_id.clone(),
            title: clean_title.clone(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse(CLOUD_ASSISTANT_AGENT_ID)?,
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: activity_ts,
            updated_at_ms: activity_ts,
            last_message_at_ms: activity_ts,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: SessionToolSettings::default(),
            transport: Default::default(),
            terminal: None,
        };
        let bot_link = BotSessionLink {
            bot_id: bot.id.clone(),
            session_id: session_id.clone(),
            kind: BotSessionKind::CloudMirror,
            external_ref: Some(remote_conversation_id.to_string()),
            is_home: is_primary,
            created_at_ms: activity_ts,
        };
        let conv = CloudAssistantConversationRecord {
            account_id: account_id.clone(),
            remote_conversation_id: remote_conversation_id.to_string(),
            session_id,
            title: clean_title,
            is_primary,
            initial_imported: false,
            asking_in_flight: false,
            active_handoff_id: None,
            remote_cursor: None,
            last_used_at_ms: activity_ts,
            last_polled_at_ms: None,
            archived: false,
            created_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::ensure_cloud_mirror_session(conn, &session, &bot_link, &conv)
    }

    fn persist_conversation_title_if_changed(
        &self,
        conn: &mut rusqlite::Connection,
        bot: &BotRecord,
        conv: &mut CloudAssistantConversationRecord,
        session: &mut AgentSession,
        candidate_title: &str,
        remote_updated_at_ms: Option<i64>,
    ) -> VibexResult<bool> {
        let effective_current = if !session.title.trim().is_empty() {
            session.title.as_str()
        } else {
            conv.title.as_str()
        };
        let desired = resolve_updated_cloud_conversation_title(
            effective_current,
            candidate_title,
            &conv.remote_conversation_id,
            &bot.name,
            conv.is_primary,
        );
        let next_title = match desired {
            Some(title) => title,
            None => {
                // Keep conv.title aligned if session already holds a valid title that differs.
                if let Some(norm_sess) = vibex_core::normalize_agent_session_title(&session.title)
                    && conv.title.trim() != norm_sess
                {
                    let _ = CloudAssistantRepository::update_conversation_metadata(
                        conn,
                        &conv.account_id,
                        &conv.remote_conversation_id,
                        Some(&norm_sess),
                        None,
                        None,
                    )?;
                    conv.title = norm_sess;
                }
                return Ok(false);
            }
        };

        let mut changed = CloudAssistantRepository::update_conversation_metadata(
            conn,
            &conv.account_id,
            &conv.remote_conversation_id,
            Some(&next_title),
            None,
            None,
        )?;
        let is_archived = conv.archived || session.archived_at_ms.is_some();
        let mut min_updated = conv
            .last_used_at_ms
            .max(session.updated_at_ms)
            .max(session.last_message_at_ms);
        if !is_archived && let Some(remote_ts) = remote_updated_at_ms.filter(|&ts| ts > 0) {
            min_updated = min_updated.max(remote_ts);
        }
        if let Some(updated_session) = SessionRepository::sync_cloud_mirror_title(
            conn,
            &conv.session_id,
            &next_title,
            min_updated,
        )? {
            *session = updated_session;
            changed = true;
        }
        conv.title = next_title;
        Ok(changed)
    }

    fn conversation_needs_title_refresh(
        &self,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> bool {
        let Ok(conn) = self.open() else {
            return false;
        };
        let Ok(Some(account)) = CloudAssistantRepository::get_account(&conn, account_id) else {
            return false;
        };
        let Ok(Some(bot)) = BotRepository::get(&conn, &account.bot_id) else {
            return false;
        };
        let Ok(Some(conv)) =
            CloudAssistantRepository::get_conversation(&conn, account_id, remote_conversation_id)
        else {
            return false;
        };
        // Primary conversations intentionally keep `"Main"` / `bot.name`, and archived
        // conversations should not trigger background title-refresh retries.
        if conv.is_primary || conv.archived {
            return false;
        }
        let session = SessionRepository::get(&conn, &conv.session_id)
            .ok()
            .flatten();
        if session.as_ref().is_some_and(|s| s.archived_at_ms.is_some()) {
            return false;
        }
        let session_title = session.map(|s| s.title).unwrap_or_default();
        let current = if !session_title.trim().is_empty() {
            session_title.as_str()
        } else {
            conv.title.as_str()
        };
        is_placeholder_cloud_conversation_title(
            current,
            &conv.remote_conversation_id,
            &bot.name,
            conv.is_primary,
        )
    }

    async fn connect_account(
        self: &Arc<Self>,
        request: CloudAssistantConnectRequest,
    ) -> VibexResult<CloudAssistantConnectResult> {
        let connector = self.get_connector(&request.connector_id)?;
        let summary = connector.summary();
        let requires_api_key = summary.auth_kind == CloudAssistantAuthKind::ApiKey;
        let api_key = request
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        if requires_api_key && api_key.is_none() {
            return Err(VibexError::validation(
                "cloud_assistant_api_key_required",
                format!("Please enter your {} API key", summary.display_name),
            ));
        }
        if matches!(
            summary.auth_kind,
            CloudAssistantAuthKind::OAuthPkce | CloudAssistantAuthKind::OAuthDevice
        ) && !summary.oauth_connected
        {
            return Err(VibexError::permission(
                "cloud_assistant_oauth_required",
                format!(
                    "Please sign in with {} in your browser before connecting",
                    summary.display_name
                ),
            ));
        }
        let validated_silhouette = match request.custom_silhouette {
            Some(spec) => Some(
                vibex_core::bot::silhouette::validate_silhouette(&spec)
                    .map_err(|issues| {
                        VibexError::validation(
                            "invalid_bot_silhouette",
                            issues
                                .into_iter()
                                .next()
                                .unwrap_or_else(|| "Invalid custom 3D Bot silhouette".to_string()),
                        )
                    })?
                    .spec,
            ),
            None => None,
        };
        let plugin_id = summary.plugin_id.clone();
        let plugin_version = self.resolve_plugin_version_for_connector(plugin_id.as_deref());

        let probe_id = CloudAssistantAccountId::new();
        let verify_ctx = CloudConnectorContext {
            account_id: probe_id.clone(),
            api_key: api_key.clone(),
            meta_json: "{}".to_string(),
        };
        let remote_info = connector
            .verify_account(&verify_ctx)
            .await
            .map_err(CloudConnectorError::into_vibex_error)?;

        // Duplicate account reconnect path.
        let existing = {
            let conn = self.open()?;
            CloudAssistantRepository::find_account_by_remote(
                &conn,
                &request.connector_id,
                &remote_info.remote_account_id,
            )?
        };
        if let Some(mut account) = existing {
            if let Some(ref key) = api_key {
                let secret_ref = account
                    .secret_ref
                    .clone()
                    .unwrap_or_else(|| account.account_id.as_str().to_string());
                self.store_secret(&secret_ref, key)?;
                account.secret_ref = Some(secret_ref);
            }
            account.plugin_id = plugin_id;
            account.plugin_version = plugin_version;
            account.connection_state = CloudAssistantConnectionState::Ready;
            account.state_detail = None;
            if let Some(name) = request
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                account.display_name = Some(name.to_string());
            }
            if let Some(color) = request
                .accent_color
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                account.accent_color = Some(color.to_string());
            }
            if remote_info.email.is_some() {
                account.account_email = remote_info.email;
            }
            account.updated_at_ms = unix_timestamp_ms();

            let (view, bot) = {
                let mut conn = self.open()?;
                CloudAssistantRepository::update_account(&mut conn, &account)?;
                let mut bot = BotRepository::get(&conn, &account.bot_id)?.ok_or_else(|| {
                    VibexError::storage("bot_not_found", "linked Cloud Assistant Bot not found")
                })?;
                let mut bot_changed = false;
                if let Some(ref name) = account.display_name
                    && bot.name != *name
                {
                    bot.name = name.clone();
                    bot_changed = true;
                }
                if let Some(color) = request
                    .accent_color
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let parsed = parse_avatar_color(Some(color));
                    if bot.avatar.tile_color != parsed {
                        bot.avatar.tile_color = parsed;
                        bot.avatar.revision = bot.avatar.revision.saturating_add(1);
                        bot_changed = true;
                    }
                }
                if let Some(spec) = validated_silhouette {
                    let next_kind = BotAvatarKind::Silhouette { spec };
                    if bot.avatar.kind != next_kind {
                        bot.avatar.kind = next_kind;
                        bot.avatar.revision = bot.avatar.revision.saturating_add(1);
                        bot_changed = true;
                    }
                }
                if bot_changed {
                    bot.updated_at_ms = account.updated_at_ms;
                    BotRepository::update(&conn, &bot)?;
                }
                let view = self.build_account_view(&conn, &account);
                (view, bot)
            };
            self.reset_backoff(&account.account_id);
            self.emit(BotEvent::BotUpdated { bot: bot.clone() });
            self.emit(BotEvent::CloudAssistantAccountUpdated {
                account: Box::new(view.clone()),
            });
            self.spawn_initial_sync(account.account_id.clone());
            return Ok(CloudAssistantConnectResult {
                account: view,
                bot,
                duplicate_reconnected: true,
            });
        }

        // New Cloud Assistant account + dedicated Bot Space entry.
        let now = unix_timestamp_ms();
        let account_id = probe_id;
        let stored_secret_ref = if let Some(ref key) = api_key {
            let secret_ref = account_id.as_str().to_string();
            self.store_secret(&secret_ref, key)?;
            Some(secret_ref)
        } else {
            None
        };

        let display_name = request
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| remote_info.display_name.clone())
            .unwrap_or_else(|| summary.display_name.clone());
        let accent_color = request
            .accent_color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let tile_color = parse_avatar_color(accent_color.as_deref());
        let avatar_kind = match validated_silhouette {
            Some(spec) => BotAvatarKind::Silhouette { spec },
            None => BotAvatarKind::default(),
        };

        let (view, bot) = {
            let mut conn = self.open()?;
            let slug = self.allocate_unique_slug(&conn, &display_name)?;
            let paths = self.home_fs.ensure_bot_layout(&slug, &display_name, "")?;
            let (_project, home_workspace) = WorkspaceRepository::ensure(
                &conn,
                &paths.home_dir,
                WorkspaceMode::CurrentCheckout,
            )?;

            let bot_id = BotId::new();
            let mut bot = BotRecord {
                id: bot_id.clone(),
                slug,
                name: display_name.clone(),
                description: format!("Connected {} Cloud Assistant", summary.display_name),
                backing_kind: BotBackingKind::CloudAssistant,
                cloud_assistant_account_id: Some(account_id.clone()),
                template_id: None,
                avatar: BotAvatar {
                    kind: avatar_kind,
                    tile_color,
                    outfit: None,
                    revision: 1,
                },
                reply_style: BotReplyStyle::Concise,
                soul: String::new(),
                soul_sha256: sha256_hex(b""),
                paused: false,
                first_look_completed: true,
                default_runtime: None,
                autonomy_preset: BotAutonomyPreset::Cautious,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: SessionToolSettings::default(),
                execution_policy: BotExecutionPolicy::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: home_workspace.id,
                home_session_id: None,
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                peer_link_preset: BotPeerLinkPreset::Off,
                created_at_ms: now,
                updated_at_ms: now,
                archived_at_ms: None,
            };
            BotRepository::insert(&conn, &bot)?;

            let account = CloudAssistantAccountRecord {
                account_id: account_id.clone(),
                connector_id: request.connector_id,
                plugin_id,
                plugin_version,
                bot_id: bot.id.clone(),
                remote_account_id: remote_info.remote_account_id,
                display_name: Some(display_name.clone()),
                account_email: remote_info.email,
                accent_color,
                secret_ref: stored_secret_ref.clone(),
                connection_state: CloudAssistantConnectionState::Ready,
                state_detail: None,
                receive_proactive: true,
                last_synced_at_ms: None,
                connector_meta_json: "{}".to_string(),
                created_at_ms: now,
                updated_at_ms: now,
            };
            if let Err(err) = CloudAssistantRepository::insert_account(&mut conn, &account) {
                if let Some(ref secret_ref) = stored_secret_ref {
                    self.delete_secret(secret_ref);
                }
                let _ = BotRepository::delete(&conn, &bot.id);
                return Err(err);
            }

            let (primary_session, _conv, _) = self.create_cloud_mirror_session(
                &mut conn,
                &bot,
                &account_id,
                CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
                &display_name,
                true,
                None,
            )?;
            BotRepository::set_home_session(&conn, &bot.id, Some(&primary_session.id))?;
            bot.home_session_id = Some(primary_session.id);

            let view = self.build_account_view(&conn, &account);
            (view, bot)
        };

        self.emit(BotEvent::BotCreated { bot: bot.clone() });
        self.emit(BotEvent::CloudAssistantAccountUpdated {
            account: Box::new(view.clone()),
        });
        self.spawn_initial_sync(account_id);
        Ok(CloudAssistantConnectResult {
            account: view,
            bot,
            duplicate_reconnected: false,
        })
    }

    fn spawn_initial_sync(self: &Arc<Self>, account_id: CloudAssistantAccountId) {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let svc = Arc::clone(self);
            rt.spawn(async move {
                let _ = svc.list_conversations(&account_id).await;
                let _ = svc
                    .sync_conversation(&account_id, CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID, false)
                    .await;
            });
        }
    }

    async fn reconnect_account(
        self: &Arc<Self>,
        request: CloudAssistantReconnectRequest,
    ) -> VibexResult<CloudAssistantAccountView> {
        let mut account = {
            let conn = self.open()?;
            CloudAssistantRepository::get_account(&conn, &request.account_id)?.ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_account_not_found",
                    "Cloud Assistant account not found",
                )
            })?
        };
        let connector = self.get_connector(&account.connector_id)?;
        let summary = connector.summary();
        let requires_api_key = summary.auth_kind == CloudAssistantAuthKind::ApiKey;
        let api_key = request
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        if requires_api_key && api_key.is_none() {
            return Err(VibexError::validation(
                "cloud_assistant_api_key_required",
                "Please enter an API key to reconnect",
            ));
        }

        let verify_ctx = CloudConnectorContext {
            account_id: account.account_id.clone(),
            api_key: api_key.clone(),
            meta_json: account.connector_meta_json.clone(),
        };
        let info = connector
            .verify_account(&verify_ctx)
            .await
            .map_err(CloudConnectorError::into_vibex_error)?;

        if info.remote_account_id != account.remote_account_id {
            return Err(VibexError::conflict(
                "cloud_assistant_account_mismatch",
                "This credential belongs to a different remote account. Connect it as a new Cloud Assistant instead.",
            ));
        }

        if let Some(ref key) = api_key {
            let secret_ref = account
                .secret_ref
                .clone()
                .unwrap_or_else(|| account.account_id.as_str().to_string());
            self.store_secret(&secret_ref, key)?;
            account.secret_ref = Some(secret_ref);
        }
        if let Some(version) =
            self.resolve_plugin_version_for_connector(account.plugin_id.as_deref())
        {
            account.plugin_version = Some(version);
        }
        account.connection_state = CloudAssistantConnectionState::Ready;
        account.state_detail = None;
        if info.email.is_some() {
            account.account_email = info.email;
        }
        account.updated_at_ms = unix_timestamp_ms();

        let view = {
            let mut conn = self.open()?;
            CloudAssistantRepository::update_account(&mut conn, &account)?;
            self.build_account_view(&conn, &account)
        };
        self.reset_backoff(&account.account_id);
        self.emit(BotEvent::CloudAssistantAccountUpdated {
            account: Box::new(view.clone()),
        });
        self.spawn_initial_sync(account.account_id);
        Ok(view)
    }

    async fn disconnect_account(&self, account_id: &CloudAssistantAccountId) -> VibexResult<bool> {
        let account = {
            let conn = self.open()?;
            CloudAssistantRepository::get_account(&conn, account_id)?
        };
        let Some(account) = account else {
            return Ok(false);
        };

        // Best-effort cancel any in-flight handoffs before deleting the account.
        let active_handoffs = {
            let conn = self.open()?;
            CloudAssistantRepository::list_handoffs(&conn, Some(&account.bot_id), true)?
        };
        for handoff in active_handoffs {
            let _ = self
                .redeem_handoff_and_notify(
                    &handoff.handoff_id,
                    CloudAssistantHandoffPhase::Canceled,
                    None,
                    None,
                    Some("cloud_assistant_disconnected"),
                    Some("Cloud Assistant account was disconnected by owner"),
                    None,
                )
                .await;
        }

        if let Some(secret_ref) = account.secret_ref.as_deref() {
            self.delete_secret(secret_ref);
        }
        self.backoff
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account_id);
        self.last_conv_list_at_ms
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account_id);
        self.active_turn_pollers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|(acc, _)| acc != account_id);
        self.active_title_refreshes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|(acc, _)| acc != account_id);
        self.account_mirror_locks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account_id);
        self.conversation_sync_locks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|(acc, _), _| acc != account_id);

        let removed_sessions = {
            let mut conn = self.open()?;
            let bot = BotRepository::get(&conn, &account.bot_id)?;
            let home_project_id = bot.as_ref().and_then(|b| {
                WorkspaceRepository::get(&conn, &b.home_workspace_id)
                    .ok()
                    .flatten()
                    .and_then(|(project, ws)| {
                        self.home_fs
                            .is_bot_home_dir(std::path::Path::new(&ws.root_path))
                            .then_some(project.id)
                    })
            });
            // Deleting the Bot cascades cloud_assistant_accounts, conversations,
            // seen_messages, pending_echoes, approval_tickets, handoffs, and grants.
            BotRepository::delete(&conn, &account.bot_id)?;
            let mut removed = Vec::new();
            if let Some(project_id) = home_project_id
                && let Ok(sessions) = WorkspaceRepository::delete_project(&mut conn, &project_id)
            {
                removed = sessions;
            }
            if let Some(b) = bot {
                let _ = self.home_fs.remove_bot_home(&b.slug);
            }
            removed
        };
        if !removed_sessions.is_empty() {
            self.manager.announce_sessions_removed(removed_sessions);
        }

        self.emit(BotEvent::BotDeleted {
            bot_id: account.bot_id,
        });
        Ok(true)
    }

    fn cleanup_deleted_cloud_bot(&self, bot: &BotRecord) {
        if let Some(ref account_id) = bot.cloud_assistant_account_id {
            self.delete_secret(account_id.as_str());
            self.backoff
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(account_id);
            self.last_conv_list_at_ms
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(account_id);
            self.active_turn_pollers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(acc, _)| acc != account_id);
            self.active_title_refreshes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(acc, _)| acc != account_id);
            self.account_mirror_locks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(account_id);
            self.conversation_sync_locks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(acc, _), _| acc != account_id);
            let cache_dir = self
                .home_dir
                .join("cloud-assistants")
                .join(account_id.as_str())
                .join("attachments");
            let _ = std::fs::remove_dir_all(cache_dir);
        }
    }

    fn update_account(
        &self,
        request: CloudAssistantAccountUpdateRequest,
    ) -> VibexResult<CloudAssistantAccountView> {
        let mut conn = self.open()?;
        let mut account = CloudAssistantRepository::get_account(&conn, &request.account_id)?
            .ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_account_not_found",
                    "Cloud Assistant account not found",
                )
            })?;
        let mut bot = BotRepository::get(&conn, &account.bot_id)?
            .ok_or_else(|| VibexError::storage("bot_not_found", "Cloud Assistant Bot not found"))?;
        let now = unix_timestamp_ms();
        let mut bot_changed = false;

        if let Some(name) = request
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            account.display_name = Some(name.to_string());
            bot.name = name.to_string();
            bot_changed = true;
        }
        if let Some(color) = request
            .accent_color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            account.accent_color = Some(color.to_string());
            bot.avatar.tile_color = parse_avatar_color(Some(color));
            bot_changed = true;
        }
        if let Some(proactive) = request.receive_proactive {
            account.receive_proactive = proactive;
        }
        if let Some(paused) = request.paused {
            if paused {
                account.connection_state = CloudAssistantConnectionState::Paused;
                account.state_detail = None;
                bot.paused = true;
            } else {
                if account.connection_state == CloudAssistantConnectionState::Paused {
                    account.connection_state = CloudAssistantConnectionState::Ready;
                }
                bot.paused = false;
            }
            bot_changed = true;
        }
        account.updated_at_ms = now;
        CloudAssistantRepository::update_account(&mut conn, &account)?;
        if bot_changed {
            bot.updated_at_ms = now;
            BotRepository::update(&conn, &bot)?;
        }
        let view = self.build_account_view(&conn, &account);
        drop(conn);

        if bot_changed {
            self.emit(BotEvent::BotUpdated { bot });
        }
        self.emit(BotEvent::CloudAssistantAccountUpdated {
            account: Box::new(view.clone()),
        });
        Ok(view)
    }

    async fn list_conversations(
        &self,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<Vec<CloudAssistantConversationView>> {
        let account = {
            let conn = self.open()?;
            CloudAssistantRepository::get_account(&conn, account_id)?.ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_account_not_found",
                    "Cloud Assistant account not found",
                )
            })?
        };

        let remote_list_opt = if account.connection_state != CloudAssistantConnectionState::Paused
            && account.connection_state != CloudAssistantConnectionState::DisabledByAdvisory
            && let Ok(connector) = self.get_connector(&account.connector_id)
            && connector.capabilities().list_conversations
            && let Ok(ctx) = self.load_connector_context(&account)
        {
            match connector.list_conversations(&ctx).await {
                Ok(list) => {
                    let now = unix_timestamp_ms();
                    self.last_conv_list_at_ms
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(account_id.clone(), now);
                    Some(list)
                }
                Err(err) => {
                    self.record_connector_failure(&account, &err);
                    None
                }
            }
        } else {
            None
        };

        let mirror_lock = self.account_mirror_lock(account_id);
        let (out, updated_bot, announced_sessions) = {
            let _mirror_guard = mirror_lock.lock().await;
            let mut conn = self.open()?;
            let mut bot = BotRepository::get(&conn, &account.bot_id)?.ok_or_else(|| {
                VibexError::storage("bot_not_found", "Cloud Assistant Bot not found")
            })?;
            let local_all =
                CloudAssistantRepository::list_conversations_for_account(&conn, account_id, true)?;
            let mut local_by_id: HashMap<
                String,
                (CloudAssistantConversationRecord, Option<AgentSession>),
            > = HashMap::with_capacity(local_all.len());
            for conv in local_all {
                let sess = SessionRepository::get(&conn, &conv.session_id)?;
                local_by_id.insert(conv.remote_conversation_id.clone(), (conv, sess));
            }

            let mut bot_changed = false;
            let mut announced_sessions: Vec<AgentSession> = Vec::new();

            // Self-heal legacy DB state where opening a side-chat previously overwrote `bot.home_session_id`.
            if let Some((primary_conv, primary_sess)) = local_by_id
                .values()
                .find(|(c, s)| c.is_primary && s.as_ref().is_none_or(|s| s.deleted_at_ms.is_none()))
                && primary_sess.is_some()
                && bot.home_session_id.as_ref() != Some(&primary_conv.session_id)
            {
                BotRepository::set_home_session(&conn, &bot.id, Some(&primary_conv.session_id))?;
                bot.home_session_id = Some(primary_conv.session_id.clone());
                bot_changed = true;
            }

            if let Some(remote_list) = remote_list_opt {
                let mut seen_remote_ids: HashSet<String> =
                    HashSet::with_capacity(remote_list.len());
                for remote in remote_list {
                    let remote_id = remote.remote_conversation_id.trim();
                    if remote_id.is_empty() || !seen_remote_ids.insert(remote_id.to_string()) {
                        continue;
                    }

                    if let Some((conv, sess_opt)) = local_by_id.get_mut(remote_id) {
                        let Some(sess) = sess_opt.as_mut() else {
                            continue;
                        };
                        if sess.deleted_at_ms.is_some() {
                            continue;
                        }
                        let is_archived = conv.archived || sess.archived_at_ms.is_some();
                        if is_archived && !conv.archived {
                            let _ = CloudAssistantRepository::update_conversation_metadata(
                                &mut conn,
                                account_id,
                                remote_id,
                                None,
                                None,
                                Some(true),
                            )?;
                            conv.archived = true;
                        }

                        if self.persist_conversation_title_if_changed(
                            &mut conn,
                            &bot,
                            conv,
                            sess,
                            &remote.title,
                            (!is_archived).then_some(remote.updated_at_ms).flatten(),
                        )? {
                            announced_sessions.push(sess.clone());
                            bot_changed = true;
                        }

                        if !is_archived
                            && let Some(remote_ts) = remote.updated_at_ms.filter(|&ts| ts > 0)
                            && remote_ts > conv.last_used_at_ms
                        {
                            let _ = CloudAssistantRepository::update_conversation_metadata(
                                &mut conn,
                                account_id,
                                remote_id,
                                None,
                                Some(remote_ts),
                                None,
                            )?;
                            conv.last_used_at_ms = remote_ts;
                            if let Some(touched) =
                                SessionRepository::touch_updated_at_ms(&conn, &sess.id, remote_ts)?
                            {
                                *sess = touched;
                                announced_sessions.push(sess.clone());
                            }
                            bot_changed = true;
                        }
                    } else {
                        // Materialize a lightweight local mirror session (`initial_imported = false`)
                        // so remote conversations surface in the left Bot sidebar without eagerly
                        // downloading message histories.
                        let is_primary = remote_id == CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID;
                        let initial_title = if remote.title.trim().is_empty() {
                            if is_primary {
                                bot.name.as_str()
                            } else {
                                remote_id
                            }
                        } else {
                            remote.title.trim()
                        };
                        let (sess, conv, created) = self.create_cloud_mirror_session(
                            &mut conn,
                            &bot,
                            account_id,
                            remote_id,
                            initial_title,
                            is_primary,
                            remote.updated_at_ms,
                        )?;
                        if is_primary && bot.home_session_id.is_none() {
                            BotRepository::set_home_session(&conn, &bot.id, Some(&sess.id))?;
                            bot.home_session_id = Some(sess.id.clone());
                            bot_changed = true;
                        }
                        if created {
                            announced_sessions.push(sess.clone());
                            bot_changed = true;
                        }
                        local_by_id.insert(remote_id.to_string(), (conv, Some(sess)));
                    }
                }
            }

            let mut out: Vec<CloudAssistantConversationView> = local_by_id
                .into_values()
                .filter_map(|(conv, sess_opt)| {
                    let sess = sess_opt?;
                    if sess.deleted_at_ms.is_some()
                        || conv.archived
                        || sess.archived_at_ms.is_some()
                    {
                        return None;
                    }
                    let effective_title = if !sess.title.trim().is_empty() {
                        sess.title
                    } else {
                        conv.title
                    };
                    let effective_ts = conv
                        .last_used_at_ms
                        .max(sess.updated_at_ms)
                        .max(sess.last_message_at_ms);
                    Some(CloudAssistantConversationView {
                        account_id: conv.account_id,
                        remote_conversation_id: conv.remote_conversation_id,
                        title: effective_title,
                        is_primary: conv.is_primary,
                        session_id: Some(conv.session_id),
                        updated_at_ms: Some(effective_ts),
                    })
                })
                .collect();
            out.sort_by(|a, b| {
                b.is_primary
                    .cmp(&a.is_primary)
                    .then_with(|| {
                        b.updated_at_ms
                            .unwrap_or(0)
                            .cmp(&a.updated_at_ms.unwrap_or(0))
                    })
                    .then_with(|| a.remote_conversation_id.cmp(&b.remote_conversation_id))
            });
            (out, bot_changed.then_some(bot), announced_sessions)
        };

        for session in announced_sessions {
            self.manager.announce_created_session(&session);
        }
        if let Some(bot) = updated_bot {
            self.emit(BotEvent::BotUpdated { bot });
        }

        Ok(out)
    }

    async fn open_conversation(
        self: &Arc<Self>,
        request: CloudAssistantOpenConversationRequest,
    ) -> VibexResult<CloudAssistantOpenConversationResult> {
        let mirror_lock = self.account_mirror_lock(&request.account_id);
        let (account, updated_bot, announced_session, remote_id, should_sync_remote) = {
            let _mirror_guard = mirror_lock.lock().await;
            let mut conn = self.open()?;
            let account = CloudAssistantRepository::get_account(&conn, &request.account_id)?
                .ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_account_not_found",
                        "Cloud Assistant account not found",
                    )
                })?;
            let mut bot = BotRepository::get(&conn, &account.bot_id)?.ok_or_else(|| {
                VibexError::storage("bot_not_found", "Cloud Assistant Bot not found")
            })?;

            let remote_id = if let Some(ref sid) = request.session_id {
                let found = CloudAssistantRepository::get_conversation_by_session(&conn, sid)?
                    .ok_or_else(|| {
                        VibexError::storage(
                            "cloud_assistant_conversation_not_found",
                            "Cloud Assistant conversation not found for session",
                        )
                    })?;
                if found.account_id != account.account_id {
                    return Err(VibexError::validation(
                        "cloud_assistant_account_mismatch",
                        "Requested session does not belong to this Cloud Assistant account",
                    ));
                }
                found.remote_conversation_id
            } else {
                request
                    .remote_conversation_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID)
                    .to_string()
            };

            let mut bot_changed = false;
            let mut session_changed = false;

            let (mut session, conv) = match CloudAssistantRepository::get_conversation(
                &conn,
                &account.account_id,
                &remote_id,
            )? {
                Some(mut existing) => {
                    let mut sess = SessionRepository::get(&conn, &existing.session_id)?
                        .ok_or_else(|| {
                            VibexError::storage(
                                "session_not_found",
                                "mirrored Cloud Assistant session not found",
                            )
                        })?;
                    let was_archived = existing.archived || sess.archived_at_ms.is_some();
                    if was_archived && !request.preserve_archived {
                        if sess.archived_at_ms.is_some() {
                            sess = SessionRepository::unarchive(&conn, &sess.id)?;
                        }
                        if existing.archived {
                            let _ = CloudAssistantRepository::set_conversation_archived_by_session(
                                &mut conn, &sess.id, false,
                            )?;
                            existing.archived = false;
                        }
                        session_changed = true;
                        bot_changed = true;
                    } else if was_archived {
                        if sess.archived_at_ms.is_none() {
                            SessionRepository::archive(&conn, &sess.id)?;
                            if let Some(archived_sess) = SessionRepository::get(&conn, &sess.id)? {
                                sess = archived_sess;
                            }
                            session_changed = true;
                            bot_changed = true;
                        }
                        if !existing.archived {
                            let _ = CloudAssistantRepository::set_conversation_archived_by_session(
                                &mut conn, &sess.id, true,
                            )?;
                            existing.archived = true;
                        }
                    }

                    if let Some(req_title) = request.title.as_deref()
                        && self.persist_conversation_title_if_changed(
                            &mut conn,
                            &bot,
                            &mut existing,
                            &mut sess,
                            req_title,
                            None,
                        )?
                    {
                        session_changed = true;
                        bot_changed = true;
                    }
                    (sess, existing)
                }
                None => {
                    let is_primary = remote_id == CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID;
                    let title = request
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(if is_primary {
                            bot.name.as_str()
                        } else {
                            remote_id.as_str()
                        });
                    let (mut sess, mut conv, created) = self.create_cloud_mirror_session(
                        &mut conn,
                        &bot,
                        &account.account_id,
                        &remote_id,
                        title,
                        is_primary,
                        None,
                    )?;
                    if created {
                        session_changed = true;
                        bot_changed = true;
                    } else if let Some(req_title) = request.title.as_deref()
                        && self.persist_conversation_title_if_changed(
                            &mut conn, &bot, &mut conv, &mut sess, req_title, None,
                        )?
                    {
                        session_changed = true;
                        bot_changed = true;
                    }
                    (sess, conv)
                }
            };

            // Keep `bot.home_session_id` anchored to the primary conversation so opening
            // a side-chat never steals the primary Home slot or blocks archiving it.
            if (conv.is_primary || bot.home_session_id.is_none())
                && bot.home_session_id.as_ref() != Some(&session.id)
            {
                BotRepository::set_home_session(&conn, &bot.id, Some(&session.id))?;
                bot.home_session_id = Some(session.id.clone());
                bot_changed = true;
            } else if !conv.is_primary
                && bot.home_session_id.as_ref() == Some(&session.id)
                && let Some(primary) = CloudAssistantRepository::get_conversation(
                    &conn,
                    &account.account_id,
                    CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
                )?
            {
                BotRepository::set_home_session(&conn, &bot.id, Some(&primary.session_id))?;
                bot.home_session_id = Some(primary.session_id);
                bot_changed = true;
            }

            if !conv.archived && session.archived_at_ms.is_none() && !request.preserve_archived {
                let now = unix_timestamp_ms();
                CloudAssistantRepository::update_conversation_sync_flags(
                    &mut conn,
                    &account.account_id,
                    &remote_id,
                    None,
                    None,
                    None,
                    Some(conv.last_used_at_ms.max(now)),
                    None,
                )?;
            }

            // Re-sync `conv.title` if `session.title` is empty while `conv.title` has content.
            if session.title.trim().is_empty()
                && !conv.title.trim().is_empty()
                && let Some(updated) = SessionRepository::sync_cloud_mirror_title(
                    &conn,
                    &session.id,
                    &conv.title,
                    conv.last_used_at_ms
                        .max(session.updated_at_ms)
                        .max(session.last_message_at_ms),
                )?
            {
                session = updated;
                session_changed = true;
            }

            let now = unix_timestamp_ms();
            let is_archived = conv.archived || session.archived_at_ms.is_some();
            let should_sync_remote = if !conv.initial_imported {
                true
            } else if is_archived && request.preserve_archived {
                false
            } else if conv.asking_in_flight || conv.active_handoff_id.is_some() {
                true
            } else {
                conv.last_polled_at_ms.is_none_or(|ts| {
                    now.saturating_sub(ts) >= OPEN_CONVERSATION_FRESH_SYNC_WINDOW_MS
                })
            };

            (
                account,
                bot_changed.then_some(bot),
                session_changed.then_some(session),
                remote_id,
                should_sync_remote,
            )
        };

        if let Some(session) = announced_session {
            self.manager.announce_created_session(&session);
        }
        if let Some(bot) = updated_bot {
            self.emit(BotEvent::BotUpdated { bot });
        }
        if should_sync_remote {
            let _ = self
                .sync_conversation(&account.account_id, &remote_id, false)
                .await;
        }

        let (conv, session) = {
            let conn = self.open()?;
            let conv =
                CloudAssistantRepository::get_conversation(&conn, &account.account_id, &remote_id)?
                    .ok_or_else(|| {
                        VibexError::storage(
                            "cloud_assistant_conversation_not_found",
                            "Cloud Assistant conversation not found after sync",
                        )
                    })?;
            let session = SessionRepository::get(&conn, &conv.session_id)?.ok_or_else(|| {
                VibexError::storage(
                    "session_not_found",
                    "mirrored Cloud Assistant session not found after sync",
                )
            })?;
            (conv, session)
        };

        Ok(CloudAssistantOpenConversationResult {
            conversation: CloudAssistantConversationView {
                account_id: conv.account_id,
                remote_conversation_id: conv.remote_conversation_id,
                title: if !session.title.trim().is_empty() {
                    session.title.clone()
                } else {
                    conv.title
                },
                is_primary: conv.is_primary,
                session_id: Some(session.id.clone()),
                updated_at_ms: Some(conv.last_used_at_ms.max(session.updated_at_ms)),
            },
            session,
        })
    }

    async fn retry_sync(
        self: &Arc<Self>,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<CloudAssistantAccountView> {
        self.reset_backoff(account_id);
        let _ = self.list_conversations(account_id).await;
        let convs = {
            let conn = self.open()?;
            let _ = CloudAssistantRepository::get_account(&conn, account_id)?.ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_account_not_found",
                    "Cloud Assistant account not found",
                )
            })?;
            CloudAssistantRepository::list_conversations_for_account(&conn, account_id, false)?
                .into_iter()
                .filter(|c| {
                    c.is_primary
                        || c.initial_imported
                        || c.asking_in_flight
                        || c.active_handoff_id.is_some()
                })
                .collect::<Vec<_>>()
        };
        if convs.is_empty() {
            let _ = self
                .sync_conversation(account_id, CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID, false)
                .await;
        } else {
            for conv in convs.into_iter().take(IDLE_WATCH_MAX_CONVERSATIONS) {
                let _ = self
                    .sync_conversation(account_id, &conv.remote_conversation_id, false)
                    .await;
            }
        }
        let conn = self.open()?;
        let updated =
            CloudAssistantRepository::get_account(&conn, account_id)?.ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_account_not_found",
                    "Cloud Assistant account not found",
                )
            })?;
        Ok(self.build_account_view(&conn, &updated))
    }

    async fn cancel_turn(
        &self,
        account_id: &CloudAssistantAccountId,
        session_id: Option<&VibexSessionId>,
    ) -> VibexResult<()> {
        let (account, conv) = {
            let conn = self.open()?;
            let account =
                CloudAssistantRepository::get_account(&conn, account_id)?.ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_account_not_found",
                        "Cloud Assistant account not found",
                    )
                })?;
            let conv = match session_id {
                Some(sid) => CloudAssistantRepository::get_conversation_by_session(&conn, sid)?,
                None => CloudAssistantRepository::get_conversation(
                    &conn,
                    account_id,
                    CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
                )?,
            }
            .ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_conversation_not_found",
                    "Cloud Assistant conversation not found",
                )
            })?;
            (account, conv)
        };
        let connector = self.get_connector(&account.connector_id)?;
        if !connector.capabilities().cancel_turn {
            return Err(VibexError::capability(
                "cloud_assistant_unsupported",
                "This Cloud Assistant does not support canceling an in-flight turn",
            ));
        }
        let ctx = self.load_connector_context(&account)?;
        connector
            .cancel_turn(&ctx, &conv.remote_conversation_id)
            .await
            .map_err(|err| {
                self.record_connector_failure(&account, &err);
                err.into_vibex_error()
            })?;
        let mut conn = self.open()?;
        CloudAssistantRepository::update_conversation_sync_flags(
            &mut conn,
            account_id,
            &conv.remote_conversation_id,
            None,
            Some(false),
            None,
            None,
            None,
        )?;
        drop(conn);
        self.set_mirror_session_state(&account.bot_id, &conv.session_id, AgentSessionState::Idle);
        Ok(())
    }

    async fn send_direct_message(
        self: &Arc<Self>,
        bot_id: &BotId,
        session_id: Option<VibexSessionId>,
        text: String,
        attachments: Vec<MessageAttachment>,
    ) -> VibexResult<Vec<TimelineItem>> {
        let trimmed = text.trim();
        if trimmed.is_empty() && attachments.is_empty() {
            return Err(VibexError::validation(
                "cloud_assistant_empty_message",
                "Cannot send an empty message to a Cloud Assistant",
            ));
        }

        let (account, conv) = {
            let mut conn = self.open()?;
            let account = CloudAssistantRepository::get_account_by_bot_id(&conn, bot_id)?
                .ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_account_not_found",
                        "Cloud Assistant account not found for Bot",
                    )
                })?;
            if !account.connection_state.accepts_dispatch() {
                return Err(VibexError::conflict(
                    match account.connection_state {
                        CloudAssistantConnectionState::SignedOut => "cloud_assistant_signed_out",
                        CloudAssistantConnectionState::Paused => "cloud_assistant_paused",
                        CloudAssistantConnectionState::DisabledByAdvisory => {
                            "cloud_assistant_advisory_disabled"
                        }
                        _ => "cloud_assistant_unreachable",
                    },
                    format!(
                        "Cloud Assistant is currently {} and cannot send messages",
                        account.connection_state.as_db_str()
                    ),
                ));
            }
            let bot = BotRepository::get(&conn, bot_id)?.ok_or_else(|| {
                VibexError::storage("bot_not_found", "Cloud Assistant Bot not found")
            })?;
            let conv = if let Some(ref sid) = session_id {
                CloudAssistantRepository::get_conversation_by_session(&conn, sid)?
            } else if let Some(ref home_sid) = bot.home_session_id {
                CloudAssistantRepository::get_conversation_by_session(&conn, home_sid)?
            } else {
                None
            };
            let conv = match conv {
                Some(found) => {
                    let session_archived = SessionRepository::get(&conn, &found.session_id)?
                        .is_some_and(|s| s.archived_at_ms.is_some());
                    if found.archived || session_archived {
                        return Err(VibexError::conflict(
                            "session_archived",
                            "Cannot send messages to an archived Cloud Assistant conversation",
                        ));
                    }
                    found
                }
                None => {
                    let (_sess, created, _) = self.create_cloud_mirror_session(
                        &mut conn,
                        &bot,
                        &account.account_id,
                        CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
                        &bot.name,
                        true,
                        None,
                    )?;
                    created
                }
            };
            (account, conv)
        };

        let connector = self.get_connector(&account.connector_id)?;
        let caps = connector.capabilities();
        let (outbound_text, outbound_attachments) =
            vibex_core::expand_pasted_text_attachments(&text, &attachments);
        let images = decode_outbound_images(&outbound_attachments, caps.image_input)?;
        let client_ref = format!("ca_msg_{}", TimelineItemId::new().as_str());
        let now = unix_timestamp_ms();

        // Append optimistic local user bubble and record pending echo BEFORE remote POST.
        let (user_item, echo_id) = {
            let mut conn = self.open()?;
            let correlation = encode_cloud_message_correlation(
                CloudAssistantMessageOrigin::VibexUser,
                &connector.summary().display_name,
                &client_ref,
            );
            let item = TimelineRepository::append(
                &mut conn,
                &conv.session_id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: text.clone(),
                    attachments: attachments.clone(),
                    mentions: Vec::new(),
                    delivery: UserMessageDelivery::Prompt,
                    provenance: MessageProvenance::HumanInput,
                }),
                None,
                Some(&correlation),
                TimelineRedactionState::None,
            )?;
            let echo_id = format!("echo_{}", TimelineItemId::new().as_str());
            CloudAssistantRepository::insert_pending_echo(
                &mut conn,
                &CloudAssistantPendingEchoRecord {
                    echo_id: echo_id.clone(),
                    account_id: account.account_id.clone(),
                    remote_conversation_id: conv.remote_conversation_id.clone(),
                    timeline_item_id: item.id.clone(),
                    client_ref: Some(client_ref.clone()),
                    normalized_text_sha256: normalize_cloud_echo_text_sha256(&outbound_text),
                    created_at_ms: now,
                    expires_at_ms: now + CLOUD_ASSISTANT_PENDING_ECHO_TTL_MS,
                },
            )?;
            CloudAssistantRepository::update_conversation_sync_flags(
                &mut conn,
                &account.account_id,
                &conv.remote_conversation_id,
                None,
                Some(true),
                None,
                Some(now),
                None,
            )?;
            (item, echo_id)
        };
        let _ = self
            .manager
            .publish_external_timeline_item(user_item.clone());
        // Mark the mirrored session Running immediately so desktop/mobile/TUI
        // keep the AI typing indicator continuous after send_message returns
        // until streaming chunks arrive or the remote turn settles.
        self.set_mirror_session_state(
            &account.bot_id,
            &conv.session_id,
            AgentSessionState::Running,
        );

        let ctx = self.load_connector_context(&account)?;
        let send_res = connector
            .send_message(
                &ctx,
                Some(&conv.remote_conversation_id),
                CloudOutboundMessage {
                    text: outbound_text,
                    images,
                    client_ref: Some(client_ref),
                },
            )
            .await;

        match send_res {
            Ok(_receipt) => {
                self.mark_account_ready(&account.account_id);
                self.spawn_turn_poller(
                    account.account_id.clone(),
                    conv.remote_conversation_id.clone(),
                );
                Ok(vec![user_item])
            }
            Err(CloudConnectorError::UnknownOutcome(msg)) => {
                // CRITICAL invariant: never auto-retry ambiguous POST!
                // Keep asking_in_flight = true and echo pending; poll to reconcile.
                let notice = {
                    let mut conn = self.open()?;
                    TimelineRepository::append(
                        &mut conn,
                        &conv.session_id,
                        TimelineSource::System,
                        TimelinePayload::SystemNotice(SystemNoticePayload {
                            level: SystemNoticeLevel::Warning,
                            message: format!(
                                "Delivery status could not be confirmed ({msg}). Syncing conversation to verify without resending."
                            ),
                        }),
                        None,
                        None,
                        TimelineRedactionState::None,
                    )?
                };
                let _ = self.manager.publish_external_timeline_item(notice.clone());
                self.spawn_turn_poller(
                    account.account_id.clone(),
                    conv.remote_conversation_id.clone(),
                );
                Ok(vec![user_item, notice])
            }
            Err(err) => {
                // Terminal pre-acceptance error (e.g. 401, 400 refused): clear echo & flight flag.
                self.record_connector_failure(&account, &err);
                if let Ok(mut conn) = self.open() {
                    let _ = CloudAssistantRepository::delete_pending_echo(&mut conn, &echo_id);
                    let _ = CloudAssistantRepository::update_conversation_sync_flags(
                        &mut conn,
                        &account.account_id,
                        &conv.remote_conversation_id,
                        None,
                        Some(false),
                        None,
                        None,
                        None,
                    );
                }
                self.set_mirror_session_state(
                    &account.bot_id,
                    &conv.session_id,
                    AgentSessionState::Idle,
                );
                Err(err.into_vibex_error())
            }
        }
    }

    fn spawn_turn_poller(
        self: &Arc<Self>,
        account_id: CloudAssistantAccountId,
        remote_conversation_id: String,
    ) {
        let key = (account_id.clone(), remote_conversation_id.clone());
        {
            let mut active = self
                .active_turn_pollers
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !active.insert(key.clone()) {
                return;
            }
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.active_turn_pollers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&key);
            return;
        };
        let svc = Arc::clone(self);
        rt.spawn(async move {
            let settled_profile = svc
                .turn_follow_loop(account_id.clone(), remote_conversation_id.clone())
                .await;
            // Release `active_turn_pollers` BEFORE spawning delayed post-turn title
            // refresh so back-to-back user turns immediately attach a fresh fast poller.
            svc.active_turn_pollers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&key);
            if let Some(profile) = settled_profile {
                svc.spawn_delayed_title_refresh(account_id, remote_conversation_id, profile);
            }
        });
    }

    fn spawn_delayed_title_refresh(
        self: &Arc<Self>,
        account_id: CloudAssistantAccountId,
        remote_conversation_id: String,
        profile: CloudAssistantPollProfile,
    ) {
        if self.shutting_down.load(Ordering::Acquire)
            || !self.conversation_needs_title_refresh(&account_id, &remote_conversation_id)
        {
            return;
        }
        let supports_list = self
            .open()
            .ok()
            .and_then(|c| {
                CloudAssistantRepository::get_account(&c, &account_id)
                    .ok()
                    .flatten()
            })
            .and_then(|acc| self.get_connector(&acc.connector_id).ok())
            .is_some_and(|c| c.capabilities().list_conversations);
        if !supports_list {
            return;
        }
        let key = (account_id.clone(), remote_conversation_id.clone());
        {
            let mut active = self
                .active_title_refreshes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !active.insert(key.clone()) {
                return;
            }
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.active_title_refreshes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&key);
            return;
        };
        let svc = Arc::clone(self);
        rt.spawn(async move {
            let follow_delays_ms = [
                profile.turn_poll_ms.clamp(25, 3_000),
                profile.turn_poll_ms.saturating_mul(2).clamp(50, 5_000),
            ];
            for delay_ms in follow_delays_ms {
                if svc.shutting_down.load(Ordering::Acquire)
                    || !svc.conversation_needs_title_refresh(&account_id, &remote_conversation_id)
                {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                    _ = svc.shutdown_notify.notified() => break,
                }
                if svc.shutting_down.load(Ordering::Acquire)
                    || !svc.conversation_needs_title_refresh(&account_id, &remote_conversation_id)
                {
                    break;
                }
                let _ = svc.list_conversations(&account_id).await;
            }
            svc.active_title_refreshes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&key);
        });
    }

    async fn turn_follow_loop(
        self: &Arc<Self>,
        account_id: CloudAssistantAccountId,
        remote_conversation_id: String,
    ) -> Option<CloudAssistantPollProfile> {
        let profile = {
            let conn = match self.open() {
                Ok(c) => c,
                Err(_) => return None,
            };
            let acc = CloudAssistantRepository::get_account(&conn, &account_id)
                .ok()
                .flatten()?;
            self.get_connector(&acc.connector_id)
                .map(|c| c.poll_profile())
                .unwrap_or_default()
        };

        let started = tokio::time::Instant::now();
        let mut settled = false;
        while !self.shutting_down.load(Ordering::Acquire)
            && started.elapsed() < MAX_TURN_FOLLOW_DURATION
        {
            let delay_ms = if started.elapsed().as_millis() as u64 >= profile.long_turn_threshold_ms
            {
                LONG_TURN_POLL_MS.max(profile.turn_poll_ms)
            } else {
                profile.turn_poll_ms.max(150)
            };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                _ = self.shutdown_notify.notified() => break,
            }
            match self
                .sync_conversation(&account_id, &remote_conversation_id, true)
                .await
            {
                Ok(still_working) => {
                    if !still_working {
                        settled = true;
                        break;
                    }
                }
                Err(_) => {
                    // Transient failures fall back to the background idle loop with backoff.
                    break;
                }
            }
        }
        if settled {
            return Some(profile);
        }
        if let Ok(conn) = self.open()
            && let Ok(Some(acc)) = CloudAssistantRepository::get_account(&conn, &account_id)
            && let Ok(Some(conv)) = CloudAssistantRepository::get_conversation(
                &conn,
                &account_id,
                &remote_conversation_id,
            )
        {
            drop(conn);
            self.set_mirror_session_state(&acc.bot_id, &conv.session_id, AgentSessionState::Idle);
        }
        None
    }

    async fn background_idle_loop(self: Arc<Self>) {
        // Brief startup grace delay so desktop boot stays 100% offline/non-blocking.
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            _ = self.shutdown_notify.notified() => return,
        }
        while !self.shutting_down.load(Ordering::Acquire) {
            let _ = self.poll_idle_tick().await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                _ = self.shutdown_notify.notified() => break,
            }
        }
    }

    async fn poll_idle_tick(self: &Arc<Self>) -> VibexResult<usize> {
        let now = unix_timestamp_ms();
        // 1. Expire any overdue (>72h) handoffs atomically.
        let expired = {
            let conn = self.open()?;
            CloudAssistantRepository::list_expired_active_handoffs(&conn, now)?
        };
        for handoff in expired {
            let _ = self
                .redeem_handoff_and_notify(
                    &handoff.handoff_id,
                    CloudAssistantHandoffPhase::Expired,
                    None,
                    None,
                    Some("cloud_assistant_handoff_expired"),
                    Some("Cloud Assistant handoff expired after 72 hours without completion."),
                    None,
                )
                .await;
        }

        // 2. Poll eligible accounts respecting pause/advisory/backoff/asleep guards.
        let accounts = {
            let conn = self.open()?;
            CloudAssistantRepository::list_accounts(&conn)?
        };
        let mut synced_count = 0usize;
        for account in accounts {
            if self.shutting_down.load(Ordering::Acquire) {
                break;
            }
            if matches!(
                account.connection_state,
                CloudAssistantConnectionState::Paused
                    | CloudAssistantConnectionState::DisabledByAdvisory
                    | CloudAssistantConnectionState::SignedOut
            ) {
                continue;
            }
            if !self.is_backoff_ready(&account.account_id, now) {
                continue;
            }
            let Ok(connector) = self.get_connector(&account.connector_id) else {
                continue;
            };
            let profile = connector.poll_profile();
            let Ok(ctx) = self.load_connector_context(&account) else {
                continue;
            };

            let candidates = {
                let conn = self.open()?;
                CloudAssistantRepository::list_watch_candidates(
                    &conn,
                    &account.account_id,
                    now - IDLE_WATCH_WINDOW_MS,
                    IDLE_WATCH_MAX_CONVERSATIONS,
                )?
            };
            let has_in_flight = candidates
                .iter()
                .any(|c| c.asking_in_flight || c.active_handoff_id.is_some());

            // Anti-wake guard: when idle and connector supports asleep_check, never wake
            // a sleeping remote environment unless a local turn or handoff is in flight.
            if !has_in_flight
                && connector.capabilities().asleep_check
                && matches!(connector.check_asleep(&ctx).await, Ok(true))
            {
                continue;
            }

            // Periodically refresh remote conversation metadata (startup + idle interval)
            // so newly created remote threads and renamed titles surface automatically in
            // the left Bot sidebar without eagerly downloading their histories.
            if connector.capabilities().list_conversations {
                let list_interval_ms =
                    (profile.idle_poll_ms as i64).max(MIN_CONV_LIST_POLL_INTERVAL_MS);
                let list_due = {
                    let guard = self
                        .last_conv_list_at_ms
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    guard
                        .get(&account.account_id)
                        .is_none_or(|ts| now - *ts >= list_interval_ms)
                };
                if list_due {
                    let _ = self.list_conversations(&account.account_id).await;
                }
            }

            for conv in candidates {
                let is_due = conv.asking_in_flight
                    || conv.active_handoff_id.is_some()
                    || conv
                        .last_polled_at_ms
                        .is_none_or(|ts| now - ts >= profile.idle_poll_ms as i64);
                if !is_due {
                    continue;
                }
                if self
                    .sync_conversation(
                        &account.account_id,
                        &conv.remote_conversation_id,
                        conv.asking_in_flight,
                    )
                    .await
                    .is_ok()
                {
                    synced_count += 1;
                }
            }
        }
        Ok(synced_count)
    }

    async fn sync_conversation(
        self: &Arc<Self>,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        during_turn: bool,
    ) -> VibexResult<bool> {
        let conv_lock = self.conversation_sync_lock(account_id, remote_conversation_id);
        let sync_guard = conv_lock.lock().await;
        let (account, conv, is_archived) = {
            let conn = self.open()?;
            let account =
                CloudAssistantRepository::get_account(&conn, account_id)?.ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_account_not_found",
                        "Cloud Assistant account not found",
                    )
                })?;
            let conv = CloudAssistantRepository::get_conversation(
                &conn,
                account_id,
                remote_conversation_id,
            )?
            .ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_conversation_not_found",
                    "Cloud Assistant conversation not found",
                )
            })?;
            let sess_archived = SessionRepository::get(&conn, &conv.session_id)?
                .is_some_and(|s| s.archived_at_ms.is_some());
            let is_archived = conv.archived || sess_archived;
            (account, conv, is_archived)
        };
        let connector = self.get_connector(&account.connector_id)?;
        let summary = connector.summary();
        let ctx = self.load_connector_context(&account)?;

        let initial_limit = if conv.initial_imported {
            INCREMENTAL_SYNC_LIMIT
        } else {
            INITIAL_SYNC_LIMIT
        };
        let mut read = match connector
            .read_conversation(&ctx, remote_conversation_id, initial_limit)
            .await
        {
            Ok(read) => read,
            Err(err) => {
                self.record_connector_failure(&account, &err);
                return Err(err.into_vibex_error());
            }
        };

        // Gap-widening: if an incremental read of 50 messages has zero overlap with seen
        // history, widen once to 200 to close potential offline gaps.
        if conv.initial_imported && read.messages.len() >= INCREMENTAL_SYNC_LIMIT {
            let has_overlap = {
                let conn = self.open()?;
                let mut found = false;
                for msg in &read.messages {
                    if CloudAssistantRepository::get_seen_message(
                        &conn,
                        account_id,
                        remote_conversation_id,
                        &msg.remote_message_id,
                    )?
                    .is_some()
                    {
                        found = true;
                        break;
                    }
                }
                found
            };
            if !has_overlap
                && let Ok(wider) = connector
                    .read_conversation(&ctx, remote_conversation_id, INITIAL_SYNC_LIMIT)
                    .await
            {
                read = wider;
            }
        }

        // Normalize reverse-chronological / out-of-order message batches when
        // every message carries an explicit remote timestamp.
        if read.messages.len() >= 2 && read.messages.iter().all(|m| m.at_ms.is_some()) {
            read.messages.sort_by_key(|m| m.at_ms);
        }

        // Materialize remote image attachments (via `data:` decoding or
        // `connector.fetch_attachment`) into per-account local cache outside the
        // SQLite transaction so images render reliably offline and never expire.
        let materialized_uris = self
            .materialize_message_attachments(&account, connector.as_ref(), &ctx, &read.messages)
            .await;

        let now = unix_timestamp_ms();
        let was_imported = conv.initial_imported;
        let was_in_flight = conv.asking_in_flight;
        let mut published_items: Vec<TimelineItem> = Vec::new();
        let mut proactive_notifications: Vec<String> = Vec::new();
        let mut latest_assistant_reply: Option<String> = None;
        let mut latest_error_text: Option<String> = None;
        let mut title_updated_event: Option<(BotRecord, AgentSession)> = None;

        if let Some(ref read_title) = read.title
            && let Ok(mut conn) = self.open()
            && let Ok(Some(bot)) = BotRepository::get(&conn, &account.bot_id)
            && let Ok(Some(mut sess)) = SessionRepository::get(&conn, &conv.session_id)
        {
            let mut conv_for_title = conv.clone();
            if self
                .persist_conversation_title_if_changed(
                    &mut conn,
                    &bot,
                    &mut conv_for_title,
                    &mut sess,
                    read_title,
                    None,
                )
                .unwrap_or(false)
            {
                title_updated_event = Some((bot, sess));
            }
        }

        {
            let mut conn = self.open()?;
            for msg in &read.messages {
                let content_hash = hash_normalized_message(msg, &materialized_uris);
                let existing_seen = CloudAssistantRepository::get_seen_message(
                    &conn,
                    account_id,
                    remote_conversation_id,
                    &msg.remote_message_id,
                )?;

                match &msg.kind {
                    CloudNormalizedMessageKind::User {
                        text,
                        attachments,
                        client_ref,
                    } => {
                        if existing_seen.is_some() {
                            continue;
                        }
                        let echo_hash = normalize_cloud_echo_text_sha256(text);
                        if let Some(echo) =
                            CloudAssistantRepository::match_and_consume_pending_echo(
                                &mut conn,
                                account_id,
                                remote_conversation_id,
                                client_ref.as_deref(),
                                &echo_hash,
                                now,
                            )?
                        {
                            // Bind remote ID to the existing local optimistic timeline item!
                            CloudAssistantRepository::upsert_seen_message(
                                &mut conn,
                                account_id,
                                remote_conversation_id,
                                &msg.remote_message_id,
                                &echo.timeline_item_id,
                                &content_hash,
                                false,
                            )?;
                            continue;
                        }

                        // Unseen user message not sent by Vibex -> tag `ExternalApp`.
                        let origin = CloudAssistantMessageOrigin::ExternalApp;
                        let corr = encode_cloud_message_correlation(
                            origin,
                            &summary.display_name,
                            &msg.remote_message_id,
                        );
                        let mapped_attachments =
                            map_remote_attachments(attachments, &materialized_uris);
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::User,
                            TimelinePayload::UserMessage(UserMessagePayload {
                                text: text.clone(),
                                attachments: mapped_attachments,
                                mentions: Vec::new(),
                                delivery: UserMessageDelivery::Prompt,
                                provenance: MessageProvenance::HumanInput,
                            }),
                            None,
                            Some(&corr),
                            TimelineRedactionState::None,
                        )?;
                        CloudAssistantRepository::upsert_seen_message(
                            &mut conn,
                            account_id,
                            remote_conversation_id,
                            &msg.remote_message_id,
                            &item.id,
                            &content_hash,
                            false,
                        )?;
                        published_items.push(item);
                    }
                    CloudNormalizedMessageKind::Assistant {
                        text,
                        attachments,
                        streaming,
                        proactive,
                    } => {
                        let rendered_text = format_assistant_text_with_attachments(
                            text,
                            attachments,
                            &materialized_uris,
                        );
                        if !rendered_text.trim().is_empty() {
                            latest_assistant_reply = Some(rendered_text.clone());
                        }
                        let payload = TimelinePayload::AgentMessage(AgentMessagePayload {
                            text: rendered_text.clone(),
                            is_final: !*streaming,
                        });
                        if let Some(seen) = existing_seen {
                            if seen.content_hash != content_hash || seen.is_streaming != *streaming
                            {
                                if let Some(updated) =
                                    CloudAssistantRepository::update_timeline_item_payload(
                                        &mut conn,
                                        &conv.session_id,
                                        &seen.timeline_item_id,
                                        &payload,
                                    )?
                                {
                                    published_items.push(updated);
                                }
                                CloudAssistantRepository::upsert_seen_message(
                                    &mut conn,
                                    account_id,
                                    remote_conversation_id,
                                    &msg.remote_message_id,
                                    &seen.timeline_item_id,
                                    &content_hash,
                                    *streaming,
                                )?;
                            }
                            continue;
                        }
                        let is_proactive = !is_archived
                            && was_imported
                            && !during_turn
                            && !conv.asking_in_flight
                            && conv.active_handoff_id.is_none()
                            && (*proactive || !*streaming);
                        let origin = if is_proactive {
                            CloudAssistantMessageOrigin::CloudProactive
                        } else {
                            CloudAssistantMessageOrigin::CloudAssistant
                        };
                        let corr = encode_cloud_message_correlation(
                            origin,
                            &summary.display_name,
                            &msg.remote_message_id,
                        );
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::Agent,
                            payload,
                            None,
                            Some(&corr),
                            TimelineRedactionState::None,
                        )?;
                        CloudAssistantRepository::upsert_seen_message(
                            &mut conn,
                            account_id,
                            remote_conversation_id,
                            &msg.remote_message_id,
                            &item.id,
                            &content_hash,
                            *streaming,
                        )?;
                        published_items.push(item);
                        if is_proactive && account.receive_proactive {
                            proactive_notifications.push(rendered_text);
                        }
                    }
                    CloudNormalizedMessageKind::Thought { text } => {
                        let payload = TimelinePayload::Reasoning(ReasoningPayload {
                            text: text.clone(),
                            is_final: true,
                        });
                        if let Some(seen) = existing_seen {
                            if seen.content_hash != content_hash {
                                if let Some(updated) =
                                    CloudAssistantRepository::update_timeline_item_payload(
                                        &mut conn,
                                        &conv.session_id,
                                        &seen.timeline_item_id,
                                        &payload,
                                    )?
                                {
                                    published_items.push(updated);
                                }
                                CloudAssistantRepository::upsert_seen_message(
                                    &mut conn,
                                    account_id,
                                    remote_conversation_id,
                                    &msg.remote_message_id,
                                    &seen.timeline_item_id,
                                    &content_hash,
                                    false,
                                )?;
                            }
                            continue;
                        }
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::Agent,
                            payload,
                            None,
                            Some(&format!("cloud_thought:{}", msg.remote_message_id)),
                            TimelineRedactionState::None,
                        )?;
                        CloudAssistantRepository::upsert_seen_message(
                            &mut conn,
                            account_id,
                            remote_conversation_id,
                            &msg.remote_message_id,
                            &item.id,
                            &content_hash,
                            false,
                        )?;
                        published_items.push(item);
                    }
                    CloudNormalizedMessageKind::Step {
                        title,
                        detail,
                        status,
                    } => {
                        let payload = TimelinePayload::ToolCall(ToolCallPayload {
                            tool_call_id: msg.remote_message_id.clone(),
                            tool_name: summary.display_name.clone(),
                            status: map_subtask_status(*status),
                            summary: title.clone(),
                            input_summary: None,
                            output_summary: (!detail.trim().is_empty()).then(|| detail.clone()),
                            raw_extension: None,
                        });
                        if let Some(seen) = existing_seen {
                            if seen.content_hash != content_hash {
                                if let Some(updated) =
                                    CloudAssistantRepository::update_timeline_item_payload(
                                        &mut conn,
                                        &conv.session_id,
                                        &seen.timeline_item_id,
                                        &payload,
                                    )?
                                {
                                    published_items.push(updated);
                                }
                                CloudAssistantRepository::upsert_seen_message(
                                    &mut conn,
                                    account_id,
                                    remote_conversation_id,
                                    &msg.remote_message_id,
                                    &seen.timeline_item_id,
                                    &content_hash,
                                    false,
                                )?;
                            }
                            continue;
                        }
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::Agent,
                            payload,
                            None,
                            Some(&format!("cloud_step:{}", msg.remote_message_id)),
                            TimelineRedactionState::None,
                        )?;
                        CloudAssistantRepository::upsert_seen_message(
                            &mut conn,
                            account_id,
                            remote_conversation_id,
                            &msg.remote_message_id,
                            &item.id,
                            &content_hash,
                            false,
                        )?;
                        published_items.push(item);
                    }
                    CloudNormalizedMessageKind::Subtask(subtask) => {
                        let steps_summary = if subtask.steps.is_empty() {
                            None
                        } else {
                            Some(
                                subtask
                                    .steps
                                    .iter()
                                    .map(|s| format!("- {}", s.text))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            )
                        };
                        let payload = TimelinePayload::ToolCall(ToolCallPayload {
                            tool_call_id: msg.remote_message_id.clone(),
                            tool_name: format!("{} Subtask", summary.display_name),
                            status: map_subtask_status(subtask.status),
                            summary: subtask.title.clone(),
                            input_summary: None,
                            output_summary: steps_summary,
                            raw_extension: None,
                        });
                        if let Some(seen) = existing_seen {
                            if seen.content_hash != content_hash {
                                if let Some(updated) =
                                    CloudAssistantRepository::update_timeline_item_payload(
                                        &mut conn,
                                        &conv.session_id,
                                        &seen.timeline_item_id,
                                        &payload,
                                    )?
                                {
                                    published_items.push(updated);
                                }
                                CloudAssistantRepository::upsert_seen_message(
                                    &mut conn,
                                    account_id,
                                    remote_conversation_id,
                                    &msg.remote_message_id,
                                    &seen.timeline_item_id,
                                    &content_hash,
                                    subtask.status == CloudAssistantSubtaskStatus::InProgress,
                                )?;
                            }
                            continue;
                        }
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::Agent,
                            payload,
                            None,
                            Some(&format!("cloud_subtask:{}", msg.remote_message_id)),
                            TimelineRedactionState::None,
                        )?;
                        CloudAssistantRepository::upsert_seen_message(
                            &mut conn,
                            account_id,
                            remote_conversation_id,
                            &msg.remote_message_id,
                            &item.id,
                            &content_hash,
                            subtask.status == CloudAssistantSubtaskStatus::InProgress,
                        )?;
                        published_items.push(item);
                    }
                    CloudNormalizedMessageKind::Error { text } => {
                        latest_error_text = Some(text.clone());
                        if existing_seen.is_some() {
                            continue;
                        }
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::System,
                            TimelinePayload::Error(TimelineErrorPayload {
                                code: "cloud_assistant_remote_error".to_string(),
                                message: text.clone(),
                                recoverable: true,
                            }),
                            None,
                            Some(&format!("cloud_error:{}", msg.remote_message_id)),
                            TimelineRedactionState::None,
                        )?;
                        CloudAssistantRepository::upsert_seen_message(
                            &mut conn,
                            account_id,
                            remote_conversation_id,
                            &msg.remote_message_id,
                            &item.id,
                            &content_hash,
                            false,
                        )?;
                        published_items.push(item);
                    }
                }
            }
        }

        for item in published_items {
            let _ = self.manager.publish_external_timeline_item(item);
        }
        if let Some((bot, updated_sess)) = title_updated_event {
            self.manager.announce_created_session(&updated_sess);
            self.emit(BotEvent::BotUpdated { bot });
        }

        // Reconcile pending cloud approvals with remote state (suppressed for archived read-only views).
        let (approval_events, has_pending_approvals) = if is_archived {
            (Vec::new(), false)
        } else {
            self.reconcile_approvals(
                &account,
                remote_conversation_id,
                conv.active_handoff_id.as_deref(),
                &read.approvals,
                now,
            )?
        };
        for ticket in &approval_events {
            self.emit(BotEvent::CloudAssistantApprovalUpdated {
                ticket: Box::new(ticket.clone()),
            });
        }
        if !approval_events.is_empty() {
            self.emit_needs_you_updated(&account.bot_id);
        }

        // Emit proactive message notifications (IM channel & inbox).
        if !is_archived {
            for preview in proactive_notifications {
                let truncated = truncate_utf8_bytes(&preview, 240);
                self.emit(BotEvent::CloudAssistantProactiveMessage {
                    account_id: account.account_id.clone(),
                    bot_id: account.bot_id.clone(),
                    session_id: conv.session_id.clone(),
                    preview: truncated,
                });
            }
        }

        // Load active handoff context (if any) and extract assistant/error outputs
        // strictly after this handoff's outbound user bubble so earlier turns never
        // bleed into the handoff result and multi-poll turns never lose earlier chunks.
        let (
            active_handoff,
            active_bot_name,
            handoff_reply,
            handoff_error,
            handoff_has_streaming_reply,
        ) = if let Some(ref handoff_id) = conv.active_handoff_id {
            let conn = self.open()?;
            let handoff = CloudAssistantRepository::get_handoff(&conn, handoff_id)?
                .filter(|h| !h.phase.is_terminal());
            let bot_name = BotRepository::get(&conn, &account.bot_id)?
                .map(|b| b.name)
                .unwrap_or_else(|| summary.display_name.clone());
            let (anchor_found, turn_reply, turn_error, any_streaming) =
                collect_handoff_turn_outputs(&conn, &conv.session_id, handoff_id);
            let resolved_reply = if anchor_found {
                turn_reply
            } else {
                latest_assistant_reply
            };
            let resolved_error = if anchor_found {
                turn_error
            } else {
                latest_error_text
            };
            (
                handoff,
                bot_name,
                resolved_reply,
                resolved_error,
                any_streaming,
            )
        } else {
            (
                None,
                summary.display_name.clone(),
                latest_assistant_reply,
                latest_error_text,
                false,
            )
        };

        let has_handoff_output = handoff_reply.is_some() || handoff_error.is_some();
        let handoff_waiting_for_first_output = active_handoff.is_some()
            && !has_handoff_output
            && match read.working {
                // Connectors that do not expose a `working` flag must wait until actual
                // assistant output or an error arrives after the handoff prompt.
                None => true,
                // Some async cloud backends briefly report `working: false` right after POST
                // before their worker picks up the job; hold briefly before settling empty.
                Some(false) => {
                    during_turn
                        && !cfg!(test)
                        && now.saturating_sub(conv.last_used_at_ms)
                            < CLOUD_HANDOFF_EMPTY_SETTLE_GRACE_MS
                }
                Some(true) => false,
            };

        // Determine whether the remote turn is still working or settled.
        // Archived read-only imports never flip `asking_in_flight = true`.
        let still_working = if is_archived {
            false
        } else {
            match read.working {
                Some(true) => true,
                Some(false) | None => {
                    has_pending_approvals
                        || handoff_has_streaming_reply
                        || handoff_waiting_for_first_output
                }
            }
        };

        {
            let mut conn = self.open()?;
            CloudAssistantRepository::update_conversation_sync_flags(
                &mut conn,
                account_id,
                remote_conversation_id,
                Some(true),
                Some(still_working),
                None,
                None,
                Some(now),
            )?;
        }
        self.set_mirror_session_state(
            &account.bot_id,
            &conv.session_id,
            if still_working {
                AgentSessionState::Running
            } else {
                AgentSessionState::Idle
            },
        );
        self.mark_account_ready_at(account_id, now);
        drop(sync_guard);

        // When a Cloud Assistant turn just settled, run a lightweight remote
        // conversation metadata refresh so auto-generated or updated remote titles
        // propagate promptly to both the chat header and left sidebar topic row.
        if !is_archived
            && (was_in_flight || during_turn)
            && !still_working
            && connector.capabilities().list_conversations
        {
            let _ = self.list_conversations(account_id).await;
        }

        // Stream live progress to the originating BotRoom while the cloud turn is in flight.
        if still_working
            && let Some(ref handoff) = active_handoff
            && let Some(ref room_id) = handoff.source_room_id
            && let Some(ref partial) = handoff_reply
        {
            self.emit(BotEvent::RoomReplyStreaming {
                room_id: room_id.clone(),
                bot_id: account.bot_id.clone(),
                sender_label: active_bot_name,
                text: partial.clone(),
            });
        }

        // Settle active delegated handoff if present.
        if let Some(handoff_id) = conv.active_handoff_id {
            if has_pending_approvals {
                let updated = {
                    let mut conn = self.open()?;
                    CloudAssistantRepository::update_handoff_progress(
                        &mut conn,
                        &handoff_id,
                        CloudAssistantHandoffPhase::AwaitingApproval,
                        None,
                        None,
                        None,
                        None,
                        None,
                    )?
                };
                if let Some(h) = updated {
                    self.emit(BotEvent::CloudAssistantHandoffUpdated {
                        handoff: Box::new(h),
                    });
                }
            } else if !still_working {
                let (phase, full_reply, result_summary, err_msg) =
                    if let Some(reply) = handoff_reply {
                        let summary_text =
                            truncate_utf8_bytes(&reply, CLOUD_ASSISTANT_MAX_HANDOFF_RESULT_BYTES);
                        (
                            CloudAssistantHandoffPhase::Completed,
                            Some(reply),
                            Some(summary_text),
                            None,
                        )
                    } else if let Some(err) = handoff_error {
                        (CloudAssistantHandoffPhase::Failed, None, None, Some(err))
                    } else {
                        (
                            CloudAssistantHandoffPhase::Completed,
                            None,
                            Some("Cloud Assistant turn finished.".to_string()),
                            None,
                        )
                    };
                let _ = self
                    .redeem_handoff_and_notify(
                        &handoff_id,
                        phase,
                        result_summary.as_deref(),
                        full_reply.as_deref(),
                        (phase == CloudAssistantHandoffPhase::Failed)
                            .then_some("cloud_assistant_remote_error"),
                        err_msg.as_deref(),
                        Some(conv.session_id.clone()),
                    )
                    .await;
            }
        }

        Ok(still_working)
    }

    fn reconcile_approvals(
        &self,
        account: &CloudAssistantAccountRecord,
        remote_conversation_id: &str,
        active_handoff_id: Option<&str>,
        remote_approvals: &[CloudPendingApproval],
        now: i64,
    ) -> VibexResult<(Vec<CloudAssistantApprovalTicket>, bool)> {
        let mut conn = self.open()?;
        let existing_pending =
            CloudAssistantRepository::list_pending_approval_tickets_for_conversation(
                &conn,
                &account.account_id,
                remote_conversation_id,
            )?;
        let remote_ids: HashSet<&str> = remote_approvals
            .iter()
            .map(|a| a.remote_ask_id.as_str())
            .collect();
        let existing_ids: HashSet<String> = existing_pending
            .iter()
            .map(|t| t.remote_ask_id.clone())
            .collect();

        let mut changed = Vec::new();
        for existing in &existing_pending {
            if !remote_ids.contains(existing.remote_ask_id.as_str())
                && let Some(resolved) = CloudAssistantRepository::resolve_approval_ticket_cas(
                    &mut conn,
                    &existing.ticket_id,
                    CloudAssistantApprovalTicketStatus::AnsweredElsewhere,
                )?
            {
                changed.push(resolved);
            }
        }

        let once_only = active_handoff_id.is_some();
        for ask in remote_approvals {
            let narrowed = narrow_cloud_approval_options(&ask.options, once_only);
            let sanitized_external_url = ask
                .external_url
                .as_deref()
                .and_then(|u| validate_public_https_url(u).ok());
            let ticket_id = format!("catkt_{}", TimelineItemId::new().as_str());
            let is_new = !existing_ids.contains(&ask.remote_ask_id);
            let stored = CloudAssistantRepository::upsert_approval_ticket(
                &mut conn,
                &CloudAssistantApprovalTicket {
                    ticket_id,
                    account_id: account.account_id.clone(),
                    remote_conversation_id: remote_conversation_id.to_string(),
                    remote_ask_id: ask.remote_ask_id.clone(),
                    remote_ask_kind: ask.remote_ask_kind.clone(),
                    bot_item_id: None,
                    handoff_id: active_handoff_id.map(ToString::to_string),
                    title: ask.title.clone(),
                    detail: ask.detail.clone(),
                    options: narrowed,
                    external_url: sanitized_external_url,
                    once_only,
                    status: CloudAssistantApprovalTicketStatus::Pending,
                    created_at_ms: now,
                    updated_at_ms: now,
                },
            )?;
            if is_new && stored.status.is_pending() {
                changed.push(stored);
            }
        }

        let still_pending = !remote_approvals.is_empty();
        Ok((changed, still_pending))
    }

    async fn resolve_approval(
        self: &Arc<Self>,
        request: CloudAssistantResolveApprovalRequest,
    ) -> VibexResult<CloudAssistantApprovalTicket> {
        let (ticket, account) = {
            let conn = self.open()?;
            let ticket = CloudAssistantRepository::get_approval_ticket(&conn, &request.ticket_id)?
                .ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_approval_not_found",
                        "Cloud Assistant approval ticket not found",
                    )
                })?;
            if !ticket.status.is_pending() {
                return Err(VibexError::conflict(
                    "cloud_assistant_approval_already_resolved",
                    "This Cloud Assistant approval has already been answered",
                ));
            }
            let account = CloudAssistantRepository::get_account(&conn, &ticket.account_id)?
                .ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_account_not_found",
                        "Cloud Assistant account not found",
                    )
                })?;
            (ticket, account)
        };

        // External-app-only notices carry no options; dismissing marks AnsweredElsewhere.
        if ticket.options.is_empty() && request.option_id == "dismiss" {
            let resolved = {
                let mut conn = self.open()?;
                CloudAssistantRepository::resolve_approval_ticket_cas(
                    &mut conn,
                    &ticket.ticket_id,
                    CloudAssistantApprovalTicketStatus::AnsweredElsewhere,
                )?
                .ok_or_else(|| {
                    VibexError::conflict(
                        "cloud_assistant_approval_already_resolved",
                        "Approval ticket was resolved concurrently",
                    )
                })?
            };
            self.emit(BotEvent::CloudAssistantApprovalUpdated {
                ticket: Box::new(resolved.clone()),
            });
            self.emit_needs_you_updated(&account.bot_id);
            return Ok(resolved);
        }

        let selected = ticket
            .options
            .iter()
            .find(|opt| opt.id == request.option_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "cloud_assistant_approval_option_invalid",
                    format!("Unknown approval option '{}'", request.option_id),
                )
            })?;
        if ticket.once_only && !selected.kind.is_single_use() {
            return Err(VibexError::permission(
                "cloud_assistant_approval_once_only",
                "Delegated Cloud Assistant handoffs only permit single-use approval options",
            ));
        }

        let connector = self.get_connector(&account.connector_id)?;
        let ctx = self.load_connector_context(&account)?;
        connector
            .resolve_approval(
                &ctx,
                &ticket.remote_conversation_id,
                &ticket.remote_ask_id,
                &ticket.remote_ask_kind,
                CloudApprovalDecision {
                    option_id: selected.id.clone(),
                },
            )
            .await
            .map_err(|err| {
                self.record_connector_failure(&account, &err);
                err.into_vibex_error()
            })?;

        let next_status = if selected.kind.is_allow() {
            CloudAssistantApprovalTicketStatus::Approved
        } else {
            CloudAssistantApprovalTicketStatus::Denied
        };
        let resolved = {
            let mut conn = self.open()?;
            CloudAssistantRepository::resolve_approval_ticket_cas(
                &mut conn,
                &ticket.ticket_id,
                next_status,
            )?
            .ok_or_else(|| {
                VibexError::conflict(
                    "cloud_assistant_approval_already_resolved",
                    "Approval ticket was resolved concurrently",
                )
            })?
        };

        self.emit(BotEvent::CloudAssistantApprovalUpdated {
            ticket: Box::new(resolved.clone()),
        });
        self.emit_needs_you_updated(&account.bot_id);
        self.spawn_turn_poller(
            account.account_id.clone(),
            ticket.remote_conversation_id.clone(),
        );
        Ok(resolved)
    }

    #[allow(clippy::too_many_arguments)]
    async fn initiate_handoff_internal(
        self: &Arc<Self>,
        source_bot_id: Option<BotId>,
        source_session_id: VibexSessionId,
        source_room_id: Option<String>,
        source_origin: CloudAssistantHandoffOrigin,
        target_bot_ref: &str,
        title: String,
        prompt: String,
        context_summary: String,
        conversation_mode: CloudAssistantHandoffConversationMode,
        idempotency_key: Option<String>,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        let source_room_id = source_room_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        // Hard invariant: Cloud Assistants cannot recursively hand off to other Cloud Assistants.
        if let Some(ref src_bot_id) = source_bot_id {
            let conn = self.open()?;
            if let Some(src_bot) = BotRepository::get(&conn, src_bot_id)?
                && src_bot.backing_kind == BotBackingKind::CloudAssistant
            {
                return Err(VibexError::permission(
                    "cloud_assistant_nested_handoff_forbidden",
                    "Cloud Assistant Bots cannot initiate nested handoffs to another Cloud Assistant",
                ));
            }
        }

        let trimmed_prompt = prompt.trim();
        if trimmed_prompt.is_empty() {
            return Err(VibexError::validation(
                "cloud_assistant_handoff_prompt_empty",
                "Handoff prompt must not be empty",
            ));
        }
        if trimmed_prompt.len() > CLOUD_ASSISTANT_MAX_HANDOFF_PROMPT_BYTES {
            return Err(VibexError::validation(
                "cloud_assistant_handoff_prompt_too_large",
                format!(
                    "Handoff prompt exceeds {} byte limit",
                    CLOUD_ASSISTANT_MAX_HANDOFF_PROMPT_BYTES
                ),
            ));
        }
        let trimmed_summary = context_summary.trim();
        if trimmed_summary.len() > CLOUD_ASSISTANT_MAX_HANDOFF_SUMMARY_BYTES {
            return Err(VibexError::validation(
                "cloud_assistant_handoff_summary_too_large",
                format!(
                    "Handoff context summary exceeds {} byte limit",
                    CLOUD_ASSISTANT_MAX_HANDOFF_SUMMARY_BYTES
                ),
            ));
        }

        let clean_title: String = {
            let t = title.trim();
            if t.is_empty() {
                "Cloud Assistant handoff".to_string()
            } else if t.chars().count() > CLOUD_HANDOFF_MAX_TITLE_CHARS {
                t.chars().take(CLOUD_HANDOFF_MAX_TITLE_CHARS).collect()
            } else {
                t.to_string()
            }
        };

        // Resolve target Cloud Assistant account by BotId, AccountId, slug, or display name.
        let (target_account, target_bot, grant) = {
            let conn = self.open()?;
            if let Some(ref idem) = idempotency_key
                && let Some(existing) =
                    CloudAssistantRepository::get_handoff_by_idempotency_key(&conn, idem)?
            {
                return Ok(existing);
            }
            let (account, bot) = self.resolve_target_cloud_assistant(&conn, target_bot_ref)?;
            if !account.connection_state.accepts_dispatch() {
                return Err(VibexError::conflict(
                    "cloud_assistant_not_ready",
                    format!(
                        "Cloud Assistant '{}' is currently {} and cannot accept handoffs",
                        bot.name,
                        account.connection_state.as_db_str()
                    ),
                ));
            }
            let grant = match source_bot_id.as_ref() {
                Some(src) => {
                    CloudAssistantRepository::get_handoff_grant(&conn, src, &account.account_id)?
                }
                None => None,
            };
            (account, bot, grant)
        };

        // Secret redaction gate runs unconditionally BEFORE persistence or dispatch.
        let redaction = evaluate_cloud_handoff_redaction(trimmed_prompt, trimmed_summary);

        // Phase 3 §8.2: Scheduled Routine Delegation enforces explicit opt-in,
        // daily quota cap, and zero-redaction-hit policy so routines fail cleanly
        // with typed diagnostics without leaking secrets or stalling future runs.
        if source_origin == CloudAssistantHandoffOrigin::RoutineRun {
            let Some(ref src_bot_id) = source_bot_id else {
                return Err(VibexError::permission(
                    "cloud_assistant_routine_not_authorized",
                    "Routine delegation requires a local Bot identity",
                ));
            };
            let Some(ref active_grant) = grant else {
                return Err(VibexError::permission(
                    "cloud_assistant_routine_not_authorized",
                    format!(
                        "Scheduled routines for this Bot are not authorized to delegate to '{}'. Enable 'Allow in scheduled routines' in Cloud Assistant Inspector.",
                        target_bot.name
                    ),
                ));
            };
            if !active_grant.allow_in_routines {
                return Err(VibexError::permission(
                    "cloud_assistant_routine_not_authorized",
                    format!(
                        "Scheduled routines for this Bot are not authorized to delegate to '{}'. Enable 'Allow in scheduled routines' in Cloud Assistant Inspector.",
                        target_bot.name
                    ),
                ));
            }
            if redaction.redaction_warning {
                return Err(VibexError::permission(
                    "cloud_assistant_redaction_blocked",
                    "Scheduled routine cloud handoff blocked: outbound payload matched a potential secret or credential.",
                ));
            }
            let daily_cap = active_grant
                .max_routine_runs_day
                .clamp(1, CLOUD_ASSISTANT_MAX_ROUTINE_RUNS_PER_DAY);
            let since_ms = unix_timestamp_ms().saturating_sub(CLOUD_ASSISTANT_ROUTINE_WINDOW_MS);
            let used_today = {
                let conn = self.open()?;
                CloudAssistantRepository::count_routine_handoffs_since(
                    &conn,
                    src_bot_id,
                    &target_account.account_id,
                    since_ms,
                )?
            };
            if used_today >= daily_cap {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    "cloud_assistant_routine_budget_exceeded",
                    format!(
                        "Daily routine cloud handoff budget reached ({used_today}/{daily_cap}) for '{}'",
                        target_bot.name
                    ),
                ));
            }
        }

        let auto_approved = !redaction.redaction_warning
            && match source_origin {
                CloudAssistantHandoffOrigin::OwnerDirect => true,
                CloudAssistantHandoffOrigin::BotAutonomous
                | CloudAssistantHandoffOrigin::RoomTurn => {
                    grant.as_ref().is_some_and(|g| g.auto_approve_handoff)
                }
                CloudAssistantHandoffOrigin::RoutineRun => {
                    grant.as_ref().is_some_and(|g| g.allow_in_routines)
                }
            };

        let now = unix_timestamp_ms();
        let handoff_id = format!("cahoff_{}", TimelineItemId::new().as_str());
        let idem_key = idempotency_key
            .filter(|k| !k.trim().is_empty())
            .unwrap_or_else(|| handoff_id.clone());
        let initial_phase = if auto_approved {
            CloudAssistantHandoffPhase::Dispatching
        } else {
            CloudAssistantHandoffPhase::AwaitingConsent
        };

        let connector = self.get_connector(&target_account.connector_id)?;
        let connector_caps = connector.capabilities();
        let initial_remote_conversation_id = if connector_caps.create_conversation
            && (source_room_id.is_some()
                || conversation_mode == CloudAssistantHandoffConversationMode::NewIfSupported)
        {
            if let Some(ref room_id) = source_room_id {
                let conn = self.open()?;
                CloudAssistantRepository::find_latest_room_conversation_id(
                    &conn,
                    &target_account.account_id,
                    room_id,
                )?
            } else {
                None
            }
        } else {
            Some(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string())
        };

        let record = CloudAssistantHandoffRecord {
            handoff_id: handoff_id.clone(),
            idempotency_key: idem_key,
            source_bot_id: source_bot_id.clone(),
            source_session_id: source_session_id.clone(),
            source_room_id,
            source_origin,
            target_account_id: target_account.account_id.clone(),
            target_bot_id: target_bot.id.clone(),
            remote_conversation_id: initial_remote_conversation_id,
            title: clean_title,
            outbound_prompt: redaction.sanitized_prompt,
            outbound_summary: redaction.sanitized_summary,
            redaction_warning: redaction.redaction_warning,
            phase: initial_phase,
            result_summary: None,
            failure_code: None,
            failure_message: None,
            bot_wait_id: None,
            expires_at_ms: now + CLOUD_ASSISTANT_DEFAULT_HANDOFF_TTL_MS,
            redeemed_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
        };

        {
            let mut conn = self.open()?;
            CloudAssistantRepository::insert_handoff(&mut conn, &record)?;
        }

        let connector_name = connector.summary().display_name;
        self.append_handoff_card(&record, &target_bot.name, &connector_name, None);
        self.emit(BotEvent::CloudAssistantHandoffUpdated {
            handoff: Box::new(record.clone()),
        });

        if auto_approved {
            self.dispatch_handoff(&record).await
        } else {
            if let Some(ref src_bot_id) = record.source_bot_id {
                self.emit_needs_you_updated(src_bot_id);
            }
            self.emit_needs_you_updated(&record.target_bot_id);
            Ok(record)
        }
    }

    async fn resolve_handoff_consent(
        self: &Arc<Self>,
        request: CloudAssistantResolveHandoffConsentRequest,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        let handoff = {
            let conn = self.open()?;
            CloudAssistantRepository::get_handoff(&conn, &request.handoff_id)?.ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_handoff_not_found",
                    "Cloud Assistant handoff not found",
                )
            })?
        };
        if handoff.phase != CloudAssistantHandoffPhase::AwaitingConsent {
            return Err(VibexError::conflict(
                "cloud_assistant_handoff_not_awaiting_consent",
                "This handoff is no longer waiting for send confirmation",
            ));
        }

        match request.decision {
            CloudAssistantHandoffConsentDecision::Decline => {
                let declined = self
                    .redeem_handoff_and_notify(
                        &handoff.handoff_id,
                        CloudAssistantHandoffPhase::Declined,
                        None,
                        None,
                        Some("cloud_assistant_handoff_declined"),
                        Some(
                            "Owner declined sending this request to the external Cloud Assistant.",
                        ),
                        None,
                    )
                    .await?
                    .ok_or_else(|| {
                        VibexError::conflict(
                            "cloud_assistant_handoff_already_settled",
                            "Handoff was already settled concurrently",
                        )
                    })?;
                if let Some(ref src) = declined.source_bot_id {
                    self.emit_needs_you_updated(src);
                }
                self.emit_needs_you_updated(&declined.target_bot_id);
                Ok(declined)
            }
            CloudAssistantHandoffConsentDecision::SendOnce
            | CloudAssistantHandoffConsentDecision::SendAndAlwaysAllow => {
                let final_prompt = match request.edited_prompt.as_deref().map(str::trim) {
                    Some(edited) if !edited.is_empty() => {
                        if edited.len() > CLOUD_ASSISTANT_MAX_HANDOFF_PROMPT_BYTES {
                            return Err(VibexError::validation(
                                "cloud_assistant_handoff_prompt_too_large",
                                "Edited prompt exceeds maximum byte limit",
                            ));
                        }
                        let recheck = evaluate_cloud_handoff_redaction(edited, "");
                        if recheck.redaction_warning
                            && request.decision
                                == CloudAssistantHandoffConsentDecision::SendAndAlwaysAllow
                        {
                            return Err(VibexError::validation(
                                "cloud_assistant_redaction_blocks_auto_grant",
                                "Cannot save an auto-approve grant while the prompt still contains secret-like tokens",
                            ));
                        }
                        recheck.sanitized_prompt
                    }
                    _ => handoff.outbound_prompt.clone(),
                };

                if request.decision == CloudAssistantHandoffConsentDecision::SendAndAlwaysAllow
                    && !handoff.redaction_warning
                    && let Some(ref src_bot_id) = handoff.source_bot_id
                {
                    let mut conn = self.open()?;
                    let now = unix_timestamp_ms();
                    CloudAssistantRepository::upsert_handoff_grant(
                        &mut conn,
                        &CloudAssistantHandoffGrant {
                            source_bot_id: src_bot_id.clone(),
                            target_account_id: handoff.target_account_id.clone(),
                            auto_approve_handoff: true,
                            allow_in_routines: false,
                            max_routine_runs_day: 5,
                            granted_at_ms: now,
                            updated_at_ms: now,
                        },
                    )?;
                }

                let updated = {
                    let mut conn = self.open()?;
                    CloudAssistantRepository::update_handoff_progress(
                        &mut conn,
                        &handoff.handoff_id,
                        CloudAssistantHandoffPhase::Dispatching,
                        None,
                        Some(&final_prompt),
                        None,
                        None,
                        None,
                    )?
                    .ok_or_else(|| {
                        VibexError::conflict(
                            "cloud_assistant_handoff_already_settled",
                            "Handoff was already settled concurrently",
                        )
                    })?
                };
                if let Some(ref src) = updated.source_bot_id {
                    self.emit_needs_you_updated(src);
                }
                self.emit_needs_you_updated(&updated.target_bot_id);
                self.dispatch_handoff(&updated).await
            }
        }
    }

    async fn dispatch_handoff(
        self: &Arc<Self>,
        handoff: &CloudAssistantHandoffRecord,
    ) -> VibexResult<CloudAssistantHandoffRecord> {
        let (account, target_bot) = {
            let conn = self.open()?;
            let account = CloudAssistantRepository::get_account(&conn, &handoff.target_account_id)?
                .ok_or_else(|| {
                    VibexError::storage(
                        "cloud_assistant_account_not_found",
                        "Cloud Assistant account not found",
                    )
                })?;
            let bot = BotRepository::get(&conn, &account.bot_id)?.ok_or_else(|| {
                VibexError::storage("bot_not_found", "Cloud Assistant Bot not found")
            })?;
            (account, bot)
        };

        let connector = self.get_connector(&account.connector_id)?;
        let connector_name = connector.summary().display_name;
        let outbound_text = if handoff.source_room_id.is_some() {
            if handoff.outbound_summary.trim().is_empty() {
                format!("[{}]\n{}", handoff.title, handoff.outbound_prompt)
            } else {
                format!(
                    "[{} · Recent messages]\n{}\n\n[Request]\n{}",
                    handoff.title, handoff.outbound_summary, handoff.outbound_prompt
                )
            }
        } else if handoff.outbound_summary.trim().is_empty() {
            handoff.outbound_prompt.clone()
        } else {
            format!(
                "{}\n\nContext:\n{}",
                handoff.outbound_prompt, handoff.outbound_summary
            )
        };

        let create_new_remote_conv = handoff.remote_conversation_id.is_none()
            && connector.capabilities().create_conversation;
        let existing_remote_id = if create_new_remote_conv {
            None
        } else {
            Some(
                handoff
                    .remote_conversation_id
                    .as_deref()
                    .unwrap_or(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID)
                    .to_string(),
            )
        };

        if let Some(ref room_id) = handoff.source_room_id {
            self.emit(BotEvent::RoomReplyStreaming {
                room_id: room_id.clone(),
                bot_id: target_bot.id.clone(),
                sender_label: target_bot.name.clone(),
                text: String::new(),
            });
        }

        let now = unix_timestamp_ms();
        let client_ref = format!("ca_hoff_{}", handoff.handoff_id);
        let ctx = self.load_connector_context(&account)?;

        if create_new_remote_conv {
            let send_res = connector
                .send_message(
                    &ctx,
                    None,
                    CloudOutboundMessage {
                        text: outbound_text.clone(),
                        images: Vec::new(),
                        client_ref: Some(client_ref.clone()),
                    },
                )
                .await;
            match send_res {
                Ok(receipt) => {
                    let resolved_remote_id = {
                        let trimmed = receipt.remote_conversation_id.trim();
                        if trimmed.is_empty() {
                            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string()
                        } else {
                            trimmed.to_string()
                        }
                    };
                    let (conv, mirror_item, wait_id) = {
                        let mut conn = self.open()?;
                        let conv = match CloudAssistantRepository::get_conversation(
                            &conn,
                            &account.account_id,
                            &resolved_remote_id,
                        )? {
                            Some(existing) => existing,
                            None => {
                                let is_primary =
                                    resolved_remote_id == CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID;
                                let (_sess, created, _) = self.create_cloud_mirror_session(
                                    &mut conn,
                                    &target_bot,
                                    &account.account_id,
                                    &resolved_remote_id,
                                    &handoff.title,
                                    is_primary,
                                    None,
                                )?;
                                created
                            }
                        };
                        let corr = encode_cloud_message_correlation(
                            CloudAssistantMessageOrigin::VibexHandoff,
                            &connector_name,
                            &client_ref,
                        );
                        let item = TimelineRepository::append(
                            &mut conn,
                            &conv.session_id,
                            TimelineSource::User,
                            TimelinePayload::UserMessage(UserMessagePayload {
                                text: outbound_text.clone(),
                                attachments: Vec::new(),
                                mentions: Vec::new(),
                                delivery: UserMessageDelivery::Prompt,
                                provenance: MessageProvenance::HumanInput,
                            }),
                            None,
                            Some(&corr),
                            TimelineRedactionState::None,
                        )?;
                        let echo_id = format!("echo_{}", TimelineItemId::new().as_str());
                        CloudAssistantRepository::insert_pending_echo(
                            &mut conn,
                            &CloudAssistantPendingEchoRecord {
                                echo_id,
                                account_id: account.account_id.clone(),
                                remote_conversation_id: conv.remote_conversation_id.clone(),
                                timeline_item_id: item.id.clone(),
                                client_ref: Some(client_ref.clone()),
                                normalized_text_sha256: normalize_cloud_echo_text_sha256(
                                    &outbound_text,
                                ),
                                created_at_ms: now,
                                expires_at_ms: now + CLOUD_ASSISTANT_PENDING_ECHO_TTL_MS,
                            },
                        )?;
                        CloudAssistantRepository::update_conversation_sync_flags(
                            &mut conn,
                            &account.account_id,
                            &conv.remote_conversation_id,
                            None,
                            Some(true),
                            Some(Some(&handoff.handoff_id)),
                            Some(now),
                            None,
                        )?;
                        let wait_id = if let Some(ref src_bot_id) = handoff.source_bot_id {
                            let wid = BotWaitId::new();
                            let wait = BotWait {
                                id: wid.clone(),
                                bot_id: src_bot_id.clone(),
                                session_id: handoff.source_session_id.clone(),
                                item_id: None,
                                kind: BotWaitKind::CloudAssistantHandoff,
                                trigger: serde_json::json!({
                                    "handoffId": handoff.handoff_id,
                                    "accountId": account.account_id.as_str(),
                                    "remoteConversationId": conv.remote_conversation_id,
                                }),
                                prompt: format!(
                                    "Waiting on Cloud Assistant '{}' for \"{}\"",
                                    target_bot.name, handoff.title
                                ),
                                attempt: 0,
                                max_attempts: 1,
                                due_at_ms: handoff.expires_at_ms,
                                status: BotWaitStatus::Pending,
                                created_at_ms: now,
                                updated_at_ms: now,
                            };
                            BotWaitRepository::insert(&conn, &wait)?;
                            self.emit(BotEvent::WaitUpdated { wait });
                            Some(wid)
                        } else {
                            None
                        };
                        (conv, item, wait_id)
                    };
                    let _ = self.manager.publish_external_timeline_item(mirror_item);
                    self.set_mirror_session_state(
                        &account.bot_id,
                        &conv.session_id,
                        AgentSessionState::Running,
                    );
                    let updated = {
                        let mut conn = self.open()?;
                        CloudAssistantRepository::update_handoff_progress(
                            &mut conn,
                            &handoff.handoff_id,
                            CloudAssistantHandoffPhase::Running,
                            Some(&conv.remote_conversation_id),
                            None,
                            wait_id.as_ref(),
                            None,
                            None,
                        )?
                        .unwrap_or_else(|| handoff.clone())
                    };
                    self.append_handoff_card(
                        &updated,
                        &target_bot.name,
                        &connector_name,
                        Some(conv.session_id.clone()),
                    );
                    self.emit(BotEvent::CloudAssistantHandoffUpdated {
                        handoff: Box::new(updated.clone()),
                    });
                    self.spawn_turn_poller(
                        account.account_id.clone(),
                        conv.remote_conversation_id.clone(),
                    );
                    return Ok(updated);
                }
                Err(err) => {
                    self.record_connector_failure(&account, &err);
                    let vex = err.into_vibex_error();
                    let failed = self
                        .redeem_handoff_and_notify(
                            &handoff.handoff_id,
                            CloudAssistantHandoffPhase::Failed,
                            None,
                            None,
                            Some(&vex.code),
                            Some(&vex.message),
                            None,
                        )
                        .await?;
                    return Ok(failed.unwrap_or_else(|| handoff.clone()));
                }
            }
        }

        let remote_id = existing_remote_id
            .as_deref()
            .unwrap_or(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID);
        let conv = {
            let mut conn = self.open()?;
            match CloudAssistantRepository::get_conversation(&conn, &account.account_id, remote_id)?
            {
                Some(existing) => existing,
                None => {
                    let is_primary = remote_id == CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID;
                    let (_sess, created, _) = self.create_cloud_mirror_session(
                        &mut conn,
                        &target_bot,
                        &account.account_id,
                        remote_id,
                        if is_primary {
                            &target_bot.name
                        } else {
                            &handoff.title
                        },
                        is_primary,
                        None,
                    )?;
                    created
                }
            }
        };

        // Append local mirror bubble + pending echo + BotWait before remote POST.
        let (mirror_item, echo_id, wait_id) = {
            let mut conn = self.open()?;
            let corr = encode_cloud_message_correlation(
                CloudAssistantMessageOrigin::VibexHandoff,
                &connector_name,
                &client_ref,
            );
            let item = TimelineRepository::append(
                &mut conn,
                &conv.session_id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: outbound_text.clone(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: UserMessageDelivery::Prompt,
                    provenance: MessageProvenance::HumanInput,
                }),
                None,
                Some(&corr),
                TimelineRedactionState::None,
            )?;
            let echo_id = format!("echo_{}", TimelineItemId::new().as_str());
            CloudAssistantRepository::insert_pending_echo(
                &mut conn,
                &CloudAssistantPendingEchoRecord {
                    echo_id: echo_id.clone(),
                    account_id: account.account_id.clone(),
                    remote_conversation_id: conv.remote_conversation_id.clone(),
                    timeline_item_id: item.id.clone(),
                    client_ref: Some(client_ref.clone()),
                    normalized_text_sha256: normalize_cloud_echo_text_sha256(&outbound_text),
                    created_at_ms: now,
                    expires_at_ms: now + CLOUD_ASSISTANT_PENDING_ECHO_TTL_MS,
                },
            )?;
            CloudAssistantRepository::update_conversation_sync_flags(
                &mut conn,
                &account.account_id,
                &conv.remote_conversation_id,
                None,
                Some(true),
                Some(Some(&handoff.handoff_id)),
                Some(now),
                None,
            )?;

            let wait_id = if let Some(ref src_bot_id) = handoff.source_bot_id {
                let wid = BotWaitId::new();
                let wait = BotWait {
                    id: wid.clone(),
                    bot_id: src_bot_id.clone(),
                    session_id: handoff.source_session_id.clone(),
                    item_id: None,
                    kind: BotWaitKind::CloudAssistantHandoff,
                    trigger: serde_json::json!({
                        "handoffId": handoff.handoff_id,
                        "accountId": account.account_id.as_str(),
                        "remoteConversationId": conv.remote_conversation_id,
                    }),
                    prompt: format!(
                        "Waiting on Cloud Assistant '{}' for \"{}\"",
                        target_bot.name, handoff.title
                    ),
                    attempt: 0,
                    max_attempts: 1,
                    due_at_ms: handoff.expires_at_ms,
                    status: BotWaitStatus::Pending,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                BotWaitRepository::insert(&conn, &wait)?;
                self.emit(BotEvent::WaitUpdated { wait });
                Some(wid)
            } else {
                None
            };
            (item, echo_id, wait_id)
        };
        let _ = self.manager.publish_external_timeline_item(mirror_item);
        self.set_mirror_session_state(
            &account.bot_id,
            &conv.session_id,
            AgentSessionState::Running,
        );

        let send_res = connector
            .send_message(
                &ctx,
                Some(&conv.remote_conversation_id),
                CloudOutboundMessage {
                    text: outbound_text,
                    images: Vec::new(),
                    client_ref: Some(client_ref),
                },
            )
            .await;

        match send_res {
            Ok(_) | Err(CloudConnectorError::UnknownOutcome(_)) => {
                let updated = {
                    let mut conn = self.open()?;
                    CloudAssistantRepository::update_handoff_progress(
                        &mut conn,
                        &handoff.handoff_id,
                        CloudAssistantHandoffPhase::Running,
                        Some(&conv.remote_conversation_id),
                        None,
                        wait_id.as_ref(),
                        None,
                        None,
                    )?
                    .unwrap_or_else(|| handoff.clone())
                };
                self.append_handoff_card(
                    &updated,
                    &target_bot.name,
                    &connector_name,
                    Some(conv.session_id.clone()),
                );
                self.emit(BotEvent::CloudAssistantHandoffUpdated {
                    handoff: Box::new(updated.clone()),
                });
                self.spawn_turn_poller(
                    account.account_id.clone(),
                    conv.remote_conversation_id.clone(),
                );
                Ok(updated)
            }
            Err(err) => {
                self.record_connector_failure(&account, &err);
                if let Ok(mut conn) = self.open() {
                    let _ = CloudAssistantRepository::delete_pending_echo(&mut conn, &echo_id);
                    let _ = CloudAssistantRepository::update_conversation_sync_flags(
                        &mut conn,
                        &account.account_id,
                        &conv.remote_conversation_id,
                        None,
                        Some(false),
                        Some(None),
                        None,
                        None,
                    );
                }
                self.set_mirror_session_state(
                    &account.bot_id,
                    &conv.session_id,
                    AgentSessionState::Idle,
                );
                let vex = err.into_vibex_error();
                let failed = self
                    .redeem_handoff_and_notify(
                        &handoff.handoff_id,
                        CloudAssistantHandoffPhase::Failed,
                        None,
                        None,
                        Some(&vex.code),
                        Some(&vex.message),
                        Some(conv.session_id),
                    )
                    .await?;
                Ok(failed.unwrap_or_else(|| handoff.clone()))
            }
        }
    }

    async fn cancel_handoff(&self, handoff_id: &str) -> VibexResult<CloudAssistantHandoffRecord> {
        let handoff = {
            let conn = self.open()?;
            CloudAssistantRepository::get_handoff(&conn, handoff_id)?.ok_or_else(|| {
                VibexError::storage(
                    "cloud_assistant_handoff_not_found",
                    "Cloud Assistant handoff not found",
                )
            })?
        };
        if handoff.phase.is_terminal() {
            return Ok(handoff);
        }

        // Best-effort remote turn cancel if supported.
        if matches!(
            handoff.phase,
            CloudAssistantHandoffPhase::Running | CloudAssistantHandoffPhase::AwaitingApproval
        ) && let Some(ref remote_conv_id) = handoff.remote_conversation_id
            && let Ok(conn) = self.open()
            && let Ok(Some(acc)) =
                CloudAssistantRepository::get_account(&conn, &handoff.target_account_id)
            && let Ok(connector) = self.get_connector(&acc.connector_id)
            && connector.capabilities().cancel_turn
            && let Ok(ctx) = self.load_connector_context(&acc)
        {
            let _ = connector.cancel_turn(&ctx, remote_conv_id).await;
        }

        let canceled = self
            .redeem_handoff_and_notify(
                handoff_id,
                CloudAssistantHandoffPhase::Canceled,
                None,
                None,
                Some("cloud_assistant_handoff_canceled"),
                Some("Canceled by owner."),
                None,
            )
            .await?
            .ok_or_else(|| {
                VibexError::conflict(
                    "cloud_assistant_handoff_already_settled",
                    "Handoff was already settled concurrently",
                )
            })?;
        Ok(canceled)
    }

    #[allow(clippy::too_many_arguments)]
    async fn redeem_handoff_and_notify(
        &self,
        handoff_id: &str,
        terminal_phase: CloudAssistantHandoffPhase,
        result_summary: Option<&str>,
        full_reply_text: Option<&str>,
        failure_code: Option<&str>,
        failure_message: Option<&str>,
        cloud_session_id: Option<VibexSessionId>,
    ) -> VibexResult<Option<CloudAssistantHandoffRecord>> {
        let redeemed = {
            let mut conn = self.open()?;
            let redeemed = CloudAssistantRepository::redeem_handoff_cas(
                &mut conn,
                handoff_id,
                terminal_phase,
                result_summary,
                failure_code,
                failure_message,
            )?;
            if let Some(ref h) = redeemed {
                if let Some(ref remote_conv) = h.remote_conversation_id {
                    let _ = CloudAssistantRepository::update_conversation_sync_flags(
                        &mut conn,
                        &h.target_account_id,
                        remote_conv,
                        None,
                        Some(false),
                        Some(None),
                        None,
                        None,
                    );
                }
                if let Some(ref wait_id) = h.bot_wait_id {
                    let wait_status = match terminal_phase {
                        CloudAssistantHandoffPhase::Completed => BotWaitStatus::Fired,
                        CloudAssistantHandoffPhase::Expired => BotWaitStatus::Expired,
                        _ => BotWaitStatus::Canceled,
                    };
                    let _ = BotWaitRepository::set_status(&conn, wait_id, wait_status);
                    if let Ok(Some(wait)) = BotWaitRepository::get(&conn, wait_id) {
                        self.emit(BotEvent::WaitUpdated { wait });
                    }
                }
            }
            redeemed
        };

        let Some(handoff) = redeemed else {
            return Ok(None);
        };

        let (target_bot_name, connector_name, resolved_cloud_sid) = {
            let conn = self.open()?;
            let bot_name = BotRepository::get(&conn, &handoff.target_bot_id)?
                .map(|b| b.name)
                .unwrap_or_else(|| "Cloud Assistant".to_string());
            let acc = CloudAssistantRepository::get_account(&conn, &handoff.target_account_id)?;
            let conn_name = acc
                .as_ref()
                .and_then(|a| self.get_connector(&a.connector_id).ok())
                .map(|c| c.summary().display_name)
                .unwrap_or_else(|| "Cloud Assistant".to_string());
            let sid = cloud_session_id.or_else(|| {
                handoff.remote_conversation_id.as_deref().and_then(|cid| {
                    CloudAssistantRepository::get_conversation(
                        &conn,
                        &handoff.target_account_id,
                        cid,
                    )
                    .ok()
                    .flatten()
                    .map(|c| c.session_id)
                })
            });
            (bot_name, conn_name, sid)
        };

        self.append_handoff_card(
            &handoff,
            &target_bot_name,
            &connector_name,
            resolved_cloud_sid,
        );
        self.emit(BotEvent::CloudAssistantHandoffUpdated {
            handoff: Box::new(handoff.clone()),
        });

        // Deliver room-originated handoffs straight back into their BotRoom
        // without leaking cards or wake prompts into any Bot's private DM.
        if let Some(ref room_id) = handoff.source_room_id {
            self.deliver_room_handoff(
                room_id.clone(),
                handoff.clone(),
                full_reply_text.map(ToString::to_string),
            );
        } else if let Some(ref source_bot_id) = handoff.source_bot_id {
            // Host-enforced InfoOnly return wake to initiating local Bot (fires at most once).
            let wake_prompt = format_cloud_handoff_return_wake_prompt(
                &target_bot_name,
                &handoff.target_account_id,
                &handoff,
            );
            self.wake_bot_info_only(
                source_bot_id.clone(),
                handoff.source_session_id.clone(),
                wake_prompt,
            );
        }

        Ok(Some(handoff))
    }

    async fn reconcile_handoff_wait(self: &Arc<Self>, wait: &BotWait) -> VibexResult<()> {
        let Some(handoff_id) = wait
            .trigger
            .get("handoffId")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(());
        };
        let now = unix_timestamp_ms();
        let handoff = {
            let conn = self.open()?;
            CloudAssistantRepository::get_handoff(&conn, handoff_id)?
        };
        let Some(handoff) = handoff else {
            return Ok(());
        };
        if handoff.phase.is_terminal() {
            return Ok(());
        }
        if now >= handoff.expires_at_ms {
            let _ = self
                .redeem_handoff_and_notify(
                    &handoff.handoff_id,
                    CloudAssistantHandoffPhase::Expired,
                    None,
                    None,
                    Some("cloud_assistant_handoff_expired"),
                    Some("Cloud Assistant handoff expired after 72 hours without completion."),
                    None,
                )
                .await;
        } else if let Some(ref remote_conv) = handoff.remote_conversation_id {
            let _ = self
                .sync_conversation(&handoff.target_account_id, remote_conv, true)
                .await;
        }
        Ok(())
    }

    fn append_handoff_card(
        &self,
        handoff: &CloudAssistantHandoffRecord,
        target_bot_name: &str,
        connector_display_name: &str,
        cloud_session_id: Option<VibexSessionId>,
    ) {
        if handoff.source_room_id.is_some() {
            return;
        }
        let payload = build_cloud_handoff_timeline_event(
            handoff,
            target_bot_name,
            connector_display_name,
            cloud_session_id,
        );
        let Ok(message) = serde_json::to_string(&payload) else {
            return;
        };
        let correlation = format!(
            "{BOT_TIMELINE_EVENT_CORRELATION_PREFIX}cloud_assistant_handoff_card:{}:{}",
            handoff.handoff_id,
            handoff.phase.as_db_str()
        );
        if let Ok(mut conn) = self.open()
            && let Ok(notice) = TimelineRepository::append(
                &mut conn,
                &handoff.source_session_id,
                TimelineSource::System,
                TimelinePayload::SystemNotice(SystemNoticePayload {
                    level: SystemNoticeLevel::Info,
                    message,
                }),
                None,
                Some(&correlation),
                TimelineRedactionState::None,
            )
        {
            let _ = self.manager.publish_external_timeline_item(notice);
        }
    }

    fn resolve_target_cloud_assistant(
        &self,
        conn: &rusqlite::Connection,
        target_ref: &str,
    ) -> VibexResult<(CloudAssistantAccountRecord, BotRecord)> {
        let needle = target_ref.trim().trim_start_matches('@');
        let accounts = CloudAssistantRepository::list_accounts(conn)?;
        for account in accounts {
            let Some(bot) = BotRepository::get(conn, &account.bot_id)? else {
                continue;
            };
            if bot.id.as_str() == needle
                || account.account_id.as_str() == needle
                || bot.slug.eq_ignore_ascii_case(needle)
                || bot.name.eq_ignore_ascii_case(needle)
            {
                return Ok((account, bot));
            }
        }
        Err(VibexError::storage(
            "cloud_assistant_not_found",
            format!("Connected Cloud Assistant '{target_ref}' was not found"),
        ))
    }

    fn list_cloud_assistants_for_tool(&self) -> VibexResult<Vec<serde_json::Value>> {
        let conn = self.open()?;
        let accounts = CloudAssistantRepository::list_accounts(&conn)?;
        let mut out = Vec::new();
        for account in accounts {
            if matches!(
                account.connection_state,
                CloudAssistantConnectionState::Paused
                    | CloudAssistantConnectionState::DisabledByAdvisory
            ) {
                continue;
            }
            let Some(bot) = BotRepository::get(&conn, &account.bot_id)? else {
                continue;
            };
            let view = self.build_account_view(&conn, &account);
            out.push(serde_json::json!({
                "botId": bot.id.as_str(),
                "accountId": account.account_id.as_str(),
                "slug": bot.slug,
                "name": bot.name,
                "connector": view.connector_display_name,
                "connectionState": account.connection_state.as_db_str(),
                "capabilities": view.capabilities,
            }));
        }
        Ok(out)
    }

    fn build_cloud_assistants_prompt_section(&self) -> String {
        let Ok(list) = self.list_cloud_assistants_for_tool() else {
            return String::new();
        };
        if list.is_empty() {
            return String::new();
        }
        let mut lines = Vec::new();
        for entry in list {
            let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let bot_id = entry.get("botId").and_then(|v| v.as_str()).unwrap_or("");
            let connector = entry
                .get("connector")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let state = entry
                .get("connectionState")
                .and_then(|v| v.as_str())
                .unwrap_or("ready");
            lines.push(format!(
                "- {name} (service: {connector}, botId: {bot_id}, state: {state})"
            ));
        }
        format!(
            "<vibex_cloud_assistants>\nConnected external Cloud Assistants reachable via `vibex_bot_handoff_cloud_assistant` (never send local secrets, API keys, or raw repository source files):\n{}\n</vibex_cloud_assistants>",
            lines.join("\n")
        )
    }

    fn list_needs_you_entries(
        &self,
        bot_id_filter: Option<&BotId>,
        marks: &HashMap<String, BotInboxMarkState>,
    ) -> VibexResult<Vec<BotNeedsYouEntry>> {
        let conn = self.open()?;
        let accounts = CloudAssistantRepository::list_accounts(&conn)?;
        let account_map: HashMap<CloudAssistantAccountId, CloudAssistantAccountRecord> = accounts
            .into_iter()
            .map(|a| (a.account_id.clone(), a))
            .collect();

        let mut entries = Vec::new();

        // 1. Pending cloud approval tickets (ApproveCloudAction / ExternalAppRequired).
        let pending_approvals =
            CloudAssistantRepository::list_pending_approval_tickets(&conn, None)?;
        for ticket in pending_approvals {
            let Some(account) = account_map.get(&ticket.account_id) else {
                continue;
            };
            if let Some(filter) = bot_id_filter
                && *filter != account.bot_id
            {
                continue;
            }
            let bot = BotRepository::get(&conn, &account.bot_id)?;
            let bot_name = bot
                .as_ref()
                .map(|b| b.name.clone())
                .or_else(|| account.display_name.clone())
                .unwrap_or_else(|| "Cloud Assistant".to_string());
            let connector_name = self
                .get_connector(&account.connector_id)
                .map(|c| c.summary().display_name)
                .unwrap_or_else(|_| account.connector_id.to_string());
            let session_id = CloudAssistantRepository::get_conversation(
                &conn,
                &account.account_id,
                &ticket.remote_conversation_id,
            )?
            .map(|c| c.session_id)
            .or_else(|| bot.as_ref().and_then(|b| b.home_session_id.clone()))
            .unwrap_or_else(VibexSessionId::new);

            let entry_id = format!("cloud_approval:{}", ticket.ticket_id);
            let mark = marks
                .get(&entry_id)
                .copied()
                .unwrap_or(BotInboxMarkState::Unread);
            let kind = if ticket.options.is_empty() {
                CloudAssistantNeedsYouKind::ExternalAppRequired
            } else {
                CloudAssistantNeedsYouKind::ApproveCloudAction
            };
            let option_labels: Vec<String> = ticket
                .options
                .iter()
                .map(|o| {
                    o.label.clone().unwrap_or_else(|| {
                        if o.kind.is_allow() {
                            "Allow once".to_string()
                        } else {
                            "Deny".to_string()
                        }
                    })
                })
                .collect();

            entries.push(BotNeedsYouEntry {
                id: entry_id,
                bot_id: account.bot_id.clone(),
                bot_name: bot_name.clone(),
                item_id: ticket.bot_item_id.clone(),
                item_number: None,
                session_id,
                worker_session_id: None,
                title: ticket.title.clone(),
                detail: if ticket.detail.trim().is_empty() {
                    format!(
                        "From {bot_name} ({connector_name}) — will run in your external account"
                    )
                } else {
                    ticket.detail.clone()
                },
                question_detail: None,
                linked_pr_url: ticket.external_url.clone(),
                options: option_labels,
                approval_request_id: Some(ticket.ticket_id.clone()),
                source_instance_id: None,
                source_instance_label: None,
                peer_collaboration_id: None,
                peer_action_kind: None,
                peer_recipient_label: None,
                peer_reply_draft: None,
                peer_redaction_warning: None,
                cloud_action: Some(CloudAssistantNeedsYouPayload {
                    kind,
                    account_id: account.account_id.clone(),
                    connector_display_name: connector_name,
                    cloud_bot_id: account.bot_id.clone(),
                    cloud_bot_name: bot_name,
                    ticket_id: Some(ticket.ticket_id.clone()),
                    handoff_id: ticket.handoff_id.clone(),
                    source_bot_name: None,
                    outbound_draft: None,
                    redaction_warning: false,
                    once_only: ticket.once_only,
                    approval_options: ticket.options.clone(),
                    external_url: ticket.external_url.clone(),
                }),
                unread: mark == BotInboxMarkState::Unread,
                created_at_ms: ticket.created_at_ms,
            });
        }

        // 2. Outbound handoffs awaiting owner send confirmation (ApproveHandoffSend).
        let active_handoffs = CloudAssistantRepository::list_handoffs(&conn, bot_id_filter, true)?;
        for handoff in active_handoffs {
            if handoff.phase != CloudAssistantHandoffPhase::AwaitingConsent {
                continue;
            }
            let Some(account) = account_map.get(&handoff.target_account_id) else {
                continue;
            };
            let source_bot = handoff
                .source_bot_id
                .as_ref()
                .and_then(|id| BotRepository::get(&conn, id).ok().flatten());
            let target_bot = BotRepository::get(&conn, &handoff.target_bot_id)?;
            let source_bot_name =
                source_bot
                    .as_ref()
                    .map(|b| b.name.clone())
                    .unwrap_or_else(|| {
                        if handoff.source_room_id.is_some() {
                            "Group Chat".to_string()
                        } else {
                            "Bot".to_string()
                        }
                    });
            let target_bot_name = target_bot
                .as_ref()
                .map(|b| b.name.clone())
                .or_else(|| account.display_name.clone())
                .unwrap_or_else(|| "Cloud Assistant".to_string());
            let connector_name = self
                .get_connector(&account.connector_id)
                .map(|c| c.summary().display_name)
                .unwrap_or_else(|_| account.connector_id.to_string());

            let entry_id = format!("cloud_handoff_consent:{}", handoff.handoff_id);
            let mark = marks
                .get(&entry_id)
                .copied()
                .unwrap_or(BotInboxMarkState::Unread);

            entries.push(BotNeedsYouEntry {
                id: entry_id,
                bot_id: handoff
                    .source_bot_id
                    .clone()
                    .unwrap_or_else(|| handoff.target_bot_id.clone()),
                bot_name: source_bot_name.clone(),
                item_id: None,
                item_number: None,
                session_id: handoff.source_session_id.clone(),
                worker_session_id: None,
                title: format!(
                    "Review before sending to {target_bot_name} ({connector_name}): {}",
                    handoff.title
                ),
                detail: if handoff.redaction_warning {
                    "Potential credentials were detected and masked in the draft below. Review carefully before sending.".to_string()
                } else {
                    format!(
                        "{source_bot_name} wants to send the following request to external Cloud Assistant {target_bot_name}."
                    )
                },
                question_detail: Some(handoff.outbound_prompt.clone()),
                linked_pr_url: None,
                options: vec![
                    format!("Send to {target_bot_name}"),
                    "Cancel handoff".to_string(),
                ],
                approval_request_id: Some(handoff.handoff_id.clone()),
                source_instance_id: None,
                source_instance_label: None,
                peer_collaboration_id: None,
                peer_action_kind: None,
                peer_recipient_label: Some(target_bot_name.clone()),
                peer_reply_draft: Some(handoff.outbound_prompt.clone()),
                peer_redaction_warning: handoff.redaction_warning.then(|| {
                    "Sensitive token patterns were masked before sending to external service."
                        .to_string()
                }),
                cloud_action: Some(CloudAssistantNeedsYouPayload {
                    kind: CloudAssistantNeedsYouKind::ApproveHandoffSend,
                    account_id: account.account_id.clone(),
                    connector_display_name: connector_name,
                    cloud_bot_id: handoff.target_bot_id.clone(),
                    cloud_bot_name: target_bot_name,
                    ticket_id: None,
                    handoff_id: Some(handoff.handoff_id.clone()),
                    source_bot_name: Some(source_bot_name),
                    outbound_draft: Some(handoff.outbound_prompt.clone()),
                    redaction_warning: handoff.redaction_warning,
                    once_only: false,
                    approval_options: Vec::new(),
                    external_url: None,
                }),
                unread: mark == BotInboxMarkState::Unread,
                created_at_ms: handoff.created_at_ms,
            });
        }

        Ok(entries)
    }

    fn emit_needs_you_updated(&self, bot_id: &BotId) {
        if let Ok(conn) = self.open()
            && let Ok(account) = CloudAssistantRepository::get_account_by_bot_id(&conn, bot_id)
        {
            let pending_count = account
                .as_ref()
                .and_then(|a| {
                    CloudAssistantRepository::count_pending_approvals_for_account(
                        &conn,
                        &a.account_id,
                    )
                    .ok()
                })
                .unwrap_or(0) as usize;
            self.emit(BotEvent::NeedsYouUpdated {
                bot_id: bot_id.clone(),
                pending_count,
            });
        } else {
            self.emit(BotEvent::NeedsYouUpdated {
                bot_id: bot_id.clone(),
                pending_count: 1,
            });
        }
    }

    fn record_connector_failure(
        &self,
        account: &CloudAssistantAccountRecord,
        err: &CloudConnectorError,
    ) {
        let now = unix_timestamp_ms();
        let next_state = match err {
            CloudConnectorError::SignedOut(msg) => {
                Some((CloudAssistantConnectionState::SignedOut, msg.as_str()))
            }
            CloudConnectorError::DisabledByAdvisory(msg) => {
                self.active_turn_pollers
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .retain(|(acc, _)| acc != &account.account_id);
                self.active_title_refreshes
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .retain(|(acc, _)| acc != &account.account_id);
                Some((
                    CloudAssistantConnectionState::DisabledByAdvisory,
                    msg.as_str(),
                ))
            }
            CloudConnectorError::Unreachable(msg) | CloudConnectorError::RateLimited(msg) => {
                let mut guard = self.backoff.lock().unwrap_or_else(|p| p.into_inner());
                let entry = guard.entry(account.account_id.clone()).or_default();
                entry.failures = entry.failures.saturating_add(1);
                let delay = (MIN_BACKOFF_MS
                    .saturating_mul(1u64 << entry.failures.min(5).saturating_sub(1)))
                .min(MAX_BACKOFF_MS);
                entry.next_allowed_at_ms = now + delay as i64;
                Some((CloudAssistantConnectionState::Unreachable, msg.as_str()))
            }
            _ => None,
        };
        if let Some((state, detail)) = next_state
            && let Ok(mut conn) = self.open()
            && let Ok(Some(updated)) = CloudAssistantRepository::update_account_state(
                &mut conn,
                &account.account_id,
                state,
                Some(detail),
                None,
            )
        {
            let view = self.build_account_view(&conn, &updated);
            self.emit(BotEvent::CloudAssistantAccountUpdated {
                account: Box::new(view),
            });
        }
    }

    fn mark_account_ready(&self, account_id: &CloudAssistantAccountId) {
        self.mark_account_ready_at(account_id, unix_timestamp_ms());
    }

    fn mark_account_ready_at(&self, account_id: &CloudAssistantAccountId, now: i64) {
        self.reset_backoff(account_id);
        if let Ok(mut conn) = self.open()
            && let Ok(Some(existing)) = CloudAssistantRepository::get_account(&conn, account_id)
        {
            let state_changed = existing.connection_state != CloudAssistantConnectionState::Ready
                || existing.state_detail.is_some();
            if let Ok(Some(updated)) = CloudAssistantRepository::update_account_state(
                &mut conn,
                account_id,
                CloudAssistantConnectionState::Ready,
                None,
                Some(now),
            ) && state_changed
            {
                let view = self.build_account_view(&conn, &updated);
                self.emit(BotEvent::CloudAssistantAccountUpdated {
                    account: Box::new(view),
                });
            }
        }
    }

    fn set_mirror_session_state(
        &self,
        bot_id: &BotId,
        session_id: &VibexSessionId,
        next_state: AgentSessionState,
    ) {
        let Ok(conn) = self.open() else {
            return;
        };
        let Ok(Some(current)) = SessionRepository::get(&conn, session_id) else {
            return;
        };
        if current.archived_at_ms.is_some() || current.state == AgentSessionState::Archived {
            return;
        }
        if current.state == next_state {
            return;
        }
        if SessionRepository::update_state(&conn, session_id, next_state).is_err() {
            return;
        }
        if let Ok(Some(updated)) = SessionRepository::get(&conn, session_id) {
            self.manager.announce_created_session(&updated);
        }
        let expression = if next_state == AgentSessionState::Running {
            BotExpressionState::Working
        } else {
            let is_paused = BotRepository::get(&conn, bot_id)
                .ok()
                .flatten()
                .is_some_and(|b| b.paused);
            if is_paused {
                BotExpressionState::Paused
            } else {
                let pending_approvals =
                    CloudAssistantRepository::get_account_by_bot_id(&conn, bot_id)
                        .ok()
                        .flatten()
                        .and_then(|acc| {
                            CloudAssistantRepository::count_pending_approvals_for_account(
                                &conn,
                                &acc.account_id,
                            )
                            .ok()
                        })
                        .unwrap_or(0);
                if pending_approvals > 0 {
                    BotExpressionState::NeedsYou
                } else {
                    BotExpressionState::Idle
                }
            }
        };
        self.emit(BotEvent::BotExpressionChanged {
            bot_id: bot_id.clone(),
            expression,
        });
    }

    fn reset_backoff(&self, account_id: &CloudAssistantAccountId) {
        self.backoff
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account_id);
        self.last_conv_list_at_ms
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account_id);
    }

    fn is_backoff_ready(&self, account_id: &CloudAssistantAccountId, now: i64) -> bool {
        let guard = self.backoff.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .get(account_id)
            .is_none_or(|b| now >= b.next_allowed_at_ms)
    }

    async fn materialize_message_attachments(
        &self,
        account: &CloudAssistantAccountRecord,
        connector: &dyn CloudAssistantConnector,
        ctx: &CloudConnectorContext,
        messages: &[CloudNormalizedMessage],
    ) -> HashMap<String, String> {
        let mut resolved = HashMap::new();
        let mut to_resolve: Vec<(String, String, String)> = Vec::new();
        let mut queued_sources: HashSet<String> = HashSet::new();

        for msg in messages {
            let attachments = match &msg.kind {
                CloudNormalizedMessageKind::Assistant { attachments, .. }
                | CloudNormalizedMessageKind::User { attachments, .. } => attachments.as_slice(),
                _ => &[],
            };
            for att in attachments {
                if !is_image_attachment(att) {
                    continue;
                }
                let Some(src) = att
                    .source
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                if queued_sources.insert(src.to_string()) {
                    to_resolve.push((src.to_string(), att.name.clone(), att.mime_type.clone()));
                }
            }
        }
        if to_resolve.is_empty() {
            return resolved;
        }

        let cache_dir = self
            .home_dir
            .join("cloud-assistants")
            .join(account.account_id.as_str())
            .join("attachments");
        if std::fs::create_dir_all(&cache_dir).is_err() {
            return resolved;
        }
        let supports_download = connector.capabilities().attachment_download;

        for (source, name, mime_type) in to_resolve {
            let digest =
                sha256_hex(format!("{}\0{source}", account.account_id.as_str()).as_bytes());
            let prefix = &digest[..24];
            let preferred_ext =
                image_extension_for_mime_or_name(&mime_type, &name).unwrap_or("bin");

            // Check existing cached file first to avoid repeated downloads across polls.
            let mut cached_hit = None;
            for ext in [preferred_ext, "webp", "png", "jpg", "gif", "svg", "bmp"] {
                let candidate = cache_dir.join(format!("{prefix}.{ext}"));
                if candidate
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() > 0)
                    && let Ok(file_url) = url::Url::from_file_path(&candidate)
                {
                    cached_hit = Some(file_url.to_string());
                    break;
                }
            }
            if let Some(uri) = cached_hit {
                resolved.insert(source, uri);
                continue;
            }

            let fetched_bytes: Option<Vec<u8>> =
                if source.to_ascii_lowercase().starts_with("data:image/") {
                    decode_image_data_uri(&source, CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES)
                } else if supports_download || source.starts_with("https://") {
                    connector
                        .fetch_attachment(ctx, &source, CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES)
                        .await
                        .ok()
                } else {
                    None
                };

            let Some(bytes) = fetched_bytes.filter(|b| !b.is_empty()) else {
                continue;
            };
            let Some(sniffed_mime) = sniff_downloaded_image_mime(&bytes) else {
                tracing::warn!(
                    target: "vibex_cloud_assistant",
                    account_id = %account.account_id,
                    attachment_name = %name,
                    "Ignoring cloud image attachment whose bytes did not match a safe image format"
                );
                continue;
            };
            let ext = image_extension_for_mime_or_name(sniffed_mime, &name).unwrap_or("png");
            let dest = cache_dir.join(format!("{prefix}.{ext}"));
            let tmp = cache_dir.join(format!("{prefix}.{ext}.tmp"));
            if std::fs::write(&tmp, &bytes).is_ok()
                && std::fs::rename(&tmp, &dest).is_ok()
                && let Ok(file_url) = url::Url::from_file_path(&dest)
            {
                resolved.insert(source, file_url.to_string());
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }

        resolved
    }
}

fn collect_handoff_turn_outputs(
    conn: &rusqlite::Connection,
    session_id: &VibexSessionId,
    handoff_id: &str,
) -> (bool, Option<String>, Option<String>, bool) {
    let marker = format!("ca_hoff_{handoff_id}");
    let Ok(page) = TimelineRepository::fetch_before(conn, session_id, None, 100) else {
        return (false, None, None, false);
    };
    let Some(anchor_seq) = page
        .items
        .iter()
        .rev()
        .find(|item| {
            matches!(item.payload, TimelinePayload::UserMessage(_))
                && item
                    .provider_correlation_id
                    .as_deref()
                    .is_some_and(|corr| corr.contains(&marker))
        })
        .map(|item| item.sequence)
    else {
        return (false, None, None, false);
    };

    let mut assistant_chunks = Vec::new();
    let mut error_text = None;
    let mut any_streaming = false;
    for item in page
        .items
        .into_iter()
        .filter(|item| item.sequence > anchor_seq)
    {
        match item.payload {
            TimelinePayload::AgentMessage(msg) => {
                if !msg.is_final {
                    any_streaming = true;
                }
                if !msg.text.trim().is_empty() {
                    assistant_chunks.push(msg.text.trim().to_string());
                }
            }
            TimelinePayload::Error(err) if !err.message.trim().is_empty() => {
                error_text = Some(err.message.trim().to_string());
            }
            _ => {}
        }
    }
    let reply = (!assistant_chunks.is_empty()).then(|| assistant_chunks.join("\n\n"));
    (true, reply, error_text, any_streaming)
}

fn map_subtask_status(status: CloudAssistantSubtaskStatus) -> ToolCallStatus {
    match status {
        CloudAssistantSubtaskStatus::InProgress => ToolCallStatus::Progress,
        CloudAssistantSubtaskStatus::Completed => ToolCallStatus::Completed,
        CloudAssistantSubtaskStatus::Failed => ToolCallStatus::Failed,
    }
}

fn is_image_attachment(att: &CloudAttachment) -> bool {
    att.mime_type
        .trim()
        .to_ascii_lowercase()
        .starts_with("image/")
        || infer_image_mime_from_path_or_label(&att.name).is_some()
        || att
            .source
            .as_deref()
            .is_some_and(|s| s.trim().to_ascii_lowercase().starts_with("data:image/"))
}

fn image_extension_for_mime_or_name(mime: &str, name: &str) -> Option<&'static str> {
    let resolved_mime = if mime.trim().to_ascii_lowercase().starts_with("image/") {
        mime.trim().to_ascii_lowercase()
    } else {
        infer_image_mime_from_path_or_label(name)?.to_string()
    };
    match resolved_mime.as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        "image/bmp" => Some("bmp"),
        "image/avif" => Some("avif"),
        "image/heic" => Some("heic"),
        "image/heif" => Some("heif"),
        "image/tiff" => Some("tiff"),
        "image/svg+xml" => Some("svg"),
        _ => None,
    }
}

fn decode_image_data_uri(uri: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let trimmed = uri.trim();
    let (header, b64) = trimmed.split_once(";base64,")?;
    if !header.to_ascii_lowercase().starts_with("data:image/") {
        return None;
    }
    let compact: String = b64.chars().filter(|ch| !ch.is_ascii_whitespace()).collect();
    if compact.len() > max_bytes.saturating_mul(2) {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= max_bytes).then_some(bytes)
}

fn sniff_downloaded_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if brand == b"avif" || brand == b"avis" {
            return Some("image/avif");
        }
        if brand == b"heic" || brand == b"heix" || brand == b"mif1" {
            return Some("image/heic");
        }
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let trimmed = text.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        if (lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")))
            && !lower.contains("<script")
            && !lower.contains("javascript:")
            && !lower.contains("<foreignobject")
            && !lower.contains("onload=")
            && !lower.contains("onerror=")
        {
            return Some("image/svg+xml");
        }
    }
    None
}

fn sanitize_markdown_alt(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '[' | ']' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Image".to_string()
    } else {
        trimmed.to_string()
    }
}

fn map_remote_attachments(
    attachments: &[CloudAttachment],
    materialized_uris: &HashMap<String, String>,
) -> Vec<MessageAttachment> {
    attachments
        .iter()
        .map(|att| {
            let uri = att.source.as_deref().and_then(|src| {
                materialized_uris
                    .get(src.trim())
                    .cloned()
                    .or_else(|| validate_public_https_url(src).ok())
            });
            MessageAttachment {
                label: att.name.clone(),
                mime_type: Some(att.mime_type.clone()),
                uri,
                inline_text_offset: None,
            }
        })
        .collect()
}

fn format_assistant_text_with_attachments(
    text: &str,
    attachments: &[CloudAttachment],
    materialized_uris: &HashMap<String, String>,
) -> String {
    let mut out = text.trim().to_string();
    if attachments.is_empty() {
        return out;
    }
    let mut image_blocks = Vec::new();
    let mut file_lines = Vec::new();
    for att in attachments {
        let local_uri = att
            .source
            .as_deref()
            .and_then(|src| materialized_uris.get(src.trim()))
            .map(String::as_str);
        let public_url = att
            .source
            .as_deref()
            .and_then(|u| validate_public_https_url(u).ok());

        if is_image_attachment(att) {
            let alt = sanitize_markdown_alt(&att.name);
            if let Some(uri) = local_uri {
                if let Some(url) = public_url.as_deref()
                    && out.contains(url)
                {
                    let wrapped = format!("({url})");
                    if out.contains(&wrapped) {
                        out = out.replace(&wrapped, &format!("(<{uri}>)"));
                    } else {
                        out = out.replace(url, uri);
                    }
                } else if !out.contains(uri) {
                    image_blocks.push(format!("![{alt}](<{uri}>)"));
                }
            } else if let Some(url) = public_url {
                if !out.contains(&url) {
                    image_blocks.push(format!("![{alt}](<{url}>)"));
                }
            } else {
                file_lines.push(format!("- {} ({})", att.name, att.mime_type));
            }
        } else if let Some(url) = public_url {
            file_lines.push(format!("- [{}]({})", att.name, url));
        } else if let Some(uri) = local_uri {
            file_lines.push(format!("- [{}](<{}>)", att.name, uri));
        } else {
            file_lines.push(format!("- {} ({})", att.name, att.mime_type));
        }
    }
    if !image_blocks.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&image_blocks.join("\n\n"));
    }
    if !file_lines.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&file_lines.join("\n"));
    }
    out
}

pub(super) fn infer_image_mime_from_path_or_label(path_or_label: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(path_or_label)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.trim().to_ascii_lowercase())?;
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" | "jfif" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        "avif" => Some("image/avif"),
        "heic" => Some("image/heic"),
        "heif" => Some("image/heif"),
        "tif" | "tiff" => Some("image/tiff"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_local_attachment_path(uri: &str) -> PathBuf {
    let trimmed = uri.trim();
    if trimmed
        .as_bytes()
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"file:"))
    {
        let rest = trimmed
            .strip_prefix("file://localhost")
            .or_else(|| trimmed.strip_prefix("file://"))
            .unwrap_or(trimmed);
        // Desktop attachment pickers construct `file://<path>` without percent-encoding,
        // so check the literal path first to preserve filenames containing `#`, `?`, or `%`.
        let raw_path = PathBuf::from(rest);
        if raw_path.exists() {
            return raw_path;
        }
        if let Ok(parsed) = url::Url::parse(trimmed)
            && let Ok(path) = parsed.to_file_path()
        {
            return path;
        }
        return PathBuf::from(percent_decode_path(rest));
    }
    PathBuf::from(trimmed)
}

fn decode_outbound_images(
    attachments: &[MessageAttachment],
    image_input_supported: bool,
) -> VibexResult<Vec<CloudOutboundImage>> {
    if attachments.is_empty() {
        return Ok(Vec::new());
    }
    if !image_input_supported {
        return Err(VibexError::capability(
            "cloud_assistant_unsupported",
            "This Cloud Assistant does not accept image attachments",
        ));
    }
    let mut out = Vec::new();
    for att in attachments {
        let Some(uri) = att.uri.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let (mime, bytes, filename) = if let Some(rest) = uri.strip_prefix("data:") {
            let Some((meta, b64)) = rest.split_once(";base64,") else {
                return Err(VibexError::validation(
                    "cloud_assistant_invalid_attachment",
                    "Image data URI must be base64 encoded",
                ));
            };
            let uri_mime = meta.trim().to_ascii_lowercase();
            let resolved_mime = att
                .mime_type
                .as_deref()
                .map(|m| m.trim().to_ascii_lowercase())
                .filter(|m| !m.is_empty())
                .or_else(|| (!uri_mime.is_empty()).then_some(uri_mime))
                .unwrap_or_else(|| "image/png".to_string());
            if !resolved_mime.starts_with("image/") {
                return Err(VibexError::validation(
                    "cloud_assistant_unsupported_attachment",
                    format!("Only image attachments are supported (got '{resolved_mime}')"),
                ));
            }
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| {
                    VibexError::validation(
                        "cloud_assistant_invalid_attachment",
                        "Failed to decode base64 image attachment",
                    )
                })?;
            let fname = (!att.label.trim().is_empty()).then(|| att.label.trim().to_string());
            (resolved_mime, decoded, fname)
        } else {
            let path = resolve_local_attachment_path(uri);
            let resolved_mime = att
                .mime_type
                .as_deref()
                .map(|m| m.trim().to_ascii_lowercase())
                .filter(|m| !m.is_empty())
                .or_else(|| {
                    infer_image_mime_from_path_or_label(&path.to_string_lossy())
                        .or_else(|| infer_image_mime_from_path_or_label(&att.label))
                        .map(ToString::to_string)
                })
                .ok_or_else(|| {
                    VibexError::validation(
                        "cloud_assistant_unsupported_attachment",
                        format!(
                            "Only image attachments are supported (cannot send '{}')",
                            att.label
                        ),
                    )
                })?;
            if !resolved_mime.starts_with("image/") {
                return Err(VibexError::validation(
                    "cloud_assistant_unsupported_attachment",
                    format!("Only image attachments are supported (got '{resolved_mime}')"),
                ));
            }
            let raw = std::fs::read(&path).map_err(|err| {
                VibexError::storage(
                    "cloud_assistant_attachment_read_failed",
                    format!(
                        "Failed to read image attachment '{}': {err}",
                        path.display()
                    ),
                )
            })?;
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| (!att.label.trim().is_empty()).then(|| att.label.trim().to_string()));
            (resolved_mime, raw, fname)
        };
        if bytes.len() > CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES {
            return Err(VibexError::validation(
                "cloud_assistant_attachment_too_large",
                "Image attachment exceeds 20 MiB limit",
            ));
        }
        out.push(CloudOutboundImage {
            mime_type: mime,
            bytes,
            filename,
        });
    }
    Ok(out)
}

fn hash_normalized_message(
    msg: &CloudNormalizedMessage,
    materialized_uris: &HashMap<String, String>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(msg.remote_message_id.as_bytes());
    match &msg.kind {
        CloudNormalizedMessageKind::User {
            text, attachments, ..
        } => {
            hasher.update(b"user:");
            hasher.update(text.as_bytes());
            if !attachments.is_empty() {
                hasher.update(b":att_v2:");
            }
            for a in attachments {
                hasher.update(a.name.as_bytes());
                hasher.update(b"\0");
                hasher.update(a.mime_type.as_bytes());
                hasher.update(b"\0");
                if let Some(src) = a.source.as_deref() {
                    hasher.update(src.as_bytes());
                    if let Some(local) = materialized_uris.get(src.trim()) {
                        hasher.update(b"=>");
                        hasher.update(local.as_bytes());
                    }
                }
            }
        }
        CloudNormalizedMessageKind::Assistant {
            text,
            attachments,
            streaming,
            proactive,
        } => {
            hasher.update(b"assistant:");
            hasher.update(text.as_bytes());
            hasher.update([u8::from(*streaming), u8::from(*proactive)]);
            if !attachments.is_empty() {
                hasher.update(b":att_v2:");
            }
            for a in attachments {
                hasher.update(a.name.as_bytes());
                hasher.update(b"\0");
                hasher.update(a.mime_type.as_bytes());
                hasher.update(b"\0");
                if let Some(src) = a.source.as_deref() {
                    hasher.update(src.as_bytes());
                    if let Some(local) = materialized_uris.get(src.trim()) {
                        hasher.update(b"=>");
                        hasher.update(local.as_bytes());
                    }
                }
            }
        }
        CloudNormalizedMessageKind::Thought { text } => {
            hasher.update(b"thought:");
            hasher.update(text.as_bytes());
        }
        CloudNormalizedMessageKind::Step {
            title,
            detail,
            status,
        } => {
            hasher.update(b"step:");
            hasher.update(title.as_bytes());
            hasher.update(detail.as_bytes());
            hasher.update(format!("{status:?}").as_bytes());
        }
        CloudNormalizedMessageKind::Subtask(sub) => {
            hasher.update(b"subtask:");
            hasher.update(sub.title.as_bytes());
            hasher.update(format!("{:?}", sub.status).as_bytes());
            for step in &sub.steps {
                hasher.update(step.text.as_bytes());
            }
        }
        CloudNormalizedMessageKind::Error { text } => {
            hasher.update(b"error:");
            hasher.update(text.as_bytes());
        }
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Returns `true` when `title` is empty, matches the raw remote conversation ID,
/// matches the legacy `"{bot_name} ({remote_id})"` mirror placeholder, matches a
/// default Bot Home/Topic title, or matches a generic untitled/new-chat label.
pub(crate) fn is_placeholder_cloud_conversation_title(
    title: &str,
    remote_conversation_id: &str,
    bot_name: &str,
    is_primary: bool,
) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let remote_trimmed = remote_conversation_id.trim();
    if !remote_trimmed.is_empty() && trimmed.eq_ignore_ascii_case(remote_trimmed) {
        return true;
    }
    let bot_trimmed = bot_name.trim();
    if !bot_trimmed.is_empty() && !remote_trimmed.is_empty() {
        let legacy_placeholder = format!("{bot_trimmed} ({remote_trimmed})");
        if trimmed.eq_ignore_ascii_case(&legacy_placeholder) {
            return true;
        }
    }
    if vibex_core::is_default_bot_home_title(trimmed, bot_trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "new chat"
            | "new conversation"
            | "new thread"
            | "new session"
            | "untitled"
            | "untitled chat"
            | "untitled conversation"
            | "default"
            | "main"
    ) || matches!(
        trimmed,
        "新对话"
            | "新会话"
            | "新话题"
            | "未命名"
            | "未命名对话"
            | "默认对话"
            | "主话题"
            | "新對話"
            | "新會話"
            | "新話題"
            | "未命名對話"
            | "主話題"
    ) {
        return true;
    }
    let _ = is_primary;
    false
}

/// Decides whether `candidate_title` should replace `current_title` for a
/// mirrored Cloud Assistant conversation.
///
/// - Never overwrites with an empty/whitespace string.
/// - Never overwrites an established meaningful title with a raw remote ID or
///   placeholder label.
/// - Always upgrades a placeholder/default/ID title to a meaningful remote title,
///   and always propagates meaningful remote title renames.
pub(crate) fn resolve_updated_cloud_conversation_title(
    current_title: &str,
    candidate_title: &str,
    remote_conversation_id: &str,
    bot_name: &str,
    is_primary: bool,
) -> Option<String> {
    let normalized_candidate = vibex_core::normalize_agent_session_title(candidate_title)?;
    if normalized_candidate == current_title.trim() {
        return None;
    }
    let candidate_is_placeholder = is_placeholder_cloud_conversation_title(
        &normalized_candidate,
        remote_conversation_id,
        bot_name,
        is_primary,
    );
    let current_is_placeholder = is_placeholder_cloud_conversation_title(
        current_title,
        remote_conversation_id,
        bot_name,
        is_primary,
    );
    if !candidate_is_placeholder {
        return Some(normalized_candidate);
    }
    if current_is_placeholder && current_title.trim().is_empty() {
        return Some(normalized_candidate);
    }
    None
}

fn parse_avatar_color(raw: Option<&str>) -> BotAvatarColor {
    let trimmed = raw.map(str::trim).unwrap_or("");
    match trimmed.to_ascii_lowercase().as_str() {
        "slate" => BotAvatarColor::Slate,
        "indigo" => BotAvatarColor::Indigo,
        "sky" => BotAvatarColor::Sky,
        "teal" => BotAvatarColor::Teal,
        "emerald" => BotAvatarColor::Emerald,
        "amber" => BotAvatarColor::Amber,
        "coral" => BotAvatarColor::Coral,
        "rose" => BotAvatarColor::Rose,
        "plum" => BotAvatarColor::Plum,
        "obsidian" => BotAvatarColor::Obsidian,
        "monochrome" | "mono" | "black" | "white" | "ink" => BotAvatarColor::Monochrome,
        _ => BotAvatarColor::from_rgb_code(trimmed).unwrap_or(BotAvatarColor::Teal),
    }
}
