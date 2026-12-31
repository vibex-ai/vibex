use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, RwLock, mpsc, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;
use vibex_core::{
    AgentNotificationIntent, AgentNotificationKind, AgentSession, AgentSessionState, CorrelationId,
    CreateAgentSessionRequest, FetchTimelineRequest, ImActionId, ImBindingId, ImBindingStatus,
    ImBindingSummary, ImChannelConfig, ImChannelConfigEnvelope, ImChannelDraft, ImChannelId,
    ImChannelState, ImChannelStatus, ImChannelSummary, ImChannelTestReport, ImLarkTransport,
    ImMessageId, ImPairingCodeInfo, ImPairingId, ImPairingRequest, ImPairingScope, ImPrincipalId,
    ImPrincipalStatus, ImPrincipalSummary, ImSessionDefaults, MessageProvenance, PermissionRequest,
    PermissionRequestStatus, PermissionResolution, PermissionResponseKind,
    PermissionResponseOption, ResolvePermissionRequest, SendAgentMessageRequest, TimelineLiveEvent,
    TimelinePayload, VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};
use vibex_db::{
    ImActionRecord, ImActionRepository, ImApprovalCardRecord, ImApprovalCardRepository,
    ImAuditRecord, ImAuditRepository, ImBindingRecord, ImBindingRepository, ImChannelRecord,
    ImChannelRepository, ImChannelSecretRecord, ImChannelSecretRepository, ImMessageRecord,
    ImMessageRepository, ImPairingRecord, ImPairingRepository, ImPrincipalRecord,
    ImPrincipalRepository,
};

use crate::adapter::ImAdapter;
use crate::agent_port::ImAgentPort;
use crate::error::ImError;
use crate::i18n::ImLocale;
use crate::lag::LagRecovery;
use crate::lark::LarkAdapter;
use crate::limits::{InboundDecision, InboundKind, InboundLimiter};
use crate::outbox::{OutboundPriority, Outbox};
use crate::render;
use crate::telegram::TelegramAdapter;
use crate::types::{ImButton, ImChatType, ImInboundEvent, ImSentMessage, ImTarget};

const PAIRING_TTL_MS: i64 = 10 * 60 * 1000;
/// How long the delivered-message log is kept for debugging.
const MESSAGE_RETENTION_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// How long the audit trail is kept. Longer than the message log: it is what
/// answers "who approved this" after the fact.
const AUDIT_RETENTION_MS: i64 = 180 * 24 * 60 * 60 * 1000;
/// How often the retention sweep runs while the service is up.
const RETENTION_INTERVAL: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
const PAIRING_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Clone)]
pub struct ImChannelServiceConfig {
    pub db_path: PathBuf,
    pub home_dir: PathBuf,
    pub agent: Arc<dyn ImAgentPort>,
    /// Test-only override for the Telegram API root.
    pub telegram_api_base: Option<String>,
    /// Test-only override for the Lark API root.
    pub lark_api_base: Option<String>,
    pub locale: Option<String>,
}

pub struct ImChannelService {
    inner: Arc<Inner>,
}

#[path = "service_approvals.rs"]
mod approvals;
#[path = "service_commands.rs"]
mod commands;
#[path = "service_events.rs"]
mod events;
#[path = "service_live.rs"]
mod live;
#[path = "service_reactions.rs"]
mod reactions;

const NOOP_SESSIONS_CAPACITY: usize = 1_024;
const SESSION_CHOICES_CAPACITY: usize = 1_024;

/// Bounded set of sessions with FIFO/LRU eviction at `capacity` entries so
/// one-shot `fresh_routine_session` noop runs never leak unboundedly.
pub(super) struct BoundedSessionSet {
    entries: std::collections::HashSet<VibexSessionId>,
    order: std::collections::VecDeque<VibexSessionId>,
    capacity: usize,
}

impl BoundedSessionSet {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            entries: std::collections::HashSet::with_capacity(capacity.min(NOOP_SESSIONS_CAPACITY)),
            order: std::collections::VecDeque::with_capacity(capacity.min(NOOP_SESSIONS_CAPACITY)),
            capacity,
        }
    }

    pub(super) fn insert(&mut self, session_id: VibexSessionId) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.contains(&session_id) {
            if let Some(pos) = self
                .order
                .iter()
                .position(|existing| existing == &session_id)
            {
                self.order.remove(pos);
            }
            self.order.push_back(session_id);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(session_id.clone());
        self.entries.insert(session_id);
    }

    pub(super) fn remove(&mut self, session_id: &VibexSessionId) -> bool {
        if self.entries.remove(session_id) {
            if let Some(pos) = self
                .order
                .iter()
                .position(|existing| existing == session_id)
            {
                self.order.remove(pos);
            }
            true
        } else {
            false
        }
    }

    pub(super) fn contains(&self, session_id: &VibexSessionId) -> bool {
        self.entries.contains(session_id)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn queue_len(&self) -> usize {
        self.order.len()
    }
}

impl Default for BoundedSessionSet {
    fn default() -> Self {
        Self::new(NOOP_SESSIONS_CAPACITY)
    }
}

/// Bounded map of recent `/sessions` pick lists per principal with FIFO/LRU
/// eviction at `capacity` entries so inactive principals do not accumulate.
pub(super) struct BoundedChoiceMap {
    entries: HashMap<ImPrincipalId, Vec<VibexSessionId>>,
    order: std::collections::VecDeque<ImPrincipalId>,
    capacity: usize,
}

impl BoundedChoiceMap {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(capacity.min(SESSION_CHOICES_CAPACITY)),
            order: std::collections::VecDeque::with_capacity(
                capacity.min(SESSION_CHOICES_CAPACITY),
            ),
            capacity,
        }
    }

    pub(super) fn insert(&mut self, principal_id: ImPrincipalId, choices: Vec<VibexSessionId>) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.contains_key(&principal_id) {
            self.entries.insert(principal_id.clone(), choices);
            if let Some(pos) = self
                .order
                .iter()
                .position(|existing| existing == &principal_id)
            {
                self.order.remove(pos);
            }
            self.order.push_back(principal_id);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(principal_id.clone());
        self.entries.insert(principal_id, choices);
    }

    pub(super) fn get(&self, principal_id: &ImPrincipalId) -> Option<&Vec<VibexSessionId>> {
        self.entries.get(principal_id)
    }

    #[cfg(test)]
    pub(super) fn remove(&mut self, principal_id: &ImPrincipalId) -> Option<Vec<VibexSessionId>> {
        let removed = self.entries.remove(principal_id);
        if removed.is_some()
            && let Some(pos) = self
                .order
                .iter()
                .position(|existing| existing == principal_id)
        {
            self.order.remove(pos);
        }
        removed
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn queue_len(&self) -> usize {
        self.order.len()
    }
}

impl Default for BoundedChoiceMap {
    fn default() -> Self {
        Self::new(SESSION_CHOICES_CAPACITY)
    }
}

struct Inner {
    config: ImChannelServiceConfig,
    db_pool: vibex_db::DbConnectionPool,
    agent: Arc<dyn ImAgentPort>,
    channels: RwLock<HashMap<ImChannelId, Arc<ChannelRuntime>>>,
    statuses: RwLock<HashMap<ImChannelId, Arc<Mutex<ImChannelStatus>>>>,
    inbound_tx: mpsc::Sender<ImInboundEvent>,
    inbound_rx: AsyncMutex<Option<mpsc::Receiver<ImInboundEvent>>>,
    shutdown: watch::Sender<bool>,
    router_task: AsyncMutex<Option<JoinHandle<()>>>,
    event_task: AsyncMutex<Option<JoinHandle<()>>>,
    retention_task: AsyncMutex<Option<JoinHandle<()>>>,
    session_choices: Mutex<BoundedChoiceMap>,
    inbound_limiter: InboundLimiter,
    /// One live turn per binding, keyed by binding id.
    live_turns: Mutex<HashMap<ImBindingId, Arc<Mutex<live::LiveTurn>>>>,
    /// Chat messages recent prompts came from, so an Agent reaction can reach
    /// the message it answered.
    prompt_targets: Mutex<reactions::PromptTargets>,
    /// Coalesces recovery from a live subscription that fell behind.
    lag_recovery: LagRecovery,
    /// Sessions whose current Bot turn called `vibex_bot_noop` so final replies
    /// are suppressed from bound IM chats.
    noop_sessions: Mutex<BoundedSessionSet>,
    /// Deduplication keys (`"{binding_id}:{dedup_key}"`) for outbound Forge
    /// approval/cleanup cards so repeated offer updates never double-send.
    sent_forge_cards: Mutex<approvals::BoundedDedupRing>,
    plugin_transport: std::sync::OnceLock<Arc<dyn crate::PluginImTransport>>,
}

struct ChannelRuntime {
    adapter: Arc<dyn ImAdapter>,
    outbox: Outbox,
    task: JoinHandle<()>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Ok(mut task) = self.router_task.try_lock()
            && let Some(task) = task.take()
        {
            task.abort();
        }
        if let Ok(mut task) = self.event_task.try_lock()
            && let Some(task) = task.take()
        {
            task.abort();
        }
        if let Ok(channels) = self.channels.try_read() {
            for runtime in channels.values() {
                runtime.task.abort();
            }
        }
    }
}

impl ImChannelService {
    pub fn new(config: ImChannelServiceConfig) -> VibexResult<Self> {
        let db_pool = vibex_db::DbConnectionPool::new(&config.db_path);
        Self::with_pool(config, db_pool)
    }

    pub fn with_pool(
        config: ImChannelServiceConfig,
        db_pool: vibex_db::DbConnectionPool,
    ) -> VibexResult<Self> {
        let (inbound_tx, inbound_rx) = mpsc::channel(256);
        let (shutdown, _) = watch::channel(false);
        Ok(Self {
            inner: Arc::new(Inner {
                agent: Arc::clone(&config.agent),
                config,
                db_pool,
                channels: RwLock::new(HashMap::new()),
                statuses: RwLock::new(HashMap::new()),
                inbound_tx,
                inbound_rx: AsyncMutex::new(Some(inbound_rx)),
                shutdown,
                router_task: AsyncMutex::new(None),
                event_task: AsyncMutex::new(None),
                retention_task: AsyncMutex::new(None),
                session_choices: Mutex::new(BoundedChoiceMap::default()),
                inbound_limiter: InboundLimiter::new(),
                live_turns: Mutex::new(HashMap::new()),
                prompt_targets: Mutex::new(reactions::PromptTargets::default()),
                lag_recovery: LagRecovery::default(),
                noop_sessions: Mutex::new(BoundedSessionSet::default()),
                sent_forge_cards: Mutex::new(approvals::BoundedDedupRing::default()),
                plugin_transport: std::sync::OnceLock::new(),
            }),
        })
    }

    pub async fn start(self: &Arc<Self>) -> VibexResult<()> {
        let conn = self.inner.db_pool.open_migrated()?;
        let Some(inbound_rx) = self.inner.inbound_rx.lock().await.take() else {
            return Err(VibexError::process(
                "im_service_already_started",
                "IM channel service was already started",
            ));
        };
        let router = Arc::downgrade(self);
        *self.inner.router_task.lock().await = Some(tokio::spawn(async move {
            Self::router_loop(router, inbound_rx).await
        }));
        let events = Arc::downgrade(self);
        let shutdown = self.inner.shutdown.subscribe();
        *self.inner.event_task.lock().await = Some(tokio::spawn(async move {
            Self::event_loop(events, shutdown).await
        }));

        let records = ImChannelRepository::list(&conn)?;
        for record in records {
            if record.enabled
                && let Err(error) = self.connect_channel(&record).await
            {
                tracing::warn!(
                    target: "vibex_im",
                    channel_id = %record.channel_id,
                    error_code = %error.code,
                    "IM channel failed to connect"
                );
            }
        }
        // Reconciliation runs after the channels are registered: it sends
        // through the transports, and a notice about the restart is exactly what
        // a chat should see once rather than never.
        if let Err(error) = self.reconcile_on_start().await {
            tracing::warn!(
                target: "vibex_im",
                error_code = %error.code,
                "IM restart reconciliation failed; channels stay connected"
            );
        }
        // Retention runs once now so a database that was offline for months is
        // trimmed before the timer's first tick, then keeps trimming.
        let _ = self.prune_history().await;
        let retention = Arc::downgrade(self);
        let mut retention_shutdown = self.inner.shutdown.subscribe();
        *self.inner.retention_task.lock().await = Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = retention_shutdown.changed() => break,
                    _ = tokio::time::sleep(RETENTION_INTERVAL) => {}
                }
                let Some(service) = retention.upgrade() else {
                    break;
                };
                if let Err(error) = service.prune_history().await {
                    tracing::warn!(
                        target: "vibex_im",
                        error_code = %error.code,
                        "IM history pruning failed"
                    );
                }
            }
        }));
        Ok(())
    }

    /// Deletes rows past their retention window.
    ///
    /// Called at start-up and on a timer. A failure is logged rather than
    /// propagated: a full disk matters, but it must not stop the channels from
    /// serving messages.
    pub async fn prune_history(&self) -> VibexResult<(usize, usize)> {
        let conn = self.open()?;
        let now = unix_timestamp_ms();
        let messages = ImMessageRepository::prune_older_than(&conn, now - MESSAGE_RETENTION_MS)?;
        let audits = ImAuditRepository::prune_audit_older_than(&conn, now - AUDIT_RETENTION_MS)?;
        if messages > 0 || audits > 0 {
            tracing::info!(
                target: "vibex_im",
                messages,
                audits,
                "pruned expired IM channel history"
            );
        }
        Ok((messages, audits))
    }

    pub async fn stop(&self) {
        let _ = self.inner.shutdown.send(true);
        if let Some(task) = self.inner.router_task.lock().await.take() {
            task.abort();
        }
        if let Some(task) = self.inner.event_task.lock().await.take() {
            task.abort();
        }
        if let Some(task) = self.inner.retention_task.lock().await.take() {
            task.abort();
        }
        let runtimes: Vec<Arc<ChannelRuntime>> = {
            let mut channels = self.inner.channels.write().await;
            channels.drain().map(|(_, runtime)| runtime).collect()
        };
        for runtime in runtimes {
            runtime.task.abort();
        }
        let statuses = self.inner.statuses.write().await;
        for status in statuses.values() {
            let mut status = status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            status.state = ImChannelState::Stopped;
            status.since_ms = unix_timestamp_ms();
        }
    }

    pub async fn list_channels(&self) -> VibexResult<Vec<ImChannelSummary>> {
        let conn = self.open()?;
        let records = ImChannelRepository::list(&conn)?;
        let mut summaries = Vec::with_capacity(records.len());
        for record in records {
            let status = self.status_for(&record.channel_id, record.enabled).await;
            summaries.push(self.summary_for(&conn, &record, status)?);
        }
        Ok(summaries)
    }

    pub async fn create_channel(&self, draft: ImChannelDraft) -> VibexResult<ImChannelSummary> {
        if draft.display_name.trim().is_empty() {
            return Err(VibexError::validation(
                "im_channel_name_required",
                "IM channel name is required",
            ));
        }
        let now = unix_timestamp_ms();
        let channel_id = ImChannelId::new();
        let kind = draft.config.kind();
        let envelope = ImChannelConfigEnvelope {
            schema_version: 1,
            config: draft.config,
            default_session: draft.default_session,
        };
        let event_filter_json = if draft.event_filter.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&draft.event_filter).map_err(|_| {
                VibexError::validation("im_event_filter_invalid", "event filter is not valid JSON")
            })?)
        };
        let record = ImChannelRecord {
            channel_id: channel_id.clone(),
            display_name: draft.display_name.trim().to_string(),
            kind,
            enabled: false,
            config_json: serde_json::to_string(&envelope).map_err(|_| {
                VibexError::validation(
                    "im_channel_config_invalid",
                    "IM channel configuration could not be encoded",
                )
            })?,
            event_filter_json,
            locale: draft.locale,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let conn = self.open()?;
        ImChannelRepository::insert(&conn, &record)?;
        self.audit(
            &conn,
            &channel_id,
            None,
            "channel_created",
            Some("channel"),
            Some(channel_id.as_str()),
            "allowed",
            None,
        )?;
        let status = self.status_for(&record.channel_id, record.enabled).await;
        self.summary_for(&conn, &record, status)
    }

    pub async fn set_channel_enabled(
        &self,
        channel_id: &ImChannelId,
        enabled: bool,
    ) -> VibexResult<ImChannelSummary> {
        let conn = self.open()?;
        let record = ImChannelRepository::get(&conn, channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        ImChannelRepository::set_enabled(&conn, channel_id, enabled, unix_timestamp_ms())?;
        if enabled {
            self.reload_channel(channel_id).await?;
        } else {
            self.disconnect_channel(channel_id).await;
        }
        let record = ImChannelRepository::get(&conn, channel_id)?.unwrap_or(record);
        let status = self.status_for(&record.channel_id, record.enabled).await;
        self.summary_for(&conn, &record, status)
    }

    pub async fn delete_channel(&self, channel_id: &ImChannelId) -> VibexResult<()> {
        self.disconnect_channel(channel_id).await;
        let conn = self.open()?;
        // Read the lookup keys before the rows that name them are gone, then
        // erase the secret material itself. Deleting only the rows would leave
        // a usable bot token in the OS keychain with nothing pointing at it.
        let secrets = ImChannelSecretRepository::list_for_channel(&conn, channel_id)?;
        for secret in secrets {
            if let Err(error) = vibex_config_switch::secrets::delete_im_secret(&secret.lookup_key) {
                tracing::warn!(
                    target: "vibex_im",
                    channel_id = %channel_id,
                    error_code = %error.code,
                    "IM channel secret could not be erased from the secret store"
                );
            }
        }
        ImChannelSecretRepository::delete_for_channel(&conn, channel_id)?;
        ImChannelRepository::delete(&conn, channel_id)?;
        self.inner.statuses.write().await.remove(channel_id);
        self.audit(
            &conn,
            channel_id,
            None,
            "channel_deleted",
            Some("channel"),
            Some(channel_id.as_str()),
            "allowed",
            None,
        )?;
        Ok(())
    }

    pub async fn set_bot_token(&self, channel_id: &ImChannelId, token: &str) -> VibexResult<()> {
        self.set_secret(
            channel_id,
            "bot_token",
            token,
            "Telegram bot token is required",
        )
        .await
    }

    pub async fn set_app_secret(&self, channel_id: &ImChannelId, secret: &str) -> VibexResult<()> {
        self.set_secret(
            channel_id,
            "app_secret",
            secret,
            "Lark app secret is required",
        )
        .await
    }

    async fn set_secret(
        &self,
        channel_id: &ImChannelId,
        secret_kind: &str,
        value: &str,
        required_message: &str,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let _record = ImChannelRepository::get(&conn, channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        if value.trim().is_empty() {
            return Err(VibexError::validation(
                "im_channel_secret_required",
                required_message,
            ));
        }
        let lookup_key = format!("im:{}:{}", channel_id.as_str(), secret_kind);
        vibex_config_switch::secrets::store_im_secret(&lookup_key, value.trim())?;
        let backend = vibex_config_switch::secrets::im_secret_write_backend();
        let backend = match backend {
            vibex_core::ProviderSecretBackend::HostFile => "host_file",
            _ => "os_keychain",
        };
        let record = ImChannelSecretRecord {
            channel_id: channel_id.clone(),
            secret_kind: secret_kind.to_string(),
            backend: backend.to_string(),
            lookup_key,
            setup_state: "configured".to_string(),
            redacted_hint: "configured".to_string(),
            updated_at_ms: unix_timestamp_ms(),
        };
        ImChannelSecretRepository::upsert(&conn, &record)?;
        self.reload_channel(channel_id).await?;
        Ok(())
    }

    pub async fn set_default_session(
        &self,
        channel_id: &ImChannelId,
        default_session: Option<ImSessionDefaults>,
    ) -> VibexResult<ImChannelSummary> {
        let conn = self.open()?;
        let record = ImChannelRepository::get(&conn, channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        let mut envelope: ImChannelConfigEnvelope = serde_json::from_str(&record.config_json)
            .map_err(|_| {
                VibexError::validation(
                    "im_channel_config_invalid",
                    "IM channel configuration is not valid",
                )
            })?;
        envelope.default_session = default_session;
        let updated = ImChannelRecord {
            config_json: serde_json::to_string(&envelope).map_err(|_| {
                VibexError::validation(
                    "im_channel_config_invalid",
                    "IM channel configuration could not be encoded",
                )
            })?,
            updated_at_ms: unix_timestamp_ms(),
            ..record
        };
        ImChannelRepository::update(&conn, &updated)?;
        self.reload_channel(channel_id).await?;
        let status = self.status_for(&updated.channel_id, updated.enabled).await;
        self.summary_for(&conn, &updated, status)
    }

    /// Replaces the set of events this channel forwards.
    ///
    /// The filter is stored as JSON so a future event id can be added without a
    /// migration. An empty list clears the filter and restores the default set.
    pub async fn set_event_filter(
        &self,
        channel_id: &ImChannelId,
        filter: Vec<String>,
    ) -> VibexResult<ImChannelSummary> {
        let conn = self.open()?;
        let record = ImChannelRepository::get(&conn, channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        // `tool_progress` became part of the live progress line, which always
        // labels what a turn is doing. A settings page that still sends the id
        // drops it here instead of failing to save.
        let filter: Vec<String> = filter
            .into_iter()
            .filter(|id| id != "tool_progress")
            .collect();
        let known: Vec<&str> = filter
            .iter()
            .filter(|id| vibex_core::IM_EVENT_FILTER_IDS.contains(&id.as_str()))
            .map(String::as_str)
            .collect();
        if known.len() != filter.len() {
            return Err(VibexError::validation(
                "im_event_filter_unknown",
                "the event filter names an event this build does not know",
            ));
        }
        let event_filter_json = if filter.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&filter).map_err(|_| {
                VibexError::validation("im_event_filter_invalid", "event filter is not valid JSON")
            })?)
        };
        let updated = ImChannelRecord {
            event_filter_json,
            updated_at_ms: unix_timestamp_ms(),
            ..record
        };
        ImChannelRepository::update(&conn, &updated)?;
        let status = self.status_for(&updated.channel_id, updated.enabled).await;
        self.summary_for(&conn, &updated, status)
    }

    /// Sets the language this channel replies in. `None` follows the host.
    pub async fn set_channel_locale(
        &self,
        channel_id: &ImChannelId,
        locale: Option<String>,
    ) -> VibexResult<ImChannelSummary> {
        if let Some(locale) = locale.as_deref()
            && !matches!(
                locale.split('-').next().unwrap_or_default(),
                "en" | "zh" | "ja" | "ko" | "fr" | "de" | "es" | "pt" | "ru"
            )
        {
            return Err(VibexError::validation(
                "im_channel_locale_invalid",
                "the channel language is not supported",
            ));
        }
        let conn = self.open()?;
        let record = ImChannelRepository::get(&conn, channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        let updated = ImChannelRecord {
            locale,
            updated_at_ms: unix_timestamp_ms(),
            ..record
        };
        ImChannelRepository::update(&conn, &updated)?;
        let status = self.status_for(&updated.channel_id, updated.enabled).await;
        self.summary_for(&conn, &updated, status)
    }

    /// Attaches the plugin IM connector transport used by
    /// `ImChannelConfig::Plugin` channels.
    pub fn attach_plugin_transport(&self, transport: Arc<dyn crate::PluginImTransport>) {
        let _ = self.inner.plugin_transport.set(transport);
    }

    /// Feeds a verified inbound chat event produced by a plugin webhook or
    /// polling schedule directly into the standard IM router pipeline.
    pub async fn ingest_plugin_inbound(&self, event: ImInboundEvent) -> VibexResult<()> {
        self.inner.inbound_tx.send(event).await.map_err(|_| {
            VibexError::process(
                "im_channel_inbound_closed",
                "IM inbound event router is closed",
            )
        })
    }

    /// Resolves all enabled `ImChannelConfig::Plugin` channel IDs bound to
    /// `(plugin_id, plugin_channel_id)` so connector webhooks and polling
    /// schedules can deliver inbound messages into `ImChannelService`.
    pub async fn find_plugin_channel_ids(
        &self,
        plugin_id: &str,
        plugin_channel_id: &str,
    ) -> VibexResult<Vec<ImChannelId>> {
        let conn = self.open()?;
        let records = ImChannelRepository::list(&conn)?;
        let mut matched = Vec::new();
        for record in records {
            if !record.enabled || record.kind != vibex_core::ImChannelKind::Plugin {
                continue;
            }
            if let Ok(envelope) =
                serde_json::from_str::<ImChannelConfigEnvelope>(&record.config_json)
                && let ImChannelConfig::Plugin(cfg) = envelope.config
                && cfg.plugin_id == plugin_id
                && cfg.channel_id == plugin_channel_id
            {
                matched.push(record.channel_id);
            }
        }
        Ok(matched)
    }

    pub async fn test_channel(&self, channel_id: &ImChannelId) -> VibexResult<ImChannelTestReport> {
        let conn = self.open()?;
        let record = ImChannelRepository::get(&conn, channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        let envelope: ImChannelConfigEnvelope =
            serde_json::from_str(&record.config_json).map_err(|_| {
                VibexError::validation(
                    "im_channel_config_invalid",
                    "IM channel configuration is not valid",
                )
            })?;
        let status = Arc::new(Mutex::new(ImChannelStatus::default()));
        match envelope.config {
            ImChannelConfig::Telegram(config) => {
                let (token, _) = self.channel_secret(&conn, &record, "bot_token")?;
                TelegramAdapter::new(
                    record.channel_id.clone(),
                    token,
                    config.chat_id,
                    config.require_mention_in_groups,
                    self.inner.config.telegram_api_base.clone(),
                    status,
                )
                .map_err(im_error_to_vibex)?
                .probe()
                .await
                .map_err(im_error_to_vibex)
            }
            ImChannelConfig::Lark(config) => {
                if config.transport != ImLarkTransport::LongConnection {
                    return Err(VibexError::capability(
                        "im_lark_transport_unsupported",
                        "this build supports the Lark long connection only",
                    ));
                }
                let (app_secret, _) = self.channel_secret(&conn, &record, "app_secret")?;
                let api_base = Some(
                    self.inner
                        .config
                        .lark_api_base
                        .clone()
                        .unwrap_or_else(|| config.region.api_base().to_string()),
                );
                LarkAdapter::new(
                    record.channel_id.clone(),
                    config.app_id,
                    app_secret,
                    config.chat_id,
                    api_base,
                    status,
                )
                .map_err(im_error_to_vibex)?
                .probe()
                .await
                .map_err(im_error_to_vibex)
            }
            ImChannelConfig::Plugin(config) => {
                let transport = self.inner.plugin_transport.get().cloned().ok_or_else(|| {
                    VibexError::capability(
                        "im_plugin_transport_unavailable",
                        "plugin IM transport bridge is not attached on this runtime",
                    )
                })?;
                crate::PluginImAdapter::new(record.channel_id.clone(), config, transport, status)
                    .probe()
                    .await
                    .map_err(im_error_to_vibex)
            }
        }
    }

    pub async fn create_pairing_code(
        &self,
        request: ImPairingRequest,
    ) -> VibexResult<ImPairingCodeInfo> {
        let conn = self.open()?;
        if ImChannelRepository::get(&conn, &request.channel_id)?.is_none() {
            return Err(VibexError::validation(
                "im_channel_not_found",
                "IM channel was not found",
            ));
        }
        let ttl_ms = request.ttl_ms.map(i64::from).unwrap_or(PAIRING_TTL_MS);
        if ttl_ms <= 0 || ttl_ms > 24 * 60 * 60 * 1000 {
            return Err(VibexError::validation(
                "im_pairing_ttl_invalid",
                "pairing code lifetime is out of range",
            ));
        }
        let code = generate_pairing_code();
        let code_hash = sha256_hex(&code);
        let now = unix_timestamp_ms();
        if request.scope == vibex_core::ImPairingScope::Group
            && request.target_chat_id.as_deref().is_none_or(str::is_empty)
        {
            return Err(VibexError::validation(
                "im_pairing_group_chat_required",
                "a group pairing code needs the chat it may be claimed in",
            ));
        }
        let record = ImPairingRecord {
            pairing_id: ImPairingId::new(),
            channel_id: request.channel_id.clone(),
            code_hash,
            scope: request.scope.as_str().to_string(),
            target_chat_id: (request.scope == vibex_core::ImPairingScope::Group)
                .then(|| request.target_chat_id.clone())
                .flatten(),
            created_by_principal_id: None,
            expires_at_ms: now.saturating_add(ttl_ms),
            claimed_principal_id: None,
            created_at_ms: now,
            claimed_at_ms: None,
        };
        ImPairingRepository::insert(&conn, &record)?;
        self.audit(
            &conn,
            &request.channel_id,
            None,
            "pairing_created",
            Some("pairing"),
            Some(record.pairing_id.as_str()),
            "allowed",
            None,
        )?;
        Ok(ImPairingCodeInfo {
            channel_id: request.channel_id,
            code,
            expires_at_ms: record.expires_at_ms,
        })
    }

    pub async fn list_principals(
        &self,
        channel_id: &ImChannelId,
    ) -> VibexResult<Vec<ImPrincipalSummary>> {
        let conn = self.open()?;
        Ok(ImPrincipalRepository::list_for_channel(&conn, channel_id)?
            .into_iter()
            .map(principal_summary)
            .collect())
    }

    pub async fn revoke_principal(&self, principal_id: &ImPrincipalId) -> VibexResult<()> {
        let conn = self.open()?;
        let principal = ImPrincipalRepository::get(&conn, principal_id)?.ok_or_else(|| {
            VibexError::validation("im_principal_not_found", "IM principal was not found")
        })?;
        ImPrincipalRepository::revoke(&conn, principal_id, unix_timestamp_ms())?;
        self.audit(
            &conn,
            &principal.channel_id,
            Some(principal_id),
            "principal_revoked",
            Some("principal"),
            Some(principal_id.as_str()),
            "allowed",
            None,
        )?;
        Ok(())
    }

    pub async fn list_bindings(
        &self,
        channel_id: &ImChannelId,
    ) -> VibexResult<Vec<ImBindingSummary>> {
        let conn = self.open()?;
        Ok(ImBindingRepository::list_for_channel(&conn, channel_id)?
            .into_iter()
            .map(binding_summary)
            .collect())
    }

    pub async fn revoke_binding(&self, binding_id: &ImBindingId) -> VibexResult<()> {
        let conn = self.open()?;
        let binding = ImBindingRepository::get(&conn, binding_id)?.ok_or_else(|| {
            VibexError::validation("im_binding_not_found", "IM binding was not found")
        })?;
        ImBindingRepository::set_status(
            &conn,
            binding_id,
            ImBindingStatus::Revoked,
            unix_timestamp_ms(),
        )?;
        self.audit(
            &conn,
            &binding.channel_id,
            None,
            "binding_revoked",
            Some("binding"),
            Some(binding_id.as_str()),
            "allowed",
            None,
        )?;
        Ok(())
    }

    fn open(&self) -> VibexResult<vibex_db::PooledDbConnection> {
        self.inner.db_pool.open()
    }

    fn summary_for(
        &self,
        conn: &vibex_db::DbConnection,
        record: &ImChannelRecord,
        status: ImChannelStatus,
    ) -> VibexResult<ImChannelSummary> {
        let secrets = ImChannelSecretRepository::list_for_channel(conn, &record.channel_id)?;
        let configured = secrets.iter().any(|secret| {
            matches!(secret.secret_kind.as_str(), "bot_token" | "app_secret")
                && secret.setup_state == "configured"
        });
        let envelope = serde_json::from_str::<ImChannelConfigEnvelope>(&record.config_json).ok();
        let default_session = envelope
            .as_ref()
            .and_then(|envelope| envelope.default_session.clone());
        let event_filter = record
            .event_filter_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
            .filter(|filter| !filter.is_empty())
            .unwrap_or_else(|| {
                vibex_core::DEFAULT_IM_EVENT_FILTER
                    .iter()
                    .map(|id| id.to_string())
                    .collect()
            });
        Ok(ImChannelSummary {
            channel_id: record.channel_id.clone(),
            display_name: record.display_name.clone(),
            kind: record.kind,
            enabled: record.enabled,
            configured,
            default_session,
            event_filter,
            locale: record.locale.clone(),
            status,
            created_at_ms: record.created_at_ms,
            updated_at_ms: record.updated_at_ms,
        })
    }

    async fn status_for(&self, channel_id: &ImChannelId, enabled: bool) -> ImChannelStatus {
        if let Some(status) = self.inner.statuses.read().await.get(channel_id) {
            return status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
        }
        ImChannelStatus {
            state: if enabled {
                ImChannelState::Stopped
            } else {
                ImChannelState::Disabled
            },
            ..ImChannelStatus::default()
        }
    }

    async fn status_slot(&self, channel_id: &ImChannelId) -> Arc<Mutex<ImChannelStatus>> {
        let mut statuses = self.inner.statuses.write().await;
        statuses
            .entry(channel_id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(ImChannelStatus::default())))
            .clone()
    }

    async fn connect_channel(&self, record: &ImChannelRecord) -> VibexResult<()> {
        if self
            .inner
            .channels
            .read()
            .await
            .contains_key(&record.channel_id)
        {
            return Ok(());
        }
        let envelope: ImChannelConfigEnvelope =
            serde_json::from_str(&record.config_json).map_err(|_| {
                VibexError::validation(
                    "im_channel_config_invalid",
                    "IM channel configuration is not valid",
                )
            })?;
        let conn = self.open()?;
        let status = self.status_slot(&record.channel_id).await;
        {
            let mut status = status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            status.state = ImChannelState::Starting;
            status.since_ms = unix_timestamp_ms();
        }
        let (adapter, task): (Arc<dyn ImAdapter>, JoinHandle<()>) = match envelope.config {
            ImChannelConfig::Telegram(config) => {
                let (token, _) = self.channel_secret(&conn, record, "bot_token")?;
                let adapter = Arc::new(
                    TelegramAdapter::new(
                        record.channel_id.clone(),
                        token,
                        config.chat_id,
                        config.require_mention_in_groups,
                        self.inner.config.telegram_api_base.clone(),
                        Arc::clone(&status),
                    )
                    .map_err(im_error_to_vibex)?,
                );
                let task = adapter.spawn(
                    self.inner.inbound_tx.clone(),
                    self.inner.shutdown.subscribe(),
                );
                (adapter, task)
            }
            ImChannelConfig::Lark(config) => {
                if config.transport != ImLarkTransport::LongConnection {
                    return Err(VibexError::capability(
                        "im_lark_transport_unsupported",
                        "this build supports the Lark long connection only",
                    ));
                }
                let (app_secret, _) = self.channel_secret(&conn, record, "app_secret")?;
                // The channel's own deployment wins; the test override exists
                // only so a fake can stand in for the real service.
                let api_base = Some(
                    self.inner
                        .config
                        .lark_api_base
                        .clone()
                        .unwrap_or_else(|| config.region.api_base().to_string()),
                );
                let adapter = Arc::new(
                    LarkAdapter::new(
                        record.channel_id.clone(),
                        config.app_id,
                        app_secret,
                        config.chat_id,
                        api_base,
                        Arc::clone(&status),
                    )
                    .map_err(im_error_to_vibex)?,
                );
                let task = adapter.spawn(
                    self.inner.inbound_tx.clone(),
                    self.inner.shutdown.subscribe(),
                );
                (adapter, task)
            }
            ImChannelConfig::Plugin(config) => {
                let transport = self.inner.plugin_transport.get().cloned().ok_or_else(|| {
                    VibexError::capability(
                        "im_plugin_transport_unavailable",
                        "plugin IM transport bridge is not attached on this runtime",
                    )
                })?;
                let adapter: Arc<dyn ImAdapter> = Arc::new(crate::PluginImAdapter::new(
                    record.channel_id.clone(),
                    config,
                    transport,
                    Arc::clone(&status),
                ));
                let mut shutdown_rx = self.inner.shutdown.subscribe();
                {
                    let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                    st.state = ImChannelState::Connected;
                    st.since_ms = unix_timestamp_ms();
                }
                let task = tokio::spawn(async move {
                    while !*shutdown_rx.borrow() {
                        if shutdown_rx.changed().await.is_err() {
                            break;
                        }
                    }
                });
                (adapter, task)
            }
        };
        let (outbox, outbox_task) = Outbox::spawn(
            Arc::clone(&adapter),
            Arc::clone(&status),
            self.inner.shutdown.subscribe(),
        );
        // The native `/` menu is a client feature, not a channel one; a failure
        // to publish it costs the picker, not the commands.
        let locale = self.locale_for_channel(&record.channel_id);
        if let Err(error) = adapter
            .register_commands(&render::command_specs(locale))
            .await
        {
            tracing::warn!(
                target: "vibex_im",
                channel_id = %record.channel_id,
                error_code = error.code(),
                "IM command menu registration failed"
            );
        }
        // Aborting the channel has to stop the poller and the sender together,
        // so the stored handle owns the sender task and aborts the transport when
        // it ends. The shutdown signal already covers a clean stop.
        let task = tokio::spawn(async move {
            let _ = outbox_task.await;
            task.abort();
        });
        let runtime = ChannelRuntime {
            adapter,
            outbox,
            task,
        };
        self.inner
            .channels
            .write()
            .await
            .insert(record.channel_id.clone(), Arc::new(runtime));
        Ok(())
    }

    async fn disconnect_channel(&self, channel_id: &ImChannelId) {
        if let Some(runtime) = self.inner.channels.write().await.remove(channel_id) {
            runtime.task.abort();
        }
        if let Some(status) = self.inner.statuses.read().await.get(channel_id) {
            let mut status = status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            status.state = ImChannelState::Stopped;
            status.since_ms = unix_timestamp_ms();
        }
    }

    async fn reload_channel(&self, channel_id: &ImChannelId) -> VibexResult<()> {
        self.disconnect_channel(channel_id).await;
        let conn = self.open()?;
        let Some(record) = ImChannelRepository::get(&conn, channel_id)? else {
            return Ok(());
        };
        if record.enabled {
            self.connect_channel(&record).await?;
        }
        Ok(())
    }

    fn channel_secret(
        &self,
        conn: &vibex_db::DbConnection,
        record: &ImChannelRecord,
        secret_kind: &str,
    ) -> VibexResult<(String, String)> {
        let secret = ImChannelSecretRepository::get(conn, &record.channel_id, secret_kind)?
            .ok_or_else(|| {
                VibexError::validation(
                    "im_channel_secret_missing",
                    "the channel secret is not configured",
                )
            })?;
        let value = vibex_config_switch::secrets::resolve_im_secret(&secret.lookup_key)?
            .ok_or_else(|| {
                VibexError::validation(
                    "im_channel_secret_missing",
                    "the channel secret is not configured",
                )
            })?;
        Ok((value, secret.lookup_key))
    }

    async fn router_loop(this: Weak<Self>, mut rx: mpsc::Receiver<ImInboundEvent>) {
        while let Some(event) = rx.recv().await {
            let Some(service) = this.upgrade() else {
                break;
            };
            if let Err(error) = service.handle_inbound(event.clone()).await {
                tracing::warn!(
                    target: "vibex_im",
                    error_code = %error.code,
                    "IM inbound message handling failed"
                );
                service.reply_error(&event, &error).await;
            }
        }
    }

    async fn reply_error(&self, event: &ImInboundEvent, error: &VibexError) {
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&event.channel_id)
            .cloned()
        else {
            return;
        };
        let text = render::error_message(&error.code, &error.message, self.locale(event));
        let _ = self.reply(event, &runtime, &text).await;
    }

    async fn handle_inbound(self: &Arc<Self>, event: ImInboundEvent) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(record) = ImChannelRepository::get(&conn, &event.channel_id)? else {
            return Ok(());
        };
        if !record.enabled {
            return Ok(());
        }
        let message_id = ImMessageId::new().into_string();
        let preview = render::truncate(&event.text, 256);
        let inserted = ImMessageRepository::insert(
            &conn,
            &ImMessageRecord {
                message_id,
                channel_id: event.channel_id.clone(),
                direction: "inbound".to_string(),
                provider_update_id: Some(event.provider_update_id.clone()),
                external_message_id: event.external_message_id.clone(),
                binding_id: None,
                principal_id: None,
                kind: if event.text.starts_with('/') {
                    "command".to_string()
                } else {
                    "message".to_string()
                },
                content_preview: (!preview.is_empty()).then_some(preview),
                content_sha256: (!event.text.is_empty()).then(|| sha256_hex(&event.text)),
                status: "received".to_string(),
                error_code: None,
                error_detail: None,
                created_at_ms: event.received_at_ms,
            },
        )?;
        if !inserted {
            return Ok(());
        }
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&event.channel_id)
            .cloned()
        else {
            return Ok(());
        };
        runtime.adapter.mark_inbound();
        // Buttons are exempt: a click is a single answer to a card that was
        // already delivered, and throttling it would leave a request stuck.
        if event.callback.is_none()
            && let InboundDecision::Limited { retry_after } = self.inner.inbound_limiter.check(
                &event.external_user_id,
                &event.external_chat_id,
                if event.text.trim_start().starts_with("/pair") {
                    InboundKind::Pairing
                } else if event.text.trim_start().starts_with('/') {
                    InboundKind::Command
                } else {
                    InboundKind::Prompt
                },
            )
        {
            tracing::warn!(
                target: "vibex_im",
                channel_id = %event.channel_id,
                retry_after_ms = retry_after.as_millis() as u64,
                "IM inbound message was rate limited"
            );
            self.reply_with(
                &event,
                &runtime,
                &render::rate_limited(self.locale(&event), retry_after.as_secs().max(1)),
                OutboundPriority::BestEffort,
            )
            .await?;
            return Ok(());
        }
        if let Some(callback) = &event.callback {
            let action_id = callback.action_id.clone();
            if let Some(callback_query_id) = callback.callback_query_id.as_deref() {
                let _ = runtime
                    .adapter
                    .answer_callback(callback_query_id, None)
                    .await;
            }
            let Some(action_id) = action_id else {
                self.reply(
                    &event,
                    &runtime,
                    self.locale(&event).text(
                        "This action is no longer available.",
                        "这个操作已失效。",
                        "這個操作已失效。",
                    ),
                )
                .await?;
                return Ok(());
            };
            return self.handle_callback(&event, &runtime, &action_id).await;
        }

        let principal = ImPrincipalRepository::get_by_external(
            &conn,
            &event.channel_id,
            &event.external_user_id,
        )?;
        let Some(principal) = principal else {
            if event.chat_type != ImChatType::Direct {
                // An unpaired group is ignored so a bot in a busy room stays
                // quiet, with one exception: a pairing code is a deliberate act
                // by someone holding a code, and the handler enforces which chat
                // the code was minted for.
                if is_pairing_attempt(&event.text) {
                    return self.handle_pairing(&event, &runtime).await;
                }
                return Ok(());
            }
            if event.text.trim_start().starts_with("/pair") {
                return self.handle_pairing(&event, &runtime).await;
            }
            self.reply(
                &event,
                &runtime,
                self.locale(&event).text("This bot is not paired with you yet. Ask the owner for a pairing code, then send /pair <code>.", "这个机器人还没有和你配对。向管理员要一个配对码，然后发送 /pair <配对码>。", "這個機器人還沒有和你配對。向管理員要一個配對碼，然後傳送 /pair <配對碼>。"),
            )
            .await?;
            return Ok(());
        };
        if principal.status != ImPrincipalStatus::Active {
            self.reply(
                &event,
                &runtime,
                self.locale(&event).text(
                    "Your IM identity has been revoked. Ask the owner to pair you again.",
                    "你的身份已被解除。请联系管理员重新配对。",
                    "你的身分已被解除。請聯絡管理員重新配對。",
                ),
            )
            .await?;
            return Ok(());
        }
        ImPrincipalRepository::touch(&conn, &principal.principal_id, unix_timestamp_ms())?;

        let mut text = event.text.clone();
        if event.chat_type != ImChatType::Direct {
            if !runtime.adapter.is_group_trigger(&text).await {
                return Ok(());
            }
            if text.trim_start().starts_with('@') {
                text = text
                    .trim_start()
                    .split_once(char::is_whitespace)
                    .map(|(_, rest)| rest.to_string())
                    .unwrap_or_default();
            }
        }
        // A paired identity may still be trying to pair a second chat, and the
        // answer depends on where the code was minted rather than on who sent it.
        if is_pairing_attempt(&text) {
            return self.handle_pairing(&event, &runtime).await;
        }
        if text.trim_start().starts_with('/') {
            self.handle_command(&event, &runtime, &principal, &text)
                .await
        } else {
            self.handle_plain_text(&event, &runtime, &principal, &text)
                .await
        }
    }

    async fn handle_pairing(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
    ) -> VibexResult<()> {
        // In a group the command arrives as `@bot /pair CODE`.
        let text = event.text.trim();
        let text = text
            .strip_prefix('@')
            .and_then(|rest| rest.split_once(char::is_whitespace).map(|(_, rest)| rest))
            .map(str::trim)
            .unwrap_or(text);
        let code = text.strip_prefix("/pair").unwrap_or_default().trim();
        if code.is_empty() {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "Send /pair <code> with the code from Vibex settings.",
                    "把 Vibex 设置里的配对码用 /pair <配对码> 发过来。",
                    "把 Vibex 設定裡的配對碼用 /pair <配對碼> 傳過來。",
                ),
            )
            .await?;
            return Ok(());
        }
        let code_hash = sha256_hex(&code.to_uppercase());
        let now = unix_timestamp_ms();
        let mut conn = self.open()?;
        let Some(pairing) = ImPairingRepository::claim(&conn, &code_hash, now)? else {
            drop(conn);
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "That pairing code is invalid or expired.",
                    "配对码无效或已过期。",
                    "配對碼無效或已過期。",
                ),
            )
            .await?;
            return Ok(());
        };
        // A code is bound to the kind of chat it was minted for. A direct code
        // used in a group would otherwise pair everyone in it to one identity.
        let scope_ok = match ImPairingScope::parse(&pairing.scope) {
            Some(ImPairingScope::Direct) => event.chat_type == ImChatType::Direct,
            Some(ImPairingScope::Group) => {
                event.chat_type != ImChatType::Direct
                    && pairing.target_chat_id.as_deref() == Some(event.external_chat_id.as_str())
            }
            None => false,
        };
        if !scope_ok {
            drop(conn);
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "That pairing code cannot be used in this chat.",
                    "这个配对码不能在这个聊天里使用。",
                    "這個配對碼不能在這個聊天裡使用。",
                ),
            )
            .await?;
            return Ok(());
        }
        {
            let tx = conn.transaction().map_err(|_| {
                VibexError::storage(
                    "im_pairing_transaction_failed",
                    "pairing transaction failed",
                )
            })?;
            let existing = ImPrincipalRepository::get_by_external(
                &tx,
                &event.channel_id,
                &event.external_user_id,
            )?;
            let principal_id = existing
                .as_ref()
                .map(|principal| principal.principal_id.clone())
                .unwrap_or_else(ImPrincipalId::new);
            let principal = ImPrincipalRecord {
                principal_id: principal_id.clone(),
                channel_id: event.channel_id.clone(),
                external_user_id: event.external_user_id.clone(),
                display_name: event.sender_display_name.clone(),
                status: ImPrincipalStatus::Active,
                paired_at_ms: Some(now),
                last_seen_at_ms: Some(now),
                revoked_at_ms: None,
                created_at_ms: existing
                    .as_ref()
                    .map(|principal| principal.created_at_ms)
                    .unwrap_or(now),
                updated_at_ms: now,
            };
            ImPrincipalRepository::upsert_active(&tx, &principal)?;
            ImPairingRepository::set_claimed_principal(&tx, &pairing.pairing_id, &principal_id)?;
            self.audit(
                &tx,
                &event.channel_id,
                Some(&principal_id),
                "pairing_claimed",
                Some("pairing"),
                Some(pairing.pairing_id.as_str()),
                "allowed",
                None,
            )?;
            tx.commit().map_err(|_| {
                VibexError::storage("im_pairing_commit_failed", "pairing transaction failed")
            })?;
        }
        drop(conn);
        self.reply(
            event,
            runtime,
            self.locale(event).text(
                "Paired. Send /help to see what you can do.",
                "已配对。发送 /help 查看可以做什么。",
                "已配對。傳送 /help 查看可以做什麼。",
            ),
        )
        .await?;
        Ok(())
    }

    async fn handle_callback(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        action_id: &ImActionId,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(principal) = ImPrincipalRepository::get_by_external(
            &conn,
            &event.channel_id,
            &event.external_user_id,
        )?
        else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "Pair this chat before approving.",
                    "请先配对这个聊天。",
                    "請先配對這個聊天。",
                ),
            )
            .await?;
            return Ok(());
        };
        if principal.status != ImPrincipalStatus::Active {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "You do not have permission to act here.",
                    "你没有权限在这里操作。",
                    "你沒有權限在這裡操作。",
                ),
            )
            .await?;
            return Ok(());
        }
        let Some(action) = ImActionRepository::get(&conn, action_id)? else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This action is no longer available.",
                    "这个操作已失效。",
                    "這個操作已失效。",
                ),
            )
            .await?;
            return Ok(());
        };
        if action.consumed_at_ms.is_some() {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This action was already handled.",
                    "这个操作已经处理过了。",
                    "這個操作已經處理過了。",
                ),
            )
            .await?;
            return Ok(());
        }
        if action.expires_at_ms <= unix_timestamp_ms() {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This action has expired.",
                    "这个操作已过期。",
                    "這個操作已過期。",
                ),
            )
            .await?;
            return Ok(());
        }
        if action.channel_id != event.channel_id {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This action belongs to another channel.",
                    "这个操作属于另一个频道。",
                    "這個操作屬於另一個頻道。",
                ),
            )
            .await?;
            return Ok(());
        }
        let Some(binding) = ImBindingRepository::get(&conn, &action.binding_id)? else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This conversation is no longer bound.",
                    "这个会话已解除绑定。",
                    "這個工作階段已解除綁定。",
                ),
            )
            .await?;
            return Ok(());
        };
        if binding.external_chat_id != event.external_chat_id
            || binding.thread_key != event.thread_key
        {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This action belongs to another chat.",
                    "这个操作属于另一个聊天。",
                    "這個操作屬於另一個聊天。",
                ),
            )
            .await?;
            return Ok(());
        }
        // An elicitation button answers a question, not a permission request;
        // the two share one action table but resolve through different ports.
        if let Some(request_id) = action
            .kind
            .strip_prefix(ELICITATION_ACTION_PREFIX)
            .map(str::to_string)
        {
            let payload: ElicitationActionPayload = serde_json::from_str(&action.payload_json)
                .map_err(|_| {
                    VibexError::validation(
                        "im_action_payload_invalid",
                        "elicitation action payload is invalid",
                    )
                })?;
            let Some(request) = self
                .pending_elicitation(&binding.session_id, &request_id)
                .await?
            else {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That question was already answered or withdrawn.",
                        "那个问题已被回答或撤回。",
                        "那個問題已被回答或撤回。",
                    ),
                )
                .await?;
                return Ok(());
            };
            if !ImActionRepository::consume(
                &conn,
                action_id,
                &principal.principal_id,
                unix_timestamp_ms(),
            )? {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That answer was already recorded.",
                        "这个回答已经记录过了。",
                        "這個回答已經記錄過了。",
                    ),
                )
                .await?;
                return Ok(());
            }
            let status = self
                .apply_elicitation_choice(
                    event,
                    runtime,
                    &binding,
                    &principal,
                    &request,
                    &payload.value,
                )
                .await?;
            self.reply_card_with(event, runtime, &status, OutboundPriority::BestEffort)
                .await?;
            return Ok(());
        }
        if action.kind.starts_with(UI_SURFACE_ACTION_PREFIX) {
            let payload: UiSurfaceActionButtonPayload = serde_json::from_str(&action.payload_json)
                .map_err(|_| {
                    VibexError::validation(
                        "im_action_payload_invalid",
                        "UI surface action payload is invalid",
                    )
                })?;
            if !ImActionRepository::consume(
                &conn,
                action_id,
                &principal.principal_id,
                unix_timestamp_ms(),
            )? {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That card was already handled.",
                        "这张卡片已经处理过了。",
                        "這張卡片已經處理過了。",
                    ),
                )
                .await?;
                return Ok(());
            }
            match self
                .apply_ui_surface_action(event, &binding, &principal, &payload)
                .await
            {
                Ok(status) => {
                    self.reply_card_with(event, runtime, &status, OutboundPriority::BestEffort)
                        .await?;
                }
                Err(_) => {
                    self.reply(
                        event,
                        runtime,
                        self.locale(event).text(
                            "That card is no longer active.",
                            "这张卡片已失效或已在其他端提交。",
                            "這張卡片已失效或已在其他端提交。",
                        ),
                    )
                    .await?;
                }
            }
            return Ok(());
        }
        // Forge Repo Hub approval cards (PR merge / issue comment) run through
        // the authoritative Forge action ledger with pinned SHA & idempotency.
        if self
            .handle_forge_action(event, runtime, &principal, &action)
            .await?
        {
            return Ok(());
        }
        if self
            .handle_cloud_assistant_action(event, runtime, &principal, &action)
            .await?
        {
            return Ok(());
        }
        // Command cards share the action table with approvals; a non-approval
        // kind is answered here and never reaches the approval payload.
        if self
            .handle_action(event, runtime, &principal, &binding, &action)
            .await?
        {
            return Ok(());
        }
        // Whatever is left is an approval: the only remaining kind, and the
        // only one an Approver may answer.
        let payload: ApprovalActionPayload =
            serde_json::from_str(&action.payload_json).map_err(|_| {
                VibexError::validation(
                    "im_action_payload_invalid",
                    "approval action payload is invalid",
                )
            })?;
        let Some(request) = self
            .pending_permission(&binding.session_id, Some(&payload.request_id))
            .await?
        else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "That approval request is no longer pending.",
                    "那个审批请求已不再等待处理。",
                    "那個審批請求已不再等待處理。",
                ),
            )
            .await?;
            return Ok(());
        };
        let Some(option) = request
            .response_options
            .iter()
            .find(|option| option.option_id == payload.option_id)
            .cloned()
        else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "That approval option is no longer available.",
                    "那个审批选项已失效。",
                    "那個審批選項已失效。",
                ),
            )
            .await?;
            return Ok(());
        };
        if !ImActionRepository::consume(
            &conn,
            action_id,
            &principal.principal_id,
            unix_timestamp_ms(),
        )? {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This action was already handled.",
                    "这个操作已经处理过了。",
                    "這個操作已經處理過了。",
                ),
            )
            .await?;
            return Ok(());
        }
        let status = self
            .apply_resolution(
                event,
                runtime,
                &binding,
                &request,
                &TextApprovalTarget::Option(option),
                &principal,
                action.card_id.as_deref(),
            )
            .await?;
        self.reply_card_with(event, runtime, &status, OutboundPriority::BestEffort)
            .await?;
        Ok(())
    }

    async fn handle_command(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        text: &str,
    ) -> VibexResult<()> {
        let mut parts = text.trim_start().splitn(2, char::is_whitespace);
        let command = parts.next().unwrap_or_default().to_ascii_lowercase();
        let args = parts.next().unwrap_or_default().trim();
        let locale = self.locale(event);
        match command.as_str() {
            "/start" | "/help" => {
                let full = args.trim().eq_ignore_ascii_case("commands");
                self.send_help(event, runtime, full).await?;
            }
            "/whoami" => {
                self.reply_card(
                    event,
                    runtime,
                    &render::identity(locale, &principal.display_name, event.channel_id.as_str()),
                )
                .await?;
            }
            "/status" => self.handle_status(event, runtime, principal).await?,
            "/sessions" => self.send_sessions_card(event, runtime, principal).await?,
            "/model" => {
                self.handle_runtime_command(
                    event,
                    runtime,
                    principal,
                    commands::RuntimeField::Model,
                    args,
                )
                .await?
            }
            "/effort" => {
                self.handle_runtime_command(
                    event,
                    runtime,
                    principal,
                    commands::RuntimeField::Effort,
                    args,
                )
                .await?
            }
            "/provider" => {
                self.handle_runtime_command(
                    event,
                    runtime,
                    principal,
                    commands::RuntimeField::Provider,
                    args,
                )
                .await?
            }
            "/mode" => {
                self.handle_runtime_command(
                    event,
                    runtime,
                    principal,
                    commands::RuntimeField::Mode,
                    args,
                )
                .await?
            }
            "/agent" => {
                self.handle_runtime_command(
                    event,
                    runtime,
                    principal,
                    commands::RuntimeField::Agent,
                    args,
                )
                .await?
            }
            "/use" => self.handle_use(event, runtime, principal, args).await?,
            "/new" => self.handle_new(event, runtime, principal, args).await?,
            "/stop" => self.handle_stop(event, runtime, principal).await?,
            "/approve" => {
                self.handle_text_approval(event, runtime, principal, args, ApprovalChoice::Approve)
                    .await?
            }
            "/always" => {
                self.handle_text_approval(event, runtime, principal, args, ApprovalChoice::Always)
                    .await?
            }
            "/deny" => {
                self.handle_text_approval(event, runtime, principal, args, ApprovalChoice::Deny)
                    .await?
            }
            "/say" => {
                if args.is_empty() {
                    self.reply(
                        event,
                        runtime,
                        self.locale(event).text(
                            "Usage: /say <text>",
                            "用法：/say <内容>",
                            "用法：/say <內容>",
                        ),
                    )
                    .await?;
                } else {
                    self.handle_plain_text(event, runtime, principal, args)
                        .await?;
                }
            }
            "/unbind" => self.handle_unbind(event, runtime, principal).await?,
            "/bots" => {
                self.handle_bots_command(event, runtime, principal, args)
                    .await?
            }
            "/fresh" => {
                self.handle_fresh_bot_chat(event, runtime, principal)
                    .await?
            }
            "/pause" => {
                self.handle_pause_bot(event, runtime, principal, args)
                    .await?
            }
            _ => {
                self.reply(
                    event,
                    runtime,
                    &format!(
                        "{} {command}\n{}",
                        self.locale(event)
                            .text("Unknown command", "未知命令", "未知指令"),
                        self.locale(event).text(
                            "Send /help for the command list.",
                            "发送 /help 查看命令列表。",
                            "傳送 /help 查看指令列表。",
                        )
                    ),
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn handle_status(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        _principal: &ImPrincipalRecord,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let locale = self.locale(event);
        let Some(binding) = self.binding_for(&conn, event)? else {
            self.reply(
                event,
                runtime,
                locale.text(
                    "No session is bound. Use /sessions or /new.",
                    "还没有绑定会话。用 /sessions 或 /new。",
                    "還沒有綁定工作階段。用 /sessions 或 /new。",
                ),
            )
            .await?;
            return Ok(());
        };
        let session = self.inner.agent.get_session(&binding.session_id).await?;
        let pending =
            ImApprovalCardRepository::list_pending_for_binding(&conn, &binding.binding_id)?;
        let options = self
            .inner
            .agent
            .runtime_options(&binding.session_id)
            .await
            .ok();
        let mut buttons = Vec::new();
        for (kind, label) in [
            (
                commands::ACTION_STATUS_STOP,
                locale.text("Stop", "停止", "停止"),
            ),
            (
                commands::ACTION_MENU_SESSIONS,
                locale.text("Sessions", "会话", "工作階段"),
            ),
            (
                commands::ACTION_MENU_MODEL,
                locale.text("Model", "模型", "模型"),
            ),
            (
                commands::ACTION_MENU_PROVIDER,
                locale.text("Provider", "供应商", "供應商"),
            ),
            (
                commands::ACTION_MENU_EFFORT,
                locale.text("Effort", "思考", "思考"),
            ),
        ] {
            let minted = self.mint_action(&conn, &binding, kind, "{}")?;
            buttons.push(ImButton {
                action_id: minted.action_id,
                label: label.to_string(),
            });
        }
        let text = render::status_card(locale, &session, options.as_ref(), pending.len());
        self.reply_buttons(event, runtime, &text, buttons).await?;
        Ok(())
    }

    async fn handle_use(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        args: &str,
    ) -> VibexResult<()> {
        if args.is_empty() {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "Usage: /use <n|session-id>",
                    "用法：/use <序号|会话 ID>",
                    "用法：/use <序號|工作階段 ID>",
                ),
            )
            .await?;
            return Ok(());
        }
        let session_id = if let Ok(index) = args.parse::<usize>() {
            let choices = self
                .inner
                .session_choices
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            choices
                .get(&principal.principal_id)
                .and_then(|choices| choices.get(index.saturating_sub(1)))
                .cloned()
        } else {
            let sessions = self.inner.agent.list_sessions(false).await?;
            sessions
                .into_iter()
                .find(|session| {
                    session.id.as_str() == args
                        || render::short_session_id(session).eq_ignore_ascii_case(args)
                })
                .map(|session| session.id)
        };
        let Some(session_id) = session_id else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "Session not found. Send /sessions first.",
                    "找不到会话。先发送 /sessions。",
                    "找不到工作階段。先傳送 /sessions。",
                ),
            )
            .await?;
            return Ok(());
        };
        let session = self.inner.agent.get_session(&session_id).await?;
        let conn = self.open()?;
        let binding = self.make_binding(event, principal, &session, None);
        ImBindingRepository::upsert(&conn, &binding)?;
        self.reply(
            event,
            runtime,
            &format!(
                "{} #{} · {}",
                self.locale(event).text("Bound to", "已绑定", "已綁定"),
                render::short_session_id(&session),
                render::truncate(session.title.trim(), 48)
            ),
        )
        .await?;
        Ok(())
    }

    async fn handle_new(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        prompt: &str,
    ) -> VibexResult<()> {
        if prompt.trim().is_empty() {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "Usage: /new <prompt>",
                    "用法：/new <内容>",
                    "用法：/new <內容>",
                ),
            )
            .await?;
            return Ok(());
        }
        let conn = self.open()?;
        let record = ImChannelRepository::get(&conn, &event.channel_id)?.ok_or_else(|| {
            VibexError::validation("im_channel_not_found", "IM channel was not found")
        })?;
        let envelope: ImChannelConfigEnvelope =
            serde_json::from_str(&record.config_json).map_err(|_| {
                VibexError::validation(
                    "im_channel_config_invalid",
                    "IM channel configuration is not valid",
                )
            })?;
        let topic_mode = matches!(
            &envelope.config,
            ImChannelConfig::Telegram(config) if config.topic_mode
        );
        let (workspace_root, workspace_mode, runtime_selection, safety) = if let Some(defaults) =
            envelope.default_session
        {
            let runtime_selection = defaults.runtime_selection();
            (
                defaults.workspace_root,
                defaults.workspace_mode,
                runtime_selection,
                vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            )
        } else if let Some(binding) = self.binding_for(&conn, event)? {
            let session = self.inner.agent.get_session(&binding.session_id).await?;
            let selection = self
                .inner
                .agent
                .runtime_selection(&binding.session_id)
                .await?;
            (
                session.workspace_root,
                session.workspace_mode,
                selection.desired,
                session.safety,
            )
        } else {
            self.reply(
                    event,
                    runtime,
                    self.locale(event).text("This channel has no default workspace and Agent. Bind a session with /use first, or configure defaults in Vibex settings.", "这个频道没有默认工作区和 Agent。先用 /use 绑定一个会话，或在 Vibex 设置里配置默认值。", "這個頻道沒有預設工作區和 Agent。先用 /use 綁定一個工作階段，或在 Vibex 設定裡設定預設值。"),
                )
                .await?;
            return Ok(());
        };
        let session = self
            .inner
            .agent
            .create_session(CreateAgentSessionRequest {
                runtime: runtime_selection,
                workspace_root,
                workspace_mode,
                title: None,
                safety: Some(safety),
                session_id: None,
                defer_runtime_materialization: true,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await?;
        let mut reply_event = event.clone();
        if topic_mode && event.chat_type == ImChatType::Group && event.thread_key.is_empty() {
            match runtime.adapter.create_thread(&topic_title(prompt)).await {
                Ok(thread) => {
                    reply_event.thread_key = thread.thread_key;
                    reply_event.thread_kind = Some(thread.thread_kind);
                }
                Err(error) => {
                    self.reply(
                        event,
                        runtime,
                        &format!(
                            "{} {error}",
                            self.locale(event).text(
                                "Could not create a Telegram topic:",
                                "无法创建 Telegram 话题：",
                                "無法建立 Telegram 話題："
                            )
                        ),
                    )
                    .await?;
                    return Ok(());
                }
            }
        }
        let binding = self.make_binding(&reply_event, principal, &session, None);
        ImBindingRepository::upsert(&conn, &binding)?;
        self.start_live_turn(&binding);
        self.send_prompt(&reply_event, &session.id, prompt).await?;
        self.reply(
            &reply_event,
            runtime,
            &format!(
                "Created #{} · {}\nSend /status to follow it.",
                render::short_session_id(&session),
                session.title
            ),
        )
        .await?;
        Ok(())
    }

    async fn handle_stop(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        _principal: &ImPrincipalRecord,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(binding) = self.binding_for(&conn, event)? else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "No session is bound.",
                    "还没有绑定会话。",
                    "還沒有綁定工作階段。",
                ),
            )
            .await?;
            return Ok(());
        };
        self.inner.agent.interrupt(&binding.session_id).await?;
        // The live turn already says the turn ended.
        self.stop_live_turn(&binding).await;
        Ok(())
    }

    async fn handle_text_approval(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        code: &str,
        choice: ApprovalChoice,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(binding) = self.binding_for(&conn, event)? else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "No session is bound.",
                    "还没有绑定会话。",
                    "還沒有綁定工作階段。",
                ),
            )
            .await?;
            return Ok(());
        };
        let (request, target, action_card) = if code.trim().is_empty() {
            let cards =
                ImApprovalCardRepository::list_pending_for_binding(&conn, &binding.binding_id)?;
            let Some(card) = cards.first() else {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "There is no pending approval.",
                        "没有待处理的审批。",
                        "沒有待處理的審批。",
                    ),
                )
                .await?;
                return Ok(());
            };
            let Some(request) = self
                .pending_permission(&binding.session_id, Some(&card.request_id))
                .await?
            else {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That approval request is no longer pending.",
                        "那个审批请求已不再等待处理。",
                        "那個審批請求已不再等待處理。",
                    ),
                )
                .await?;
                return Ok(());
            };
            // Without a code the command names only a kind. That is enough
            // when the card has one option of the kind; with two allow
            // options of one kind (plan approval's "auto" and "bypass
            // permissions") it is not, and guessing could grant more than
            // the user meant.
            let target = text_approval_target(&request, choice);
            match target {
                TextApprovalTarget::Ambiguous => {
                    self.reply(
                        event,
                        runtime,
                        self.locale(event).text(
                            "This approval has more than one option of that kind. Tap the button you mean, or reply with its code, like /approve <code>.",
                            "这个审批有不止一个同类选项。请点你要的按钮，或回复它的短码，例如 /approve <短码>。",
                            "這個審批有不只一個同類選項。請點你要的按鈕，或回覆它的短碼，例如 /approve <短碼>。",
                        ),
                    )
                    .await?;
                    return Ok(());
                }
                TextApprovalTarget::Unavailable => {
                    self.reply(
                        event,
                        runtime,
                        self.locale(event).text(
                            "That approval option is not available.",
                            "那个审批选项不可用。",
                            "那個審批選項不可用。",
                        ),
                    )
                    .await?;
                    return Ok(());
                }
                TextApprovalTarget::Option(_) | TextApprovalTarget::AnyDeny => {}
            }
            (request, target, Some(card.card_id.clone()))
        } else {
            let Some(action) = ImActionRepository::get_pending_by_short_code(
                &conn,
                &binding.binding_id,
                &code.trim().to_uppercase(),
                unix_timestamp_ms(),
            )?
            else {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That approval code is invalid or expired.",
                        "审批短码无效或已过期。",
                        "審批短碼無效或已過期。",
                    ),
                )
                .await?;
                return Ok(());
            };
            let payload: ApprovalActionPayload = serde_json::from_str(&action.payload_json)
                .map_err(|_| {
                    VibexError::validation(
                        "im_action_payload_invalid",
                        "approval action payload is invalid",
                    )
                })?;
            let Some(request) = self
                .pending_permission(&binding.session_id, Some(&payload.request_id))
                .await?
            else {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That approval request is no longer pending.",
                        "那个审批请求已不再等待处理。",
                        "那個審批請求已不再等待處理。",
                    ),
                )
                .await?;
                return Ok(());
            };
            // The code names one exact option; the command word only has to
            // agree on allowing versus refusing.
            let Some(option) = request
                .response_options
                .iter()
                .find(|option| option.option_id == payload.option_id)
                .cloned()
            else {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That approval option is no longer available.",
                        "那个审批选项已失效。",
                        "那個審批選項已失效。",
                    ),
                )
                .await?;
                return Ok(());
            };
            if !choice.agrees_with(option.response) {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That code is for an option of the other kind. Check the code next to the option you mean.",
                        "这个短码对应的是另一类选项。请核对你要的选项旁边的短码。",
                        "這個短碼對應的是另一類選項。請核對你要的選項旁邊的短碼。",
                    ),
                )
                .await?;
                return Ok(());
            }
            if !ImActionRepository::consume(
                &conn,
                &action.action_id,
                &principal.principal_id,
                unix_timestamp_ms(),
            )? {
                self.reply(
                    event,
                    runtime,
                    self.locale(event).text(
                        "That approval was already handled.",
                        "这个审批已经处理过了。",
                        "這個審批已經處理過了。",
                    ),
                )
                .await?;
                return Ok(());
            }
            (
                request,
                TextApprovalTarget::Option(option),
                Some(action.card_id.unwrap_or_default()),
            )
        };
        let status = self
            .apply_resolution(
                event,
                runtime,
                &binding,
                &request,
                &target,
                principal,
                action_card.as_deref(),
            )
            .await?;
        self.reply_card_with(event, runtime, &status, OutboundPriority::BestEffort)
            .await?;
        Ok(())
    }

    async fn handle_unbind(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        _principal: &ImPrincipalRecord,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(binding) = self.binding_for(&conn, event)? else {
            self.reply(
                event,
                runtime,
                self.locale(event).text(
                    "This chat is not bound.",
                    "这个聊天没有绑定。",
                    "這個聊天沒有綁定。",
                ),
            )
            .await?;
            return Ok(());
        };
        ImBindingRepository::set_status(
            &conn,
            &binding.binding_id,
            ImBindingStatus::Revoked,
            unix_timestamp_ms(),
        )?;
        self.reply(
            event,
            runtime,
            self.locale(event).text(
                "This chat is no longer bound to a session.",
                "这个聊天已不再绑定会话。",
                "這個聊天已不再綁定工作階段。",
            ),
        )
        .await?;
        Ok(())
    }

    async fn handle_plain_text(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        _principal: &ImPrincipalRecord,
        text: &str,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(binding) = self.binding_for(&conn, event)? else {
            self.reply(
                event,
                runtime,
                "No session is bound. Use /sessions or /new.",
            )
            .await?;
            return Ok(());
        };
        if text.trim().is_empty() && event.attachments.is_empty() {
            return Ok(());
        }
        // The live turn is the acknowledgement; a second "Sent." line would
        // only push it up the chat.
        self.start_live_turn(&binding);
        self.send_prompt_with_attachments(event, &binding.session_id, text, &event.attachments)
            .await?;
        Ok(())
    }

    async fn send_prompt(
        &self,
        event: &ImInboundEvent,
        session_id: &VibexSessionId,
        text: &str,
    ) -> VibexResult<()> {
        self.send_prompt_with_attachments(event, session_id, text, &[])
            .await
    }

    /// Sends a user prompt, carrying the files the message brought in.
    ///
    /// The bytes travel as a `data:` URI, which is the one attachment form the
    /// Agent materializes without needing a path this process can read. The
    /// label is the file name so the transcript names it, and the MIME type is
    /// the provider's or a guess from the extension.
    async fn send_prompt_with_attachments(
        &self,
        event: &ImInboundEvent,
        session_id: &VibexSessionId,
        text: &str,
        files: &[crate::types::ImAttachment],
    ) -> VibexResult<()> {
        let runtime = self.inner.agent.runtime_selection(session_id).await?;
        // The message submission coordinator rejects a request whose
        // message-level effort disagrees with `desired_runtime`, so the value
        // has to come from the same selection this prompt carries. Hard-coding
        // `None` failed every prompt once the session had a reasoning level.
        let reasoning_effort = runtime.desired.reasoning_effort.clone();
        // The correlation this prompt carries is how the user timeline item is
        // recognized later, which is what lets an Agent reaction find the
        // message the reader actually sent.
        let correlation_id = CorrelationId::new();
        if let Some(external_message_id) = event
            .external_message_id
            .as_deref()
            .filter(|id| !id.is_empty())
        {
            self.note_prompt_target(
                &correlation_id,
                reactions::PromptTarget {
                    channel_id: event.channel_id.clone(),
                    external_chat_id: event.external_chat_id.clone(),
                    thread_key: event.thread_key.clone(),
                    external_message_id: external_message_id.to_string(),
                    created_at_ms: unix_timestamp_ms(),
                },
            );
        }
        let key = sha256_hex(&format!(
            "{}:{}:{}",
            event.channel_id, event.provider_update_id, session_id
        ));
        let attachments = files
            .iter()
            .map(|file| vibex_core::MessageAttachment {
                label: file.file_name.clone(),
                mime_type: Some(file.mime_type.clone()),
                uri: Some(format!(
                    "data:{};base64,{}",
                    file.mime_type,
                    BASE64.encode(&file.bytes)
                )),
                inline_text_offset: None,
            })
            .collect();
        self.inner
            .agent
            .submit_message(SendAgentMessageRequest {
                session_id: session_id.clone(),
                message_idempotency_key: key,
                desired_runtime: runtime.desired,
                text: text.to_string(),
                attachments,
                mentions: Vec::new(),
                reasoning_effort,
                correlation_id: Some(correlation_id),
                delivery: Default::default(),
                prompt_context: None,
                provenance: MessageProvenance::human_input(),
            })
            .await?;
        Ok(())
    }

    fn binding_for(
        &self,
        conn: &vibex_db::DbConnection,
        event: &ImInboundEvent,
    ) -> VibexResult<Option<ImBindingRecord>> {
        ImBindingRepository::get_by_target(
            conn,
            &event.channel_id,
            &event.external_chat_id,
            &event.thread_key,
        )
    }

    fn make_binding(
        &self,
        event: &ImInboundEvent,
        principal: &ImPrincipalRecord,
        session: &AgentSession,
        existing: Option<&ImBindingRecord>,
    ) -> ImBindingRecord {
        let now = unix_timestamp_ms();
        ImBindingRecord {
            binding_id: existing
                .map(|binding| binding.binding_id.clone())
                .unwrap_or_default(),
            channel_id: event.channel_id.clone(),
            external_chat_id: event.external_chat_id.clone(),
            thread_key: event.thread_key.clone(),
            thread_kind: event.thread_kind.clone(),
            session_id: session.id.clone(),
            target_bot_id: existing.and_then(|binding| binding.target_bot_id.clone()),
            created_by_principal_id: Some(principal.principal_id.clone()),
            status: ImBindingStatus::Active,
            last_delivered_sequence: 0,
            title: Some(session.title.clone()),
            title_sync_enabled: matches!(event.chat_type, ImChatType::Group)
                && !event.thread_key.is_empty(),
            provider_payload_json: None,
            created_at_ms: existing.map(|binding| binding.created_at_ms).unwrap_or(now),
            updated_at_ms: now,
        }
    }

    async fn handle_bots_command(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        args: &str,
    ) -> VibexResult<()> {
        let target_slug = args.trim();
        let conn = self.open()?;
        let bots = vibex_db::BotRepository::list(&conn, false)?;
        if target_slug.is_empty() {
            if bots.is_empty() {
                self.reply(
                    event,
                    runtime,
                    "No Bots configured yet. Create a Bot in Vibex Desktop first.",
                )
                .await?;
                return Ok(());
            }
            let mut lines =
                vec!["Available Bots (use /bots <slug> to bind this chat):".to_string()];
            for bot in bots {
                let open_count = vibex_db::BotItemRepository::list_by_bot(&conn, &bot.id, false)
                    .map(|v| v.len())
                    .unwrap_or(0);
                let state_tag = if bot.paused { "paused" } else { "active" };
                lines.push(format!(
                    "- {} (`{}`) · {} · {} open item(s)",
                    bot.name, bot.slug, state_tag, open_count
                ));
            }
            self.reply(event, runtime, &lines.join("\n")).await?;
            return Ok(());
        }

        let Some(bot) = bots.into_iter().find(|b| {
            b.slug.eq_ignore_ascii_case(target_slug) || b.name.eq_ignore_ascii_case(target_slug)
        }) else {
            self.reply(
                event,
                runtime,
                &format!("Bot `{target_slug}` was not found. Send /bots to list available Bots."),
            )
            .await?;
            return Ok(());
        };

        let existing = self.binding_for(&conn, event)?;
        let is_thread = !event.thread_key.is_empty();
        let session = if is_thread {
            let ext_ref = format!(
                "{}:{}:{}",
                event.channel_id.as_str(),
                event.external_chat_id,
                event.thread_key
            );
            if let Some(link) =
                vibex_db::BotSessionRepository::find_im_thread(&conn, &bot.id, &ext_ref)?
            {
                self.inner
                    .config
                    .agent
                    .get_session(&link.session_id)
                    .await?
            } else {
                let home_root = vibex_db::WorkspaceRepository::get(&conn, &bot.home_workspace_id)?
                    .map(|(_project, w)| w.root_path)
                    .unwrap_or_else(|| self.inner.config.home_dir.to_string_lossy().to_string());
                let default_rt = match bot.default_runtime.clone() {
                    Some(rt) => rt,
                    None => {
                        let home_sid = bot.home_session_id.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "bot_home_session_missing",
                                "bot has no home session",
                            )
                        })?;
                        self.inner
                            .config
                            .agent
                            .runtime_selection(home_sid)
                            .await?
                            .desired
                    }
                };
                let created = self
                    .inner
                    .config
                    .agent
                    .create_session(CreateAgentSessionRequest {
                        runtime: default_rt,
                        workspace_root: home_root,
                        workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                        title: Some(format!("{} (IM Thread)", bot.name)),
                        safety: Some(bot.safety.clone()),
                        session_id: None,
                        defer_runtime_materialization: true,
                        tools: bot.tools.clone(),
                        side_chat_parent_session_id: None,
                    })
                    .await?;
                vibex_db::BotSessionRepository::link(
                    &conn,
                    &vibex_core::BotSessionLink {
                        bot_id: bot.id.clone(),
                        session_id: created.id.clone(),
                        kind: vibex_core::BotSessionKind::ImThread,
                        external_ref: Some(ext_ref),
                        is_home: false,
                        created_at_ms: unix_timestamp_ms(),
                    },
                )?;
                created
            }
        } else {
            let home_sid = bot.home_session_id.as_ref().ok_or_else(|| {
                VibexError::validation("bot_home_session_missing", "bot has no home session")
            })?;
            self.inner.config.agent.get_session(home_sid).await?
        };

        let mut binding = self.make_binding(event, principal, &session, existing.as_ref());
        binding.target_bot_id = Some(bot.id.clone());
        ImBindingRepository::upsert(&conn, &binding)?;
        let _ = vibex_db::set_im_binding_target_bot(&conn, &binding.binding_id, Some(&bot.id));
        self.reply(
            event,
            runtime,
            &format!("Bound this chat to Bot **{}** (`{}`).", bot.name, bot.slug),
        )
        .await?;
        Ok(())
    }

    async fn handle_fresh_bot_chat(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(existing) = self.binding_for(&conn, event)? else {
            self.reply(
                event,
                runtime,
                "This chat is not bound to a Bot. Use /bots <slug> first.",
            )
            .await?;
            return Ok(());
        };
        let bot_id = match existing.target_bot_id.clone() {
            Some(id) => id,
            None => {
                match vibex_db::BotSessionRepository::get_by_session(&conn, &existing.session_id)? {
                    Some(link) => link.bot_id,
                    None => {
                        self.reply(event, runtime, "Current session is not attached to a Bot.")
                            .await?;
                        return Ok(());
                    }
                }
            }
        };
        let Some(bot) = vibex_db::BotRepository::get(&conn, &bot_id)? else {
            self.reply(event, runtime, "Bound Bot no longer exists.")
                .await?;
            return Ok(());
        };
        let home_root = vibex_db::WorkspaceRepository::get(&conn, &bot.home_workspace_id)?
            .map(|(_project, w)| w.root_path)
            .unwrap_or_else(|| self.inner.config.home_dir.to_string_lossy().to_string());
        let desired_rt = match bot.default_runtime.clone() {
            Some(rt) => rt,
            None => {
                self.inner
                    .config
                    .agent
                    .runtime_selection(&existing.session_id)
                    .await?
                    .desired
            }
        };
        let created = self
            .inner
            .config
            .agent
            .create_session(CreateAgentSessionRequest {
                runtime: desired_rt,
                workspace_root: home_root,
                workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                title: Some(bot.name.clone()),
                safety: Some(bot.safety.clone()),
                session_id: None,
                defer_runtime_materialization: true,
                tools: bot.tools.clone(),
                side_chat_parent_session_id: None,
            })
            .await?;
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: created.id.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: unix_timestamp_ms(),
            },
        )?;
        vibex_db::BotRepository::set_home_session(&conn, &bot.id, Some(&created.id))?;
        let mut updated = self.make_binding(event, principal, &created, Some(&existing));
        updated.target_bot_id = Some(bot.id.clone());
        ImBindingRepository::upsert(&conn, &updated)?;
        let _ = vibex_db::set_im_binding_target_bot(&conn, &updated.binding_id, Some(&bot.id));
        self.reply(
            event,
            runtime,
            &format!(
                "Started a fresh home conversation for Bot **{}**. Durable memory is preserved.",
                bot.name
            ),
        )
        .await?;
        Ok(())
    }

    async fn handle_pause_bot(
        self: &Arc<Self>,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        _principal: &ImPrincipalRecord,
        args: &str,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(existing) = self.binding_for(&conn, event)? else {
            self.reply(event, runtime, "This chat is not bound to a Bot.")
                .await?;
            return Ok(());
        };
        let bot_id = match existing.target_bot_id.clone() {
            Some(id) => id,
            None => {
                match vibex_db::BotSessionRepository::get_by_session(&conn, &existing.session_id)? {
                    Some(link) => link.bot_id,
                    None => {
                        self.reply(event, runtime, "Current session is not attached to a Bot.")
                            .await?;
                        return Ok(());
                    }
                }
            }
        };
        let Some(bot) = vibex_db::BotRepository::get(&conn, &bot_id)? else {
            self.reply(event, runtime, "Bound Bot no longer exists.")
                .await?;
            return Ok(());
        };
        let next_paused = match args.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "pause" => true,
            "off" | "false" | "resume" => false,
            _ => !bot.paused,
        };
        drop(conn);
        let updated = match self
            .inner
            .config
            .agent
            .set_bot_paused(&bot.id, next_paused)
            .await?
        {
            Some(record) => record,
            None => {
                let conn = self.open()?;
                vibex_db::BotRepository::set_paused(&conn, &bot.id, next_paused)?
            }
        };
        let msg = if updated.paused {
            format!(
                "Paused Bot **{}**. Automated routines and worker wakes are silenced until resumed.",
                updated.name
            )
        } else {
            format!("Resumed Bot **{}**.", updated.name)
        };
        self.reply(event, runtime, &msg).await?;
        Ok(())
    }

    async fn send_to_binding(
        &self,
        binding: &ImBindingRecord,
        text: &str,
    ) -> VibexResult<Option<ImSentMessage>> {
        self.send_to_binding_with(binding, text, false, OutboundPriority::Normal)
            .await
    }

    /// Sends one answer, split into as many chat messages as it needs.
    ///
    /// The parts go out in order on the same outbox, so a provider rate limit
    /// delays the tail instead of reordering it. Only the last part's id is
    /// returned: it is the one a caller could edit later.
    async fn send_answer_to_binding(
        &self,
        binding: &ImBindingRecord,
        text: &str,
    ) -> VibexResult<Option<ImSentMessage>> {
        let locale = self.locale_for_channel(&binding.channel_id);
        let parts = render::final_answer_parts(text, locale);
        let mut last = None;
        for part in parts {
            last = self
                .send_to_binding_with(binding, &part, true, OutboundPriority::Normal)
                .await?;
        }
        Ok(last)
    }

    async fn send_to_binding_with(
        &self,
        binding: &ImBindingRecord,
        text: &str,
        markdown: bool,
        priority: OutboundPriority,
    ) -> VibexResult<Option<ImSentMessage>> {
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&binding.channel_id)
            .cloned()
        else {
            return Ok(None);
        };
        let target = ImTarget {
            chat_id: binding.external_chat_id.clone(),
            thread_key: binding.thread_key.clone(),
        };
        let message_id = self.record_outbound(binding, text, "message");
        let result = runtime
            .outbox
            .send(target, text.to_string(), Vec::new(), markdown, priority)
            .await;
        self.finish_outbound(&message_id, &result);
        let sent = result.map_err(im_error_to_vibex)?;
        Ok(Some(sent))
    }

    /// Writes the row for one outbound message before the provider call.
    ///
    /// The `queued` state is what makes a restart honest: a row that never
    /// reached `sent` is a message the runtime owes the chat. Content is kept
    /// as a preview and a digest, never the full text, so the log cannot become
    /// a second transcript.
    fn record_outbound(&self, binding: &ImBindingRecord, text: &str, kind: &str) -> Option<String> {
        let conn = self.open().ok()?;
        let message_id = ImMessageId::new().into_string();
        let preview = render::truncate(text, 256);
        let record = ImMessageRecord {
            message_id: message_id.clone(),
            channel_id: binding.channel_id.clone(),
            direction: "outbound".to_string(),
            provider_update_id: None,
            external_message_id: None,
            binding_id: Some(binding.binding_id.clone()),
            principal_id: binding.created_by_principal_id.clone(),
            kind: kind.to_string(),
            content_preview: (!preview.is_empty()).then_some(preview),
            content_sha256: (!text.is_empty()).then(|| sha256_hex(text)),
            status: "queued".to_string(),
            error_code: None,
            error_detail: None,
            created_at_ms: unix_timestamp_ms(),
        };
        ImMessageRepository::insert(&conn, &record).ok()?;
        Some(message_id)
    }

    fn finish_outbound(
        &self,
        message_id: &Option<String>,
        result: &Result<ImSentMessage, ImError>,
    ) {
        let Some(message_id) = message_id.as_deref() else {
            return;
        };
        let Ok(conn) = self.open() else {
            return;
        };
        match result {
            Ok(sent) => {
                let _ = ImMessageRepository::set_status(&conn, message_id, "sent", None, None);
                let _ = ImMessageRepository::set_external_id(&conn, message_id, &sent.message_id);
            }
            Err(error) => {
                let _ = ImMessageRepository::set_status(
                    &conn,
                    message_id,
                    "failed",
                    Some(error.code()),
                    Some(&error.to_string()),
                );
            }
        }
    }

    async fn reply(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        text: &str,
    ) -> VibexResult<()> {
        self.reply_with(event, runtime, text, OutboundPriority::Normal)
            .await
    }

    async fn reply_with(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        text: &str,
        priority: OutboundPriority,
    ) -> VibexResult<()> {
        self.reply_rendered(event, runtime, text, false, priority)
            .await
    }

    /// Sends one of the channel's own cards.
    ///
    /// A card is authored Markdown — bold labels, a table, a code span — so a
    /// transport that renders it gets the markup. Text that is not the
    /// channel's own (an error, a provider message) goes through [`Self::reply`]
    /// instead, where stray punctuation cannot restyle anything.
    async fn reply_card(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        text: &str,
    ) -> VibexResult<()> {
        self.reply_card_with(event, runtime, text, OutboundPriority::Normal)
            .await
    }

    async fn reply_card_with(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        text: &str,
        priority: OutboundPriority,
    ) -> VibexResult<()> {
        // A card is Markdown for every transport: the adapter decides whether
        // that becomes HTML or the same text with its markup stripped.
        self.reply_rendered(event, runtime, text, true, priority)
            .await
    }

    async fn reply_rendered(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        text: &str,
        markdown: bool,
        priority: OutboundPriority,
    ) -> VibexResult<()> {
        let target = ImTarget {
            chat_id: event.external_chat_id.clone(),
            thread_key: event.thread_key.clone(),
        };
        let message_id = self.record_outbound_reply(event, text);
        let result = runtime
            .outbox
            .send(target, text.to_string(), Vec::new(), markdown, priority)
            .await;
        self.finish_outbound(&message_id, &result);
        result.map_err(im_error_to_vibex)?;
        Ok(())
    }

    /// The row for a reply that belongs to the chat rather than a binding.
    fn record_outbound_reply(&self, event: &ImInboundEvent, text: &str) -> Option<String> {
        let conn = self.open().ok()?;
        let message_id = ImMessageId::new().into_string();
        let preview = render::truncate(text, 256);
        let record = ImMessageRecord {
            message_id: message_id.clone(),
            channel_id: event.channel_id.clone(),
            direction: "outbound".to_string(),
            provider_update_id: None,
            external_message_id: None,
            binding_id: self
                .binding_for(&conn, event)
                .ok()
                .flatten()
                .map(|binding| binding.binding_id),
            principal_id: None,
            kind: "reply".to_string(),
            content_preview: (!preview.is_empty()).then_some(preview),
            content_sha256: (!text.is_empty()).then(|| sha256_hex(text)),
            status: "queued".to_string(),
            error_code: None,
            error_detail: None,
            created_at_ms: unix_timestamp_ms(),
        };
        ImMessageRepository::insert(&conn, &record).ok()?;
        Some(message_id)
    }

    /// The locale for a chat.
    ///
    /// The channel's own setting wins, then the host default, then English. The
    /// channel row is read rather than cached: an owner changing the language in
    /// settings expects the next reply to change with it, and the read is one
    /// indexed row per inbound message.
    fn locale(&self, event: &ImInboundEvent) -> ImLocale {
        self.locale_for_channel(&event.channel_id)
    }

    fn locale_for_channel(&self, channel_id: &ImChannelId) -> ImLocale {
        ImLocale::parse(
            self.channel_locale(channel_id)
                .as_deref()
                .or(self.inner.config.locale.as_deref()),
        )
    }

    /// The stored language tag for a channel, when one was chosen.
    fn channel_locale(&self, channel_id: &ImChannelId) -> Option<String> {
        let conn = self.open().ok()?;
        ImChannelRepository::get(&conn, channel_id)
            .ok()
            .flatten()
            .and_then(|record| record.locale)
    }

    #[allow(clippy::too_many_arguments)]
    fn audit(
        &self,
        conn: &vibex_db::DbConnection,
        channel_id: &ImChannelId,
        principal_id: Option<&ImPrincipalId>,
        action: &str,
        target_kind: Option<&str>,
        target_id: Option<&str>,
        outcome: &str,
        detail: Option<&str>,
    ) -> VibexResult<()> {
        ImAuditRepository::insert(
            conn,
            &ImAuditRecord {
                audit_id: format!("imaudit_{}", Uuid::new_v4().simple()),
                channel_id: channel_id.clone(),
                principal_id: principal_id.cloned(),
                action: action.to_string(),
                target_kind: target_kind.map(str::to_string),
                target_id: target_id.map(str::to_string),
                outcome: outcome.to_string(),
                detail_json: detail.map(str::to_string),
                created_at_ms: unix_timestamp_ms(),
            },
        )
    }
}

#[derive(Debug, Clone, Copy)]
enum ApprovalChoice {
    Approve,
    Always,
    Deny,
}

impl ApprovalChoice {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Always => "always",
            Self::Deny => "deny",
        }
    }

    const fn of(response: PermissionResponseKind) -> Self {
        match response {
            PermissionResponseKind::Approve => Self::Approve,
            PermissionResponseKind::AlwaysAllowForSession => Self::Always,
            PermissionResponseKind::Deny => Self::Deny,
        }
    }

    const fn response_kind(self) -> PermissionResponseKind {
        match self {
            Self::Approve => PermissionResponseKind::Approve,
            Self::Always => PermissionResponseKind::AlwaysAllowForSession,
            Self::Deny => PermissionResponseKind::Deny,
        }
    }

    /// Whether a command word may answer `response` when a code names the
    /// exact option: `/approve` and `/always` may pick any allow option the
    /// code names, `/deny` only a refusal. A refusal never answers as an
    /// allow, and an allow never as a refusal.
    const fn agrees_with(self, response: PermissionResponseKind) -> bool {
        matches!(
            (self, response),
            (Self::Deny, PermissionResponseKind::Deny)
                | (
                    Self::Approve | Self::Always,
                    PermissionResponseKind::Approve | PermissionResponseKind::AlwaysAllowForSession
                )
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ApprovalActionPayload {
    request_id: String,
    option_id: String,
    choice: String,
}

/// The payload behind one elicitation button.
#[derive(Debug, Serialize, Deserialize)]
struct ElicitationActionPayload {
    request_id: String,
    /// `true`/`false` for a boolean field, the option value for a choice field.
    value: String,
}

/// What an action record points at. The `kind` column already distinguishes a
/// consent from an answer; the prefix keeps the two payload shapes apart when
/// an old row is read back.
const ELICITATION_ACTION_PREFIX: &str = "elicitation:";

#[derive(Debug, Serialize, Deserialize)]
struct UiSurfaceActionButtonPayload {
    surface_id: String,
    revision: u32,
    kind: UiSurfaceImButtonKind,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum UiSurfaceImButtonKind {
    Submit {
        action_id: Option<String>,
        label: Option<String>,
        field_name: Option<String>,
        field_value: Option<String>,
    },
    Dismiss,
}

const UI_SURFACE_ACTION_PREFIX: &str = "ui_surface:";

/// What a text approval command answers on one card.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TextApprovalTarget {
    /// Exactly this provider option.
    Option(PermissionResponseOption),
    /// The card offers several refusals. Each one refuses, so the runtime's
    /// narrowest-first deny stands and no option id is sent.
    AnyDeny,
    /// More than one allow option shares the kind; only a code can say which.
    Ambiguous,
    /// The card offers nothing the command could mean.
    Unavailable,
}

/// The option a code-less `/approve`, `/always` or `/deny` stands for.
///
/// Only an unambiguous one: a single option of the kind, or several refusals.
/// `/always` on a card with no always-allow option narrows to its one-time
/// allow, never the other way round.
fn text_approval_target(request: &PermissionRequest, choice: ApprovalChoice) -> TextApprovalTarget {
    let kind = choice.response_kind();
    let mut matching = request
        .response_options
        .iter()
        .filter(|option| option.response == kind);
    match (matching.next(), matching.next()) {
        (Some(option), None) => TextApprovalTarget::Option(option.clone()),
        (Some(_), Some(_)) if kind == PermissionResponseKind::Deny => TextApprovalTarget::AnyDeny,
        (Some(_), Some(_)) => TextApprovalTarget::Ambiguous,
        (None, _) if matches!(choice, ApprovalChoice::Always) => {
            text_approval_target(request, ApprovalChoice::Approve)
        }
        (None, _) => TextApprovalTarget::Unavailable,
    }
}

/// A button's text: the provider's label, kept short enough for a chat button.
fn approval_button_label(option: &PermissionResponseOption) -> String {
    let label = option.label.trim();
    if label.is_empty() {
        return match option.response {
            PermissionResponseKind::Approve => "Approve",
            PermissionResponseKind::AlwaysAllowForSession => "Always allow",
            PermissionResponseKind::Deny => "Deny",
        }
        .to_string();
    }
    render::truncate(label, APPROVAL_BUTTON_LABEL_CHARS)
}

/// Room for the adapters' usual labels ("Yes, and bypass permissions"). A
/// longer one, such as a label quoting a command, is cut on the button; the
/// card text lists every option with its code in full.
const APPROVAL_BUTTON_LABEL_CHARS: usize = 48;

fn topic_title(prompt: &str) -> String {
    format!("Vibex · {}", render::truncate(prompt.trim(), 112))
        .chars()
        .take(128)
        .collect()
}

fn generate_pairing_code() -> String {
    let entropy = Uuid::new_v4().simple().to_string();
    let mut chars = entropy.bytes().filter_map(|byte| {
        let index = usize::from(byte) % PAIRING_CODE_ALPHABET.len();
        PAIRING_CODE_ALPHABET.get(index).copied()
    });
    let mut code = String::new();
    for _ in 0..10 {
        if let Some(byte) = chars.next() {
            code.push(char::from(byte));
        }
    }
    while code.len() < 10 {
        code.push('K');
    }
    format!("VBX-{}-{}", &code[..5], &code[5..])
}

fn action_short_code(action_id: &ImActionId) -> String {
    action_id
        .as_str()
        .rsplit('_')
        .next()
        .unwrap_or_default()
        .chars()
        .take(6)
        .collect::<String>()
        .to_uppercase()
}

/// Whether a message is a `/pair` attempt, with or without a group mention.
fn is_pairing_attempt(text: &str) -> bool {
    let text = text.trim();
    let text = text
        .strip_prefix('@')
        .and_then(|rest| rest.split_once(char::is_whitespace).map(|(_, rest)| rest))
        .map(str::trim)
        .unwrap_or(text);
    text.starts_with("/pair")
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn timeline_event_id(payload: &TimelinePayload) -> Option<&'static str> {
    match payload {
        TimelinePayload::AgentMessage(message) if message.is_final => Some("turn_complete"),
        TimelinePayload::PermissionRequest(_) => Some("permission_request"),
        TimelinePayload::PermissionResolution(_) => Some("permission_resolution"),
        TimelinePayload::ElicitationRequest(_) => Some("elicitation_request"),
        TimelinePayload::ElicitationResolution(_) => Some("elicitation_resolution"),
        TimelinePayload::UiSurface(_) => Some("ui_surface"),
        TimelinePayload::UiSurfaceAction(_) => Some("ui_surface_action"),
        TimelinePayload::Error(_) => Some("error"),
        _ => None,
    }
}

fn event_allowed(record: &ImChannelRecord, event_id: &str) -> bool {
    let filter = record
        .event_filter_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
        .filter(|filter| !filter.is_empty());
    match filter {
        Some(filter) => filter.iter().any(|id| id == event_id),
        None => vibex_core::DEFAULT_IM_EVENT_FILTER.contains(&event_id),
    }
}

fn principal_summary(record: ImPrincipalRecord) -> ImPrincipalSummary {
    ImPrincipalSummary {
        principal_id: record.principal_id,
        channel_id: record.channel_id,
        external_user_id: record.external_user_id,
        display_name: record.display_name,
        status: record.status,
        paired_at_ms: record.paired_at_ms,
        last_seen_at_ms: record.last_seen_at_ms,
        revoked_at_ms: record.revoked_at_ms,
    }
}

fn binding_summary(record: ImBindingRecord) -> ImBindingSummary {
    ImBindingSummary {
        binding_id: record.binding_id,
        channel_id: record.channel_id,
        external_chat_id: record.external_chat_id,
        thread_key: record.thread_key,
        thread_kind: record.thread_kind,
        session_id: record.session_id,
        target_bot_id: record.target_bot_id,
        status: record.status,
        title: record.title,
        last_delivered_sequence: record.last_delivered_sequence,
        updated_at_ms: record.updated_at_ms,
    }
}

fn im_error_to_vibex(error: ImError) -> VibexError {
    VibexError::process(error.code(), error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use vibex_core::{
        AgentSessionRuntimeSelectionState, ImChannelConfigEnvelope, ImTelegramConfig,
        PermissionRiskCategory, ResolveElicitationRequest, TimelineItem, TimelinePage,
    };

    struct MockAgent {
        timeline: tokio::sync::broadcast::Sender<TimelineLiveEvent>,
        sessions: tokio::sync::broadcast::Sender<AgentSession>,
        notifications: tokio::sync::broadcast::Sender<AgentNotificationIntent>,
    }

    impl MockAgent {
        fn new() -> Self {
            let (timeline, _) = tokio::sync::broadcast::channel(8);
            let (sessions, _) = tokio::sync::broadcast::channel(8);
            let (notifications, _) = tokio::sync::broadcast::channel(8);
            Self {
                timeline,
                sessions,
                notifications,
            }
        }
    }

    #[async_trait::async_trait]
    impl ImAgentPort for MockAgent {
        fn subscribe_timeline(&self) -> tokio::sync::broadcast::Receiver<TimelineLiveEvent> {
            self.timeline.subscribe()
        }

        fn subscribe_session_updates(&self) -> tokio::sync::broadcast::Receiver<AgentSession> {
            self.sessions.subscribe()
        }

        fn subscribe_notifications(
            &self,
        ) -> tokio::sync::broadcast::Receiver<AgentNotificationIntent> {
            self.notifications.subscribe()
        }

        async fn get_session(&self, _session_id: &VibexSessionId) -> VibexResult<AgentSession> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn list_sessions(&self, _include_archived: bool) -> VibexResult<Vec<AgentSession>> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn fetch_timeline(
            &self,
            _request: FetchTimelineRequest,
        ) -> VibexResult<TimelinePage> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn runtime_selection(
            &self,
            _session_id: &VibexSessionId,
        ) -> VibexResult<AgentSessionRuntimeSelectionState> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn create_session(
            &self,
            _request: CreateAgentSessionRequest,
        ) -> VibexResult<AgentSession> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn send_message(
            &self,
            _request: SendAgentMessageRequest,
        ) -> VibexResult<Vec<TimelineItem>> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn interrupt(&self, _session_id: &VibexSessionId) -> VibexResult<()> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn resolve_permission(
            &self,
            _request: ResolvePermissionRequest,
        ) -> VibexResult<TimelineItem> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }

        async fn resolve_elicitation(
            &self,
            _request: ResolveElicitationRequest,
        ) -> VibexResult<TimelineItem> {
            Err(VibexError::process(
                "mock_agent",
                "not implemented in this test",
            ))
        }
    }

    async fn service() -> (ImChannelService, tempfile::TempDir) {
        static SECRET_ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        let secret_dir = SECRET_ROOT.get_or_init(|| tempdir().expect("im-channel test secret dir"));
        vibex_config_switch::secrets::configure_provider_secret_store(
            vibex_config_switch::secrets::ProviderSecretStoreConfig::host_file(secret_dir.path()),
        );
        let dir = tempdir().expect("temp dir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = vibex_db::open_database(&db_path).expect("open db");
        vibex_db::apply_migrations(&mut conn).expect("migrate");
        let service = ImChannelService::new(ImChannelServiceConfig {
            db_path,
            home_dir: dir.path().to_path_buf(),
            agent: Arc::new(MockAgent::new()),
            telegram_api_base: None,
            lark_api_base: None,
            locale: None,
        })
        .expect("service");
        (service, dir)
    }

    fn telegram_draft() -> ImChannelDraft {
        ImChannelDraft {
            display_name: "Test bot".to_string(),
            config: ImChannelConfig::Telegram(ImTelegramConfig {
                chat_id: "-100123".to_string(),
                topic_mode: false,
                require_mention_in_groups: true,
            }),
            default_session: None,
            event_filter: Vec::new(),
            locale: None,
        }
    }

    #[tokio::test]
    async fn channel_can_be_created_configured_and_paired() {
        let (service, _dir) = service().await;
        let channel = service
            .create_channel(telegram_draft())
            .await
            .expect("create channel");
        assert!(!channel.enabled);
        assert!(!channel.configured);

        service
            .set_bot_token(&channel.channel_id, "123456:test-token")
            .await
            .expect("set token");
        let channels = service.list_channels().await.expect("list channels");
        assert_eq!(channels.len(), 1);
        assert!(channels[0].configured);
        assert!(!channels[0].enabled);

        let pairing = service
            .create_pairing_code(ImPairingRequest {
                channel_id: channel.channel_id.clone(),
                ttl_ms: Some(60_000),
                scope: ImPairingScope::Direct,
                target_chat_id: None,
            })
            .await
            .expect("pairing code");
        assert!(pairing.code.starts_with("VBX-"));
    }

    #[tokio::test]
    async fn default_session_round_trips_through_channel_config() {
        let (service, _dir) = service().await;
        let channel = service
            .create_channel(telegram_draft())
            .await
            .expect("create channel");
        let selection = vibex_core::SessionRuntimeSelection::provider(
            vibex_core::AgentId::parse("claude").expect("agent"),
            vibex_core::ProviderProfileId::new(),
            "test-model",
        );
        let defaults = ImSessionDefaults {
            workspace_root: "/tmp/vibex-default".to_string(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: selection.agent_id.clone(),
            auth_source: selection.auth_source.clone(),
            model: selection.model.clone(),
            reasoning_effort: selection.reasoning_effort.clone(),
            mode_id: selection.mode_id.clone(),
            config_values: selection.config_values.clone(),
        };
        let summary = service
            .set_default_session(&channel.channel_id, Some(defaults.clone()))
            .await
            .expect("set default");
        assert_eq!(summary.default_session, Some(defaults));
        let summary = service
            .set_default_session(&channel.channel_id, None)
            .await
            .expect("clear default");
        assert!(summary.default_session.is_none());
    }

    #[test]
    fn topic_title_is_bounded_and_prefixed() {
        let title = topic_title(&"x".repeat(300));
        assert!(title.starts_with("Vibex · "));
        assert!(title.chars().count() <= 128);
    }

    #[test]
    fn pairing_code_shape_is_stable() {
        let code = generate_pairing_code();
        assert_eq!(code.len(), 15);
        assert!(code.starts_with("VBX-"));
        assert_eq!(code.chars().filter(|ch| *ch == '-').count(), 2);
    }

    #[test]
    fn always_falls_back_to_approve_when_provider_has_no_always_option() {
        let request = PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: VibexSessionId::new(),
            project_id: None,
            workspace_id: None,
            provider_request_id: None,
            risk_category: PermissionRiskCategory::Command,
            title: "Run tests".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
            ],
            response_options: vec![
                PermissionResponseOption {
                    option_id: "allow".to_string(),
                    label: "Allow".to_string(),
                    response: PermissionResponseKind::Approve,
                },
                PermissionResponseOption {
                    option_id: "deny".to_string(),
                    label: "Deny".to_string(),
                    response: PermissionResponseKind::Deny,
                },
            ],
            status: PermissionRequestStatus::Pending,
            requested_at_ms: 1,
            expires_at_ms: None,
        };
        let TextApprovalTarget::Option(option) =
            text_approval_target(&request, ApprovalChoice::Always)
        else {
            panic!("fallback option");
        };
        assert_eq!(option.option_id, "allow");
        assert_eq!(option.response, PermissionResponseKind::Approve);
    }

    /// Claude's plan approval, with the option ids `claude-agent-acp` sends.
    fn plan_approval() -> PermissionRequest {
        let option = |id: &str, label: &str, response| PermissionResponseOption {
            option_id: id.to_string(),
            label: label.to_string(),
            response,
        };
        PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: VibexSessionId::new(),
            project_id: None,
            workspace_id: None,
            provider_request_id: None,
            risk_category: PermissionRiskCategory::Command,
            title: "Ready to code?".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::AlwaysAllowForSession,
                PermissionResponseKind::Deny,
            ],
            response_options: vec![
                option(
                    "exit-plan-bypass",
                    "Yes, and bypass permissions",
                    PermissionResponseKind::AlwaysAllowForSession,
                ),
                option(
                    "exit-plan-auto",
                    "Yes, and use auto mode",
                    PermissionResponseKind::AlwaysAllowForSession,
                ),
                option(
                    "exit-plan-default",
                    "Yes, manually approve edits",
                    PermissionResponseKind::Approve,
                ),
                option("reject", "No, keep planning", PermissionResponseKind::Deny),
            ],
            status: PermissionRequestStatus::Pending,
            requested_at_ms: 1,
            expires_at_ms: None,
        }
    }

    #[test]
    fn a_kind_only_command_never_guesses_between_two_allow_options() {
        let request = plan_approval();
        assert_eq!(
            text_approval_target(&request, ApprovalChoice::Always),
            TextApprovalTarget::Ambiguous,
            "/always must not pick bypass for a user who meant auto"
        );
        assert_eq!(
            text_approval_target(&request, ApprovalChoice::Approve),
            TextApprovalTarget::Option(request.response_options[2].clone())
        );
        assert_eq!(
            text_approval_target(&request, ApprovalChoice::Deny),
            TextApprovalTarget::Option(request.response_options[3].clone())
        );
    }

    #[test]
    fn several_refusals_leave_the_choice_to_the_runtime() {
        let mut request = plan_approval();
        request.response_options.push(PermissionResponseOption {
            option_id: "reject-forever".to_string(),
            label: "No, never".to_string(),
            response: PermissionResponseKind::Deny,
        });
        assert_eq!(
            text_approval_target(&request, ApprovalChoice::Deny),
            TextApprovalTarget::AnyDeny
        );
        request.response_options.clear();
        assert_eq!(
            text_approval_target(&request, ApprovalChoice::Approve),
            TextApprovalTarget::Unavailable
        );
    }

    #[test]
    fn a_code_answers_only_with_a_command_of_the_same_direction() {
        use PermissionResponseKind::{AlwaysAllowForSession, Approve, Deny};
        assert!(ApprovalChoice::Approve.agrees_with(AlwaysAllowForSession));
        assert!(ApprovalChoice::Always.agrees_with(Approve));
        assert!(ApprovalChoice::Deny.agrees_with(Deny));
        assert!(!ApprovalChoice::Deny.agrees_with(Approve));
        assert!(!ApprovalChoice::Deny.agrees_with(AlwaysAllowForSession));
        assert!(!ApprovalChoice::Approve.agrees_with(Deny));
        assert!(!ApprovalChoice::Always.agrees_with(Deny));
    }

    #[test]
    fn a_button_carries_the_provider_label() {
        let request = plan_approval();
        assert_eq!(
            approval_button_label(&request.response_options[1]),
            "Yes, and use auto mode"
        );
        let unnamed = PermissionResponseOption {
            option_id: "x".to_string(),
            label: "  ".to_string(),
            response: PermissionResponseKind::AlwaysAllowForSession,
        };
        assert_eq!(approval_button_label(&unnamed), "Always allow");
        let long = PermissionResponseOption {
            option_id: "x".to_string(),
            label: "y".repeat(200),
            response: PermissionResponseKind::Approve,
        };
        assert!(approval_button_label(&long).chars().count() <= APPROVAL_BUTTON_LABEL_CHARS + 1);
    }

    #[test]
    fn channel_kind_comes_from_the_draft_platform() {
        let draft = ImChannelDraft {
            display_name: "Lark acceptance".to_string(),
            config: ImChannelConfig::Lark(vibex_core::ImLarkConfig {
                app_id: "cli_test".to_string(),
                chat_id: None,
                transport: ImLarkTransport::LongConnection,
                region: vibex_core::ImLarkRegion::Feishu,
            }),
            default_session: None,
            event_filter: Vec::new(),
            locale: None,
        };
        assert_eq!(draft.config.kind(), vibex_core::ImChannelKind::Lark);
    }

    #[test]
    fn a_group_code_names_its_chat_and_a_direct_code_names_kind_only() {
        let direct = ImPairingScope::Direct;
        assert_eq!(direct.as_str(), "dm");
        assert_eq!(ImPairingScope::parse("dm"), Some(direct));
        let group = ImPairingScope::Group;
        assert_eq!(group.as_str(), "group");
        assert_eq!(ImPairingScope::parse("group"), Some(group));
        assert_eq!(ImPairingScope::parse("anything"), None);
        // The stored scope column round-trips through the parser the claim path
        // uses, so a row written by an older build still reads as a direct code.
        assert_eq!(ImPairingScope::parse("dm"), Some(ImPairingScope::Direct));
    }

    #[test]
    fn default_event_filter_keeps_approvals_and_drops_prompt_echo() {
        let record = ImChannelRecord {
            channel_id: ImChannelId::new(),
            display_name: "Test".to_string(),
            kind: vibex_core::ImChannelKind::Telegram,
            enabled: true,
            config_json: serde_json::to_string(&ImChannelConfigEnvelope::new(
                ImChannelConfig::Telegram(ImTelegramConfig {
                    chat_id: "-100".to_string(),
                    topic_mode: false,
                    require_mention_in_groups: true,
                }),
            ))
            .expect("config"),
            event_filter_json: None,
            locale: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        assert!(event_allowed(&record, "permission_request"));
        assert!(event_allowed(&record, "turn_complete"));
        assert!(!event_allowed(&record, "user_prompt_sent"));
    }

    #[test]
    fn claim_forge_card_delivery_evicts_fifo_across_1024_boundary_and_recovers_poisoned_mutex() {
        let dir = tempdir().expect("tempdir");
        let service = ImChannelService::new(ImChannelServiceConfig {
            db_path: dir.path().join("im.db"),
            home_dir: dir.path().to_path_buf(),
            agent: Arc::new(MockAgent::new()),
            telegram_api_base: None,
            lark_api_base: None,
            locale: None,
        })
        .expect("service");
        let binding_id = ImBindingId::new();

        // Fill all 1024 slots of the dedup ring.
        for i in 0..1024 {
            assert!(
                service.claim_forge_card_delivery(&binding_id, &format!("offer-{i}")),
                "first claim for offer-{i} must succeed"
            );
        }
        assert!(
            !service.claim_forge_card_delivery(&binding_id, "offer-0"),
            "oldest key still within capacity must stay deduplicated"
        );
        assert!(
            !service.claim_forge_card_delivery(&binding_id, "offer-1023"),
            "newest key must stay deduplicated"
        );

        // Push 3 more distinct keys past the 1024 boundary: only offer-0, offer-1, offer-2 evict.
        for i in 1024..1027 {
            assert!(
                service.claim_forge_card_delivery(&binding_id, &format!("offer-{i}")),
                "new key offer-{i} past boundary must succeed"
            );
        }
        for i in 3..1027 {
            assert!(
                !service.claim_forge_card_delivery(&binding_id, &format!("offer-{i}")),
                "recent key offer-{i} must remain deduplicated across the 1024 boundary"
            );
        }
        // Oldest keys were evicted in FIFO order.
        assert!(
            service.claim_forge_card_delivery(&binding_id, "offer-0"),
            "evicted oldest key offer-0 should be claimable again"
        );
        // Re-inserting offer-0 evicted offer-3 (the next oldest key), while offer-4..=1026 stay.
        assert!(
            !service.claim_forge_card_delivery(&binding_id, "offer-4"),
            "offer-4 must still remain deduplicated"
        );
        assert!(
            service.claim_forge_card_delivery(&binding_id, "offer-3"),
            "offer-3 should now have been evicted in FIFO order"
        );

        // Poison the mutex and confirm claim_forge_card_delivery recovers instead of disabling dedup.
        let inner = Arc::clone(&service.inner);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = inner.sent_forge_cards.lock().expect("lock before panic");
            panic!("intentional poison");
        }));
        assert!(
            service.inner.sent_forge_cards.lock().is_err(),
            "mutex must be poisoned for recovery test"
        );
        assert!(
            !service.claim_forge_card_delivery(&binding_id, "offer-1026"),
            "existing recent key must remain deduplicated after mutex poisoning"
        );
        assert!(
            service.claim_forge_card_delivery(&binding_id, "after-poison"),
            "new key after mutex poisoning must be claimed once"
        );
        assert!(
            !service.claim_forge_card_delivery(&binding_id, "after-poison"),
            "duplicate key after mutex poisoning must still be deduplicated"
        );
    }

    #[test]
    fn noop_sessions_and_session_choices_enforce_1024_bound_and_refresh_in_place() {
        let mut noop = BoundedSessionSet::default();
        let mut session_ids = Vec::with_capacity(NOOP_SESSIONS_CAPACITY + 5);
        for _ in 0..(NOOP_SESSIONS_CAPACITY + 5) {
            session_ids.push(VibexSessionId::new());
        }

        // Fill to capacity 1,024.
        for id in &session_ids[..NOOP_SESSIONS_CAPACITY] {
            noop.insert(id.clone());
        }
        assert_eq!(noop.len(), NOOP_SESSIONS_CAPACITY);
        assert_eq!(noop.queue_len(), NOOP_SESSIONS_CAPACITY);
        assert!(noop.contains(&session_ids[0]));

        // Re-inserting session_ids[0] refreshes it to the back without duplicate queue entries.
        noop.insert(session_ids[0].clone());
        assert_eq!(noop.len(), NOOP_SESSIONS_CAPACITY);
        assert_eq!(noop.queue_len(), NOOP_SESSIONS_CAPACITY);

        // Inserting 5 fresh routine sessions past 1,024 evicts session_ids[1..=5], keeping [0].
        for id in &session_ids[NOOP_SESSIONS_CAPACITY..] {
            noop.insert(id.clone());
        }
        assert_eq!(noop.len(), NOOP_SESSIONS_CAPACITY);
        assert_eq!(noop.queue_len(), NOOP_SESSIONS_CAPACITY);
        assert!(
            noop.contains(&session_ids[0]),
            "refreshed session must survive oldest eviction"
        );
        for id in &session_ids[1..=5] {
            assert!(
                !noop.contains(id),
                "oldest unrefreshed routine session must be evicted"
            );
        }
        for id in &session_ids[NOOP_SESSIONS_CAPACITY..] {
            assert!(noop.contains(id));
        }

        // Explicit remove frees both set and queue cleanly.
        assert!(noop.remove(&session_ids[0]));
        assert!(!noop.contains(&session_ids[0]));
        assert_eq!(noop.len(), NOOP_SESSIONS_CAPACITY - 1);
        assert_eq!(noop.queue_len(), NOOP_SESSIONS_CAPACITY - 1);

        // Same 1,024 bound + in-place update/refresh for session_choices.
        let mut choices = BoundedChoiceMap::default();
        let mut principals = Vec::with_capacity(SESSION_CHOICES_CAPACITY + 3);
        for _ in 0..(SESSION_CHOICES_CAPACITY + 3) {
            principals.push(ImPrincipalId::new());
        }
        for (idx, principal_id) in principals[..SESSION_CHOICES_CAPACITY].iter().enumerate() {
            choices.insert(principal_id.clone(), vec![session_ids[idx].clone()]);
        }
        assert_eq!(choices.len(), SESSION_CHOICES_CAPACITY);
        assert_eq!(choices.queue_len(), SESSION_CHOICES_CAPACITY);

        // Updating principals[0] replaces value in place and refreshes recency.
        choices.insert(
            principals[0].clone(),
            vec![session_ids[NOOP_SESSIONS_CAPACITY].clone()],
        );
        assert_eq!(choices.len(), SESSION_CHOICES_CAPACITY);
        assert_eq!(choices.queue_len(), SESSION_CHOICES_CAPACITY);
        assert_eq!(
            choices.get(&principals[0]),
            Some(&vec![session_ids[NOOP_SESSIONS_CAPACITY].clone()])
        );

        // Inserting 3 new principals evicts principals[1..=3], keeping principals[0].
        for principal_id in &principals[SESSION_CHOICES_CAPACITY..] {
            choices.insert(principal_id.clone(), vec![session_ids[0].clone()]);
        }
        assert_eq!(choices.len(), SESSION_CHOICES_CAPACITY);
        assert_eq!(choices.queue_len(), SESSION_CHOICES_CAPACITY);
        assert!(choices.get(&principals[0]).is_some());
        for principal_id in &principals[1..=3] {
            assert!(choices.get(principal_id).is_none());
        }
        assert!(choices.remove(&principals[0]).is_some());
        assert_eq!(choices.len(), SESSION_CHOICES_CAPACITY - 1);
        assert_eq!(choices.queue_len(), SESSION_CHOICES_CAPACITY - 1);
    }

    #[tokio::test]
    async fn service_recovers_poisoned_status_session_choices_and_noop_mutexes() {
        let dir = tempdir().expect("tempdir");
        let service = Arc::new(
            ImChannelService::new(ImChannelServiceConfig {
                db_path: dir.path().join("im.db"),
                home_dir: dir.path().to_path_buf(),
                agent: Arc::new(MockAgent::new()),
                telegram_api_base: None,
                lark_api_base: None,
                locale: None,
            })
            .expect("service"),
        );

        // 1. Poison a channel status mutex and confirm status_for + disconnect_channel recover.
        let channel_id = ImChannelId::new();
        let slot = service.status_slot(&channel_id).await;
        {
            let mut status = slot.lock().unwrap();
            status.state = ImChannelState::Connected;
            status.generation = 7;
        }
        let slot_for_poison = Arc::clone(&slot);
        let _ = std::thread::spawn(move || {
            let _guard = slot_for_poison.lock().unwrap();
            panic!("intentional status poison");
        })
        .join();
        assert!(slot.is_poisoned());

        let snapshot = service.status_for(&channel_id, true).await;
        assert_eq!(snapshot.state, ImChannelState::Connected);
        assert_eq!(snapshot.generation, 7);

        service.disconnect_channel(&channel_id).await;
        let stopped = service.status_for(&channel_id, true).await;
        assert_eq!(stopped.state, ImChannelState::Stopped);

        // 2. Poison noop_sessions and confirm handle_timeline_event still records & clears noop state.
        let mut conn = service.open().expect("open db");
        vibex_db::apply_migrations(&mut conn).expect("migrate db");
        drop(conn);

        let inner_for_noop = Arc::clone(&service.inner);
        let _ = std::thread::spawn(move || {
            let _guard = inner_for_noop.noop_sessions.lock().unwrap();
            panic!("intentional noop_sessions poison");
        })
        .join();
        assert!(service.inner.noop_sessions.is_poisoned());

        let sid = VibexSessionId::new();
        let noop_event = TimelineLiveEvent {
            session_id: sid.clone(),
            sequence: 1,
            item: vibex_core::TimelineItem {
                id: vibex_core::TimelineItemId::new(),
                session_id: sid.clone(),
                sequence: 1,
                timestamp_ms: unix_timestamp_ms(),
                source: vibex_core::TimelineSource::System,
                kind: vibex_core::TimelineItemKind::SystemNotice,
                correlation_id: None,
                provider_correlation_id: Some(format!(
                    "{}test-1",
                    vibex_core::BOT_NOOP_CORRELATION_PREFIX
                )),
                redaction_state: vibex_core::TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                    level: vibex_core::SystemNoticeLevel::Info,
                    message: "noop".to_string(),
                }),
            },
        };
        service
            .handle_timeline_event(noop_event)
            .await
            .expect("noop event succeeds after poison");
        assert!(
            service
                .inner
                .noop_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&sid)
        );

        let user_event = TimelineLiveEvent {
            session_id: sid.clone(),
            sequence: 2,
            item: vibex_core::TimelineItem {
                id: vibex_core::TimelineItemId::new(),
                session_id: sid.clone(),
                sequence: 2,
                timestamp_ms: unix_timestamp_ms(),
                source: vibex_core::TimelineSource::User,
                kind: vibex_core::TimelineItemKind::UserMessage,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: vibex_core::TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "hello".to_string(),
                    ..vibex_core::UserMessagePayload::default()
                }),
            },
        };
        service
            .handle_timeline_event(user_event)
            .await
            .expect("user message clears noop after poison");
        assert!(
            !service
                .inner
                .noop_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&sid)
        );

        // 3. Poison session_choices and confirm lookup/insert recover cleanly.
        let inner_for_choices = Arc::clone(&service.inner);
        let _ = std::thread::spawn(move || {
            let _guard = inner_for_choices.session_choices.lock().unwrap();
            panic!("intentional session_choices poison");
        })
        .join();
        assert!(service.inner.session_choices.is_poisoned());

        let principal_id = ImPrincipalId::new();
        service
            .inner
            .session_choices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(principal_id.clone(), vec![sid.clone()]);
        assert_eq!(
            service
                .inner
                .session_choices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&principal_id),
            Some(&vec![sid])
        );
    }
}
