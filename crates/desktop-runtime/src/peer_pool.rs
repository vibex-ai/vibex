//! Runtime-level remote peer pool abstraction and background event pump for
//! cross-instance Bot worker orchestration.
//!
//! `vibex-desktop-runtime` cannot depend on `vibex-backend` or
//! `vibex-remote-client` without introducing a workspace cycle (since
//! `vibex-backend`'s `native` feature depends on `vibex-desktop-runtime`).
//! Instead, this module defines minimal `vibex-core`-only traits
//! ([`PeerRuntimeClient`], [`PeerRuntimePool`], [`PeerEventSubscription`])
//! injected at host startup by `apps/desktop` (wrapping `RuntimePool`) and
//! `apps/server` (wrapping headless `WebRemoteBackend` connections).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;
use vibex_core::{
    AgentSession, AgentSessionState, BotEvent, BotRemoteApprovalKind, BotRemoteApprovalStatus,
    BotRemoteDelegationKind, BotRemoteDelegationRecord, BotRemoteDelegationStatus,
    CreateAgentSessionRequest, DiscoverablePeerBotSummary, ErrorCategory, FetchTimelineRequest,
    PeerCollaborationPhase, PeerCollaborationStatusResponse, PeerCollaborationUpdatedEvent,
    PeerInstanceSummary, PeerWorkspaceSummary, PermissionRequest, PermissionRequestStatus,
    REMOTE_CAPABILITY_BOT_EVENTS_V1, RemoteBotAction, RequestId, ResolvePermissionRequest,
    SendAgentMessageRequest, SessionRuntimeOptionCatalog, SteerAgentMessageRequest,
    SteerAgentMessageResult, TimelineItem, TimelinePage, TimelinePayload, VibexError, VibexResult,
    VibexSessionId, normalize_peer_instance_id, unix_timestamp_ms,
};
use vibex_db::{
    BotRemoteApprovalRepository, BotRemoteDelegationRepository, DbConnectionPool,
    PeerInstanceRepository,
};

pub type PeerFuture<'a, T> = Pin<Box<dyn Future<Output = VibexResult<T>> + Send + 'a>>;

/// Live event emitted by a remote peer instance's event subscription.
#[derive(Debug, Clone)]
pub enum PeerLiveEvent {
    SessionStateChanged {
        session_id: VibexSessionId,
        state: AgentSessionState,
    },
    TimelineItem {
        session_id: VibexSessionId,
        sequence: i64,
        item: Box<TimelineItem>,
    },
    PermissionRequested {
        session_id: VibexSessionId,
        request: Box<PermissionRequest>,
    },
    PermissionResolved {
        session_id: VibexSessionId,
        request_id: RequestId,
    },
    Disconnected {
        reason: Option<String>,
    },
    Reconnected,
}

/// Async stream of [`PeerLiveEvent`]s from one remote Vibex instance.
pub trait PeerEventSubscription: Send + Sync {
    fn next(&mut self) -> PeerFuture<'_, Option<PeerLiveEvent>>;
}

/// Async stream of live [`BotEvent`]s pushed over `bot_events.v1` from one remote Vibex instance.
pub trait PeerBotEventSubscription: Send + Sync {
    fn next(&mut self) -> PeerFuture<'_, Option<BotEvent>>;
}

/// Minimal remote Vibex runtime client used by `VibexUseService` and
/// `BotService` to discover workspaces, dispatch workers, read timelines,
/// interrupt/cancel runs, and resolve remote approval cards.
pub trait PeerRuntimeClient: Send + Sync {
    fn instance_id(&self) -> &str;
    fn display_name(&self) -> String;
    fn is_online(&self) -> bool;
    /// Returns `Some(true)` when the active transport is currently routed over
    /// Relay, `Some(false)` when Direct, or `None` when offline/unknown.
    fn is_relay_route(&self) -> Option<bool> {
        None
    }
    /// Negotiated server capabilities advertised by this remote peer during hello.
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }

    fn list_workspaces(&self) -> PeerFuture<'_, Vec<PeerWorkspaceSummary>>;
    fn list_runtime_options(&self) -> PeerFuture<'_, SessionRuntimeOptionCatalog>;
    fn list_sessions(&self, include_archived: bool) -> PeerFuture<'_, Vec<AgentSession>>;
    fn create_session(&self, request: CreateAgentSessionRequest) -> PeerFuture<'_, AgentSession>;
    fn open_session(&self, session_id: VibexSessionId) -> PeerFuture<'_, AgentSession>;
    fn send_message(
        &self,
        request: SendAgentMessageRequest,
        idempotency_key: Option<String>,
    ) -> PeerFuture<'_, Vec<TimelineItem>>;
    fn native_steering_supported(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }
    fn steer_message(
        &self,
        _request: SteerAgentMessageRequest,
        _idempotency_key: Option<String>,
    ) -> PeerFuture<'_, SteerAgentMessageResult> {
        Box::pin(async {
            Err(VibexError::capability(
                "provider_steering_unsupported",
                "remote peer does not support native steering",
            ))
        })
    }
    fn fetch_timeline(&self, request: FetchTimelineRequest) -> PeerFuture<'_, TimelinePage>;
    fn interrupt(&self, session_id: VibexSessionId) -> PeerFuture<'_, bool>;
    fn resolve_permission(&self, request: ResolvePermissionRequest)
    -> PeerFuture<'_, TimelineItem>;
    fn subscribe_events(&self) -> PeerFuture<'_, Box<dyn PeerEventSubscription>>;
    fn subscribe_bot_events(&self) -> PeerFuture<'_, Box<dyn PeerBotEventSubscription>> {
        Box::pin(async {
            Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_bot_events_unsupported",
                "remote peer client does not support bot_events.v1 subscriptions",
            ))
        })
    }
    fn execute_bot_action(&self, action: RemoteBotAction) -> PeerFuture<'_, serde_json::Value>;
}

/// Pool of connected remote Vibex peer instances injected by the host process
/// (`apps/desktop` or `apps/server`).
pub trait PeerRuntimePool: Send + Sync {
    fn list_peers(&self) -> Vec<PeerInstanceSummary>;
    fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>>;
    fn is_peer_online(&self, instance_id: &str) -> bool {
        self.get_peer(instance_id)
            .is_some_and(|client| client.is_online())
    }
    fn refresh_from_registry(&self) {}

    /// Claims a one-time `PeerBotOnly` reciprocal pairing link sent by an
    /// authenticated peer so both sides establish bidirectional Bot Link
    /// visibility without creating crate cycles in `vibex-desktop-runtime`.
    fn claim_reciprocal_peer_link(
        &self,
        _pairing_link: String,
        _sender_display_name: Option<String>,
        _default_preset: vibex_core::BotPeerLinkPreset,
    ) -> PeerFuture<'_, vibex_core::PeerInstanceRecord> {
        Box::pin(async {
            Err(VibexError::capability(
                "reciprocal_peer_link_unsupported",
                "this host does not support automatic reciprocal Bot Link pairing",
            ))
        })
    }
}

/// Default no-op pool installed before a host attaches a real remote pool.
#[derive(Debug, Default)]
pub struct NoopPeerRuntimePool;

impl PeerRuntimePool for NoopPeerRuntimePool {
    fn list_peers(&self) -> Vec<PeerInstanceSummary> {
        Vec::new()
    }

    fn get_peer(&self, _instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
        None
    }
}

/// Callbacks wired by `BotHandle` so the background peer event pump can emit
/// authoritative `BotEvent`s and wake parent Bots when remote workers finish.
#[derive(Clone)]
pub struct PeerPumpCallbacks {
    pub emit_bot_event: Arc<dyn Fn(BotEvent) + Send + Sync>,
    pub wake_parent_on_terminal: Arc<dyn Fn(BotRemoteDelegationRecord) + Send + Sync>,
}

/// Shared handle owned by `DesktopRuntime`, `BotHandle`, and `VibexUseService`.
#[derive(Clone)]
pub struct PeerPoolHandle {
    db_pool: DbConnectionPool,
    pool: Arc<RwLock<Arc<dyn PeerRuntimePool>>>,
    callbacks: Arc<RwLock<Option<PeerPumpCallbacks>>>,
    pumps: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
    progress_notify: Arc<Notify>,
    /// Remote sessions currently undergoing a deliberate parent-initiated
    /// interrupt-and-send transition. Transient `Idle` updates observed while
    /// `in_flight > 0` are suppressed immediately; once the replacement send
    /// succeeds, `verify_next_idle` arms a live `open_session` check so delayed
    /// async `Idle` frames from the deliberate interrupt never prematurely
    /// complete the delegation.
    suppressed_idle_sessions:
        Arc<Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>>,
}

const MAX_SUPPRESSED_IDLE_SESSIONS: usize = 1_024;
static SUPPRESSED_IDLE_TOUCH_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Default)]
struct RemoteIdleSuppressionState {
    in_flight: usize,
    verify_next_idle: bool,
    last_touched_seq: u64,
}

/// RAII guard suppressing transient remote `Idle` completion/wake events while
/// `remote_send_message` performs a deliberate interrupt-and-send transition.
pub struct RemoteIdleSuppressionGuard {
    suppressed: Arc<Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>>,
    key: (String, VibexSessionId),
    verify_after_drop: bool,
}

impl RemoteIdleSuppressionGuard {
    /// Arms post-drop verification so delayed async `SessionStateChanged(Idle)`
    /// events from our deliberate interrupt are checked against the remote
    /// session's live state before marking the delegation completed.
    pub fn arm_post_send_verification(&mut self) {
        self.verify_after_drop = true;
    }
}

impl Drop for RemoteIdleSuppressionGuard {
    fn drop(&mut self) {
        let mut guard = self
            .suppressed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get_mut(&self.key) {
            entry.in_flight = entry.in_flight.saturating_sub(1);
            if self.verify_after_drop {
                entry.verify_next_idle = true;
                entry.last_touched_seq =
                    SUPPRESSED_IDLE_TOUCH_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if entry.in_flight == 0 && !entry.verify_next_idle {
                guard.remove(&self.key);
            }
        }
    }
}

impl PeerPoolHandle {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_pool: DbConnectionPool::new(db_path),
            pool: Arc::new(RwLock::new(Arc::new(NoopPeerRuntimePool))),
            callbacks: Arc::new(RwLock::new(None)),
            pumps: Arc::new(Mutex::new(HashMap::new())),
            progress_notify: Arc::new(Notify::new()),
            suppressed_idle_sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn begin_remote_idle_suppression(
        &self,
        instance_id: String,
        session_id: VibexSessionId,
    ) -> RemoteIdleSuppressionGuard {
        let key = (instance_id, session_id);
        let seq = SUPPRESSED_IDLE_TOUCH_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut guard = self
            .suppressed_idle_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !guard.contains_key(&key) {
            while guard.len() >= MAX_SUPPRESSED_IDLE_SESSIONS {
                let victim = guard
                    .iter()
                    .filter(|(_, state)| state.in_flight == 0)
                    .min_by_key(|(_, state)| state.last_touched_seq)
                    .or_else(|| guard.iter().min_by_key(|(_, state)| state.last_touched_seq))
                    .map(|(victim_key, _)| victim_key.clone());
                match victim {
                    Some(victim_key) => {
                        guard.remove(&victim_key);
                    }
                    None => break,
                }
            }
        }
        let entry = guard.entry(key.clone()).or_default();
        entry.in_flight += 1;
        entry.last_touched_seq = seq;
        drop(guard);
        RemoteIdleSuppressionGuard {
            suppressed: Arc::clone(&self.suppressed_idle_sessions),
            key,
            verify_after_drop: false,
        }
    }

    /// Replaces the underlying host peer pool (for example when `apps/desktop`
    /// connects its `RuntimePool` or `apps/server` boots its headless peer
    /// manager) and immediately resumes pumps for any active remote delegations.
    pub fn attach_pool(&self, pool: Arc<dyn PeerRuntimePool>) {
        *self
            .pool
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = pool;
        self.ensure_pumps_for_active_delegations();
    }

    pub fn attach_callbacks(&self, callbacks: PeerPumpCallbacks) {
        *self
            .callbacks
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(callbacks);
    }

    fn current_pool(&self) -> Arc<dyn PeerRuntimePool> {
        Arc::clone(
            &self
                .pool
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    fn current_callbacks(&self) -> Option<PeerPumpCallbacks> {
        self.callbacks
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn progress_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.progress_notify)
    }

    pub fn notify_progress(&self) {
        self.progress_notify.notify_waiters();
    }

    pub fn refresh_from_registry(&self) {
        self.current_pool().refresh_from_registry();
    }

    pub fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
        let normalized = normalize_peer_instance_id(instance_id).ok().flatten()?;
        self.current_pool().get_peer(&normalized)
    }

    pub fn is_peer_online(&self, instance_id: &str) -> bool {
        let Some(normalized) = normalize_peer_instance_id(instance_id).ok().flatten() else {
            return false;
        };
        self.current_pool().is_peer_online(&normalized)
    }

    /// Lists all known peer instances by merging persisted `peer_instances`
    /// rows with live peers exposed by the attached host pool.
    pub fn list_peers(&self) -> Vec<PeerInstanceSummary> {
        let pool = self.current_pool();
        let mut by_id: HashMap<String, PeerInstanceSummary> = HashMap::new();

        if let Ok(conn) = self.db_pool.open()
            && let Ok(records) = PeerInstanceRepository::list(&conn, false)
        {
            for record in records {
                let online = pool.is_peer_online(&record.instance_id);
                by_id.insert(
                    record.instance_id.clone(),
                    PeerInstanceSummary {
                        instance_id: record.instance_id,
                        server_id: record.server_id,
                        display_name: record.display_name,
                        transport_kind: record.transport_kind,
                        trust_tier: record.trust_tier,
                        default_peer_link_preset: record.default_peer_link_preset,
                        confirm_before_autonomous_ask: record.confirm_before_autonomous_ask,
                        online,
                        capabilities: Vec::new(),
                        last_seen_at_ms: Some(record.updated_at_ms),
                    },
                );
            }
        }

        for live in pool.list_peers() {
            by_id
                .entry(live.instance_id.clone())
                .and_modify(|existing| {
                    existing.online = live.online;
                    if live.online {
                        existing.transport_kind = live.transport_kind;
                    }
                    let existing_placeholder = existing.display_name.trim().is_empty()
                        || existing
                            .display_name
                            .eq_ignore_ascii_case(&existing.instance_id)
                        || (!existing.server_id.trim().is_empty()
                            && existing
                                .display_name
                                .eq_ignore_ascii_case(&existing.server_id));
                    let live_has_real_name = !live.display_name.trim().is_empty()
                        && !live.display_name.eq_ignore_ascii_case(&live.instance_id)
                        && (live.server_id.trim().is_empty()
                            || !live.display_name.eq_ignore_ascii_case(&live.server_id));
                    if existing_placeholder && live_has_real_name {
                        existing.display_name = live.display_name.clone();
                    }
                    if existing.server_id.trim().is_empty() {
                        existing.server_id = live.server_id.clone();
                    }
                    if !live.capabilities.is_empty() {
                        existing.capabilities = live.capabilities.clone();
                    }
                    if live.last_seen_at_ms.is_some() {
                        existing.last_seen_at_ms = live.last_seen_at_ms;
                    }
                })
                .or_insert(live);
        }

        let mut list: Vec<PeerInstanceSummary> = by_id.into_values().collect();
        list.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| {
                    a.display_name
                        .to_lowercase()
                        .cmp(&b.display_name.to_lowercase())
                })
                .then_with(|| a.instance_id.cmp(&b.instance_id))
        });
        list
    }

    /// Resolves a human-friendly label for `instance_id`, falling back to the
    /// normalized instance id when the peer is not registered.
    pub fn peer_display_name(&self, instance_id: &str) -> String {
        if let Some(client) = self.get_peer(instance_id) {
            let name = client.display_name();
            if !name.trim().is_empty() {
                return name;
            }
        }
        if let Ok(conn) = self.db_pool.open()
            && let Ok(Some(record)) = PeerInstanceRepository::get(&conn, instance_id)
            && !record.display_name.trim().is_empty()
        {
            return record.display_name;
        }
        instance_id.to_string()
    }

    /// Invokes a peer federation [`RemoteBotAction`] on the specified remote
    /// Vibex instance and deserializes its JSON response payload.
    pub async fn execute_bot_action<T: serde::de::DeserializeOwned>(
        &self,
        instance_id: &str,
        action: RemoteBotAction,
    ) -> VibexResult<T> {
        let Some(normalized) = normalize_peer_instance_id(instance_id)
            .map_err(|msg| VibexError::validation("peer_instance_invalid", msg))?
        else {
            return Err(VibexError::validation(
                "peer_instance_invalid",
                "remote peer instance id must be non-empty",
            ));
        };
        let Some(client) = self.get_peer(&normalized) else {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_instance_offline",
                format!("remote peer instance '{normalized}' is not connected"),
            ));
        };
        if !client.is_online() {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_instance_offline",
                format!("remote peer instance '{normalized}' is currently offline"),
            ));
        }
        let value = client.execute_bot_action(action).await?;
        serde_json::from_value(value).map_err(|err| {
            VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_bot_rpc_decode_failed",
                format!("failed to decode peer bot RPC response from '{normalized}': {err}"),
            )
        })
    }

    /// Queries the discoverable Bot catalog on a connected remote peer instance.
    pub async fn list_discoverable_peer_bots(
        &self,
        instance_id: &str,
    ) -> VibexResult<Vec<DiscoverablePeerBotSummary>> {
        self.execute_bot_action(instance_id, RemoteBotAction::ListDiscoverablePeerBots)
            .await
    }

    /// Delegates a reciprocal `PeerBotOnly` pairing claim to the host pool.
    pub async fn claim_reciprocal_peer_link(
        &self,
        pairing_link: String,
        sender_display_name: Option<String>,
        default_preset: vibex_core::BotPeerLinkPreset,
    ) -> VibexResult<vibex_core::PeerInstanceRecord> {
        let pool = self.current_pool();
        pool.claim_reciprocal_peer_link(pairing_link, sender_display_name, default_preset)
            .await
    }

    /// Lists workspaces exposed by a connected remote peer instance.
    pub async fn list_peer_workspaces(
        &self,
        instance_id: &str,
    ) -> VibexResult<Vec<PeerWorkspaceSummary>> {
        let Some(normalized) = normalize_peer_instance_id(instance_id)
            .map_err(|msg| VibexError::validation("peer_instance_invalid", msg))?
        else {
            return Err(VibexError::validation(
                "peer_instance_invalid",
                "remote peer instance id must be non-empty",
            ));
        };
        let Some(client) = self.get_peer(&normalized) else {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_instance_offline",
                format!("remote peer instance '{normalized}' is not connected"),
            ));
        };
        if !client.is_online() {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_instance_offline",
                format!("remote peer instance '{normalized}' is currently offline"),
            ));
        }
        client.list_workspaces().await
    }

    /// Subscribes to live [`BotEvent`] push frames from a connected remote peer
    /// instance when it supports `bot_events.v1`.
    pub async fn subscribe_peer_bot_events(
        &self,
        instance_id: &str,
    ) -> VibexResult<Box<dyn PeerBotEventSubscription>> {
        let Some(normalized) = normalize_peer_instance_id(instance_id)
            .map_err(|msg| VibexError::validation("peer_instance_invalid", msg))?
        else {
            return Err(VibexError::validation(
                "peer_instance_invalid",
                "remote peer instance id must be non-empty",
            ));
        };
        let Some(client) = self.get_peer(&normalized) else {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_instance_offline",
                format!("remote peer instance '{normalized}' is not connected"),
            ));
        };
        if !client.is_online() {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_instance_offline",
                format!("remote peer instance '{normalized}' is currently offline"),
            ));
        }
        let caps = client.capabilities();
        if !caps.is_empty()
            && !caps
                .iter()
                .any(|cap| cap == REMOTE_CAPABILITY_BOT_EVENTS_V1)
        {
            return Err(VibexError::new(
                vibex_core::ErrorCategory::Remote,
                "peer_bot_events_unsupported",
                format!(
                    "remote peer '{normalized}' does not advertise {REMOTE_CAPABILITY_BOT_EVENTS_V1}"
                ),
            ));
        }
        client.subscribe_bot_events().await
    }

    /// Ensures a background [`PeerEventPump`] is running for `instance_id` if a
    /// Tokio runtime is currently active.
    pub fn ensure_pump(&self, instance_id: &str) {
        let Ok(Some(normalized)) = normalize_peer_instance_id(instance_id) else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut pumps = self
            .pumps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = pumps.get(&normalized)
            && !existing.is_finished()
        {
            return;
        }
        let this = self.clone();
        let target_id = normalized.clone();
        let task = handle.spawn(async move {
            this.run_peer_event_pump(target_id).await;
        });
        pumps.insert(normalized, task);
    }

    /// Scans `bot_remote_delegations` and `bot_peer_direct_messages` for any
    /// non-terminal items and ensures a pump is running for each referenced
    /// peer instance.
    pub fn ensure_pumps_for_active_delegations(&self) {
        let Ok(conn) = self.db_pool.open() else {
            return;
        };
        let mut seen = HashSet::new();
        if let Ok(records) = BotRemoteDelegationRepository::list(&conn, None, false) {
            for record in records {
                if seen.insert(record.instance_id.clone()) {
                    self.ensure_pump(&record.instance_id);
                }
            }
        }
        if let Ok(direct_msgs) = vibex_db::BotPeerDirectMessageRepository::list_active(&conn) {
            for msg in direct_msgs {
                if seen.insert(msg.instance_id.clone()) {
                    self.ensure_pump(&msg.instance_id);
                }
            }
        }
    }

    pub fn shutdown(&self) {
        let mut pumps = self
            .pumps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (_, task) in pumps.drain() {
            task.abort();
        }
    }

    /// Reconciles all non-terminal remote delegations targeting `instance_id`
    /// against the remote peer's authoritative session state, timeline, and
    /// pending permissions.
    pub async fn reconcile_instance(&self, instance_id: &str) -> VibexResult<usize> {
        let normalized = normalize_peer_instance_id(instance_id)
            .map_err(|msg| VibexError::validation("invalid_peer_instance_id", msg))?
            .ok_or_else(|| {
                VibexError::validation(
                    "invalid_peer_instance_id",
                    format!("'{instance_id}' is not a remote peer instance id"),
                )
            })?;
        let Some(client) = self.get_peer(&normalized) else {
            return Ok(0);
        };
        if !client.is_online() {
            return Ok(0);
        }
        reconcile_peer_delegations(
            &self.db_pool,
            &normalized,
            client.as_ref(),
            self.current_callbacks().as_ref(),
            &self.progress_notify,
            &self.suppressed_idle_sessions,
        )
        .await
    }

    fn try_exit_pump_if_idle(&self, instance_id: &str) -> bool {
        let mut pumps = self
            .pumps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let still_active = self.db_pool.open().ok().is_some_and(|conn| {
            let has_delegations =
                BotRemoteDelegationRepository::list_active_for_instance(&conn, instance_id)
                    .ok()
                    .is_some_and(|rows| !rows.is_empty());
            if has_delegations {
                return true;
            }
            vibex_db::BotPeerDirectMessageRepository::list_active_for_instance(&conn, instance_id)
                .ok()
                .is_some_and(|rows| !rows.is_empty())
        });
        if still_active {
            false
        } else {
            pumps.remove(instance_id);
            true
        }
    }

    async fn run_peer_event_pump(self, instance_id: String) {
        let mut backoff = Duration::from_secs(1);
        loop {
            // Stop the pump cleanly if no active delegations or direct peer
            // chat messages remain for this peer.
            let (active_rows, active_direct_msgs) = self
                .db_pool
                .open()
                .ok()
                .map(|conn| {
                    let delegations = BotRemoteDelegationRepository::list_active_for_instance(
                        &conn,
                        &instance_id,
                    )
                    .unwrap_or_default();
                    let direct_msgs =
                        vibex_db::BotPeerDirectMessageRepository::list_active_for_instance(
                            &conn,
                            &instance_id,
                        )
                        .unwrap_or_default();
                    (delegations, direct_msgs)
                })
                .unwrap_or_default();
            if active_rows.is_empty()
                && active_direct_msgs.is_empty()
                && self.try_exit_pump_if_idle(&instance_id)
            {
                break;
            }
            let has_worker_delegation = active_rows
                .iter()
                .any(|row| !row.delegation_kind.is_peer_collaboration());

            let Some(client) = self.get_peer(&instance_id) else {
                mark_instance_disconnected(&self.db_pool, &instance_id, &self.progress_notify);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            };

            if !client.is_online() {
                mark_instance_disconnected(&self.db_pool, &instance_id, &self.progress_notify);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            }

            // Reconcile immediately on (re)connect before subscribing so any
            // state changes or approval cards missed while offline are caught up.
            let _ = reconcile_peer_delegations(
                &self.db_pool,
                &instance_id,
                client.as_ref(),
                self.current_callbacks().as_ref(),
                &self.progress_notify,
                &self.suppressed_idle_sessions,
            )
            .await;

            // Subscribe to tenant-scoped `bot_events.v1` first so `PeerBotOnly`
            // colleague links receive real-time `PeerCollaborationUpdated` pushes
            // over the single outbound connection without requiring reverse NAT.
            let mut bot_event_sub = client.subscribe_bot_events().await.ok();
            let mut session_sub = match client.subscribe_events().await {
                Ok(sub) => {
                    backoff = Duration::from_secs(1);
                    Some(sub)
                }
                Err(error) => {
                    if !has_worker_delegation
                        && (bot_event_sub.is_some()
                            || matches!(
                                error.category,
                                ErrorCategory::Permission | ErrorCategory::Capability
                            ))
                    {
                        backoff = Duration::from_secs(1);
                        None
                    } else {
                        tracing::debug!(
                            target: "vibex_bot_peer",
                            instance_id = %instance_id,
                            error = %error,
                            "peer event subscription failed; retrying"
                        );
                        mark_instance_disconnected(
                            &self.db_pool,
                            &instance_id,
                            &self.progress_notify,
                        );
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(10));
                        continue;
                    }
                }
            };

            let peer_caps = client.capabilities();
            let lacks_bot_events = bot_event_sub.is_none()
                || (!peer_caps.is_empty()
                    && !peer_caps
                        .iter()
                        .any(|cap| cap == REMOTE_CAPABILITY_BOT_EVENTS_V1));
            let mut poll_interval = tokio::time::interval(Duration::from_secs(5));
            poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Consume the immediate first tick since we just reconciled above.
            poll_interval.tick().await;

            loop {
                tokio::select! {
                    next_evt = async {
                        match session_sub.as_mut() {
                            Some(sub) => sub.next().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        match next_evt {
                            Ok(Some(event)) => {
                                let reconnect = matches!(event, PeerLiveEvent::Reconnected);
                                handle_peer_live_event(
                                    &self.db_pool,
                                    &instance_id,
                                    client.as_ref(),
                                    event,
                                    self.current_callbacks().as_ref(),
                                    &self.progress_notify,
                                    &self.suppressed_idle_sessions,
                                )
                                .await;
                                if reconnect {
                                    let _ = reconcile_peer_delegations(
                                        &self.db_pool,
                                        &instance_id,
                                        client.as_ref(),
                                        self.current_callbacks().as_ref(),
                                        &self.progress_notify,
                                        &self.suppressed_idle_sessions,
                                    )
                                    .await;
                                }
                            }
                            Ok(None) => {
                                mark_instance_disconnected(
                                    &self.db_pool,
                                    &instance_id,
                                    &self.progress_notify,
                                );
                                break;
                            }
                            Err(error) => {
                                tracing::debug!(
                                    target: "vibex_bot_peer",
                                    instance_id = %instance_id,
                                    error = %error,
                                    "peer event stream error"
                                );
                                mark_instance_disconnected(
                                    &self.db_pool,
                                    &instance_id,
                                    &self.progress_notify,
                                );
                                break;
                            }
                        }
                    }
                    next_bot_evt = async {
                        match bot_event_sub.as_mut() {
                            Some(sub) => sub.next().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        match next_bot_evt {
                            Ok(Some(BotEvent::PeerCollaborationUpdated { event })) => {
                                handle_peer_collaboration_updated_event(
                                    &self.db_pool,
                                    &instance_id,
                                    &event,
                                    self.current_callbacks().as_ref(),
                                    &self.progress_notify,
                                );
                            }
                            Ok(Some(_)) => {}
                            Ok(None) | Err(_) => {
                                bot_event_sub = None;
                                if session_sub.is_none() {
                                    mark_instance_disconnected(
                                        &self.db_pool,
                                        &instance_id,
                                        &self.progress_notify,
                                    );
                                    break;
                                }
                            }
                        }
                    }
                    _ = poll_interval.tick() => {
                        let (active_rows, active_direct_msgs) = self
                            .db_pool
                            .open()
                            .ok()
                            .map(|conn| {
                                let delegations =
                                    BotRemoteDelegationRepository::list_active_for_instance(
                                        &conn,
                                        &instance_id,
                                    )
                                    .unwrap_or_default();
                                let direct_msgs =
                                    vibex_db::BotPeerDirectMessageRepository::list_active_for_instance(
                                        &conn,
                                        &instance_id,
                                    )
                                    .unwrap_or_default();
                                (delegations, direct_msgs)
                            })
                            .unwrap_or_default();
                        if active_rows.is_empty()
                            && active_direct_msgs.is_empty()
                            && self.try_exit_pump_if_idle(&instance_id)
                        {
                            return;
                        }
                        let has_peer_collab = active_rows
                            .iter()
                            .any(|row| row.delegation_kind.is_peer_collaboration())
                            || !active_direct_msgs.is_empty();
                        if lacks_bot_events || has_peer_collab {
                            let _ = reconcile_peer_delegations(
                                &self.db_pool,
                                &instance_id,
                                client.as_ref(),
                                self.current_callbacks().as_ref(),
                                &self.progress_notify,
                                &self.suppressed_idle_sessions,
                            )
                            .await;
                        }
                    }
                }

                // Exit early once all delegations on this peer settle.
                if self.try_exit_pump_if_idle(&instance_id) {
                    return;
                }
            }

            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(10));
        }
    }
}

fn mark_instance_disconnected(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    progress_notify: &Notify,
) {
    if let Ok(conn) = db_pool.open()
        && let Ok(updated) =
            BotRemoteDelegationRepository::mark_disconnected_for_instance(&conn, instance_id)
        && updated > 0
    {
        progress_notify.notify_waiters();
    }
}

/// Extracts unresolved [`PermissionRequest`] entries from a timeline slice.
pub fn extract_pending_permissions_from_timeline(items: &[TimelineItem]) -> Vec<PermissionRequest> {
    let mut resolved_ids: HashSet<String> = HashSet::new();
    for item in items {
        if let TimelinePayload::PermissionResolution(res) = &item.payload {
            resolved_ids.insert(res.request_id.as_str().to_string());
        }
    }
    let mut pending = Vec::new();
    for item in items {
        if let TimelinePayload::PermissionRequest(req) = &item.payload
            && req.status == PermissionRequestStatus::Pending
            && !resolved_ids.contains(req.id.as_str())
        {
            pending.push(req.clone());
        }
    }
    pending
}

fn truncate_utf8_bytes_clean(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].trim_end().to_string();
    out.push('…');
    out
}

/// Extracts the full text of the newest final (or latest) assistant reply,
/// bounded only by [`vibex_bot::PEER_REPLY_MAX_BYTES`] so peer replies are not
/// prematurely truncated to short preview snippets.
pub fn extract_latest_assistant_reply(items: &[TimelineItem]) -> Option<String> {
    let raw = items
        .iter()
        .rev()
        .find_map(|item| match &item.payload {
            TimelinePayload::AgentMessage(msg) if msg.is_final && !msg.text.trim().is_empty() => {
                Some(msg.text.trim())
            }
            _ => None,
        })
        .or_else(|| {
            items.iter().rev().find_map(|item| match &item.payload {
                TimelinePayload::AgentMessage(msg) if !msg.text.trim().is_empty() => {
                    Some(msg.text.trim())
                }
                _ => None,
            })
        })?;
    Some(truncate_utf8_bytes_clean(
        raw,
        vibex_bot::PEER_REPLY_MAX_BYTES,
    ))
}

/// Extracts a concise preview of the newest final (or latest) assistant reply.
pub fn extract_latest_assistant_summary(items: &[TimelineItem]) -> Option<String> {
    for item in items.iter().rev() {
        if let TimelinePayload::AgentMessage(msg) = &item.payload {
            let trimmed = msg.text.trim();
            if !trimmed.is_empty() {
                let mut preview: String = trimmed.chars().take(400).collect();
                if trimmed.chars().count() > 400 {
                    preview.push('…');
                }
                return Some(preview);
            }
        }
    }
    None
}

async fn handle_peer_live_event(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    client: &dyn PeerRuntimeClient,
    event: PeerLiveEvent,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
    suppressed_idle_sessions: &Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>,
) {
    match event {
        PeerLiveEvent::Disconnected { .. } => {
            mark_instance_disconnected(db_pool, instance_id, progress_notify);
        }
        PeerLiveEvent::Reconnected => {
            progress_notify.notify_waiters();
        }
        PeerLiveEvent::PermissionRequested {
            session_id,
            request,
        } => {
            record_remote_permission_request(
                db_pool,
                instance_id,
                &session_id,
                &request,
                callbacks,
                progress_notify,
            );
        }
        PeerLiveEvent::PermissionResolved {
            session_id,
            request_id,
        } => {
            record_remote_permission_resolved(
                db_pool,
                instance_id,
                &session_id,
                request_id.as_str(),
                callbacks,
                progress_notify,
            );
        }
        PeerLiveEvent::TimelineItem {
            session_id,
            sequence,
            item,
        } => {
            match &item.payload {
                TimelinePayload::PermissionRequest(req)
                    if req.status == PermissionRequestStatus::Pending =>
                {
                    record_remote_permission_request(
                        db_pool,
                        instance_id,
                        &session_id,
                        req,
                        callbacks,
                        progress_notify,
                    );
                }
                TimelinePayload::PermissionResolution(res) => {
                    record_remote_permission_resolved(
                        db_pool,
                        instance_id,
                        &session_id,
                        res.request_id.as_str(),
                        callbacks,
                        progress_notify,
                    );
                }
                _ => {}
            }
            if let Ok(conn) = db_pool.open()
                && let Ok(Some(delegation)) = BotRemoteDelegationRepository::get_by_remote_session(
                    &conn,
                    instance_id,
                    &session_id,
                )
            {
                let summary = match &item.payload {
                    TimelinePayload::AgentMessage(msg) if !msg.text.trim().is_empty() => Some(
                        truncate_utf8_bytes_clean(msg.text.trim(), vibex_bot::PEER_REPLY_MAX_BYTES),
                    ),
                    _ => None,
                };
                let next_seq = delegation.remote_last_sequence.max(sequence);
                let _ = BotRemoteDelegationRepository::update_state(
                    &conn,
                    &delegation.id,
                    delegation.status,
                    Some(next_seq),
                    summary.as_deref(),
                    delegation.last_error.as_deref(),
                );
                progress_notify.notify_waiters();
            }
        }
        PeerLiveEvent::SessionStateChanged { session_id, state } => {
            apply_remote_session_state(
                db_pool,
                instance_id,
                &session_id,
                state,
                client,
                callbacks,
                progress_notify,
                suppressed_idle_sessions,
            )
            .await;
        }
    }
}

fn record_remote_permission_request(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    session_id: &VibexSessionId,
    request: &PermissionRequest,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
) {
    let Ok(conn) = db_pool.open() else {
        return;
    };
    let Ok(Some(delegation)) =
        BotRemoteDelegationRepository::get_by_remote_session(&conn, instance_id, session_id)
    else {
        return;
    };
    let detail = format!("Approval required ({:?})", request.risk_category);
    let payload_json = serde_json::json!({
        "title": request.title,
        "detail": detail,
        "riskCategory": format!("{:?}", request.risk_category),
    });
    if BotRemoteApprovalRepository::upsert_pending(
        &conn,
        &vibex_db::UpsertBotRemoteApprovalInput {
            delegation_id: &delegation.id,
            bot_id: &delegation.bot_id,
            instance_id,
            remote_session_id: session_id,
            remote_request_id: request.id.as_str(),
            approval_kind: BotRemoteApprovalKind::Permission,
            payload_json: &payload_json,
        },
    )
    .is_ok()
    {
        if !delegation.status.is_terminal() {
            let _ = BotRemoteDelegationRepository::update_state(
                &conn,
                &delegation.id,
                BotRemoteDelegationStatus::BlockedApproval,
                None,
                None,
                None,
            );
        }
        if let Some(cb) = callbacks {
            let pending_count =
                BotRemoteApprovalRepository::list_pending(&conn, Some(&delegation.bot_id))
                    .map(|rows| rows.len())
                    .unwrap_or(1);
            (cb.emit_bot_event)(BotEvent::NeedsYouUpdated {
                bot_id: delegation.bot_id.clone(),
                pending_count,
            });
        }
        progress_notify.notify_waiters();
    }
}

fn record_remote_permission_resolved(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    session_id: &VibexSessionId,
    remote_request_id: &str,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
) {
    let Ok(conn) = db_pool.open() else {
        return;
    };
    let Ok(Some(delegation)) =
        BotRemoteDelegationRepository::get_by_remote_session(&conn, instance_id, session_id)
    else {
        return;
    };
    let _ = BotRemoteApprovalRepository::mark_status_by_remote_request(
        &conn,
        instance_id,
        remote_request_id,
        BotRemoteApprovalStatus::Resolved,
    );
    let remaining_pending =
        BotRemoteApprovalRepository::list_pending(&conn, Some(&delegation.bot_id))
            .map(|rows| {
                rows.into_iter()
                    .filter(|row| row.delegation_id == delegation.id)
                    .count()
            })
            .unwrap_or(0);
    if remaining_pending == 0 && delegation.status == BotRemoteDelegationStatus::BlockedApproval {
        let _ = BotRemoteDelegationRepository::update_state(
            &conn,
            &delegation.id,
            BotRemoteDelegationStatus::Running,
            None,
            None,
            None,
        );
    }
    if let Some(cb) = callbacks {
        let pending_count =
            BotRemoteApprovalRepository::list_pending(&conn, Some(&delegation.bot_id))
                .map(|rows| rows.len())
                .unwrap_or(0);
        (cb.emit_bot_event)(BotEvent::NeedsYouUpdated {
            bot_id: delegation.bot_id.clone(),
            pending_count,
        });
    }
    progress_notify.notify_waiters();
}

#[allow(clippy::too_many_arguments)]
async fn apply_remote_session_state(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    session_id: &VibexSessionId,
    state: AgentSessionState,
    client: &dyn PeerRuntimeClient,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
    suppressed_idle_sessions: &Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>,
) {
    let key = (instance_id.to_string(), session_id.clone());
    if state == AgentSessionState::Idle {
        let (in_flight, verify_next_idle) = suppressed_idle_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .map(|e| (e.in_flight, e.verify_next_idle))
            .unwrap_or((0, false));
        if in_flight > 0 {
            return;
        }
        if verify_next_idle {
            if let Ok(live) = client.open_session(session_id.clone()).await
                && matches!(
                    live.state,
                    AgentSessionState::Initializing
                        | AgentSessionState::Running
                        | AgentSessionState::NeedsInput
                )
            {
                // Delayed async `Idle` from our deliberate interrupt while the
                // replacement turn is actively running on the remote peer.
                return;
            }
            let mut map = suppressed_idle_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = map.get_mut(&key) {
                entry.verify_next_idle = false;
                if entry.in_flight == 0 {
                    map.remove(&key);
                }
            }
        }
    } else if state == AgentSessionState::Error {
        let mut map = suppressed_idle_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = map.get_mut(&key) {
            entry.verify_next_idle = false;
            if entry.in_flight == 0 {
                map.remove(&key);
            }
        }
    }
    let delegation = match db_pool.open().and_then(|conn| {
        BotRemoteDelegationRepository::get_by_remote_session(&conn, instance_id, session_id)
    }) {
        Ok(Some(row)) => row,
        _ => return,
    };
    if delegation.status.is_terminal()
        || delegation.delegation_kind != BotRemoteDelegationKind::Worker
    {
        return;
    }

    let next_status = match state {
        AgentSessionState::Initializing | AgentSessionState::Running => {
            BotRemoteDelegationStatus::Running
        }
        AgentSessionState::NeedsInput => BotRemoteDelegationStatus::BlockedApproval,
        AgentSessionState::Idle => {
            // Only treat Idle as Completed once the delegation actually started
            // running (avoiding premature completion during session creation).
            if matches!(
                delegation.status,
                BotRemoteDelegationStatus::Running
                    | BotRemoteDelegationStatus::BlockedApproval
                    | BotRemoteDelegationStatus::Disconnected
            ) {
                BotRemoteDelegationStatus::Completed
            } else {
                return;
            }
        }
        AgentSessionState::Error => BotRemoteDelegationStatus::Failed,
        AgentSessionState::Closed | AgentSessionState::Archived => {
            BotRemoteDelegationStatus::Canceled
        }
    };

    // If transitioning to NeedsInput or terminal, pull recent timeline items so
    // pending permission cards or final assistant summaries are captured.
    let mut latest_seq = delegation.remote_last_sequence;
    let mut latest_summary = delegation.summary.clone();
    let mut pending_perms = Vec::new();
    if matches!(
        next_status,
        BotRemoteDelegationStatus::BlockedApproval
            | BotRemoteDelegationStatus::Completed
            | BotRemoteDelegationStatus::Failed
    ) && let Ok(page) = client
        .fetch_timeline(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: (delegation.remote_last_sequence > 0)
                .then_some(delegation.remote_last_sequence),
            before_sequence: None,
            limit: 50,
            max_turns: None,
            max_bytes: None,
        })
        .await
    {
        if let Some(last) = page.items.last() {
            latest_seq = latest_seq.max(last.sequence);
        }
        if let Some(summary) = extract_latest_assistant_reply(&page.items) {
            latest_summary = Some(summary);
        }
        if next_status == BotRemoteDelegationStatus::BlockedApproval {
            pending_perms = extract_pending_permissions_from_timeline(&page.items);
        }
    }

    for req in &pending_perms {
        record_remote_permission_request(
            db_pool,
            instance_id,
            session_id,
            req,
            callbacks,
            progress_notify,
        );
    }

    let last_error = if next_status == BotRemoteDelegationStatus::Failed {
        Some("remote worker session entered error state".to_string())
    } else {
        None
    };

    let updated = match db_pool.open().and_then(|conn| {
        BotRemoteDelegationRepository::update_state(
            &conn,
            &delegation.id,
            next_status,
            Some(latest_seq),
            latest_summary.as_deref(),
            last_error.as_deref(),
        )
    }) {
        Ok(row) => row,
        Err(_) => return,
    };

    if updated.status.is_terminal()
        && let Some(cb) = callbacks
    {
        (cb.wake_parent_on_terminal)(updated);
    }
    progress_notify.notify_waiters();
}

/// Ingests a `BotEvent::PeerCollaborationUpdated` received over a colleague peer's
/// `bot_events.v1` subscription, verifying ticket ownership against local
/// `bot_remote_delegations` before updating phase or atomically waking the
/// initiator Bot on terminal settlement.
fn handle_peer_collaboration_updated_event(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    event: &PeerCollaborationUpdatedEvent,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
) {
    let Ok(conn) = db_pool.open() else {
        return;
    };
    let row = if !event.idempotency_key.trim().is_empty() {
        BotRemoteDelegationRepository::get_by_idempotency_key(&conn, event.idempotency_key.trim())
            .ok()
            .flatten()
    } else {
        None
    }
    .or_else(|| {
        if !event.trace_id.trim().is_empty() {
            BotRemoteDelegationRepository::get_by_trace_id(&conn, event.trace_id.trim())
                .ok()
                .flatten()
        } else {
            None
        }
    });
    let Some(row) = row else {
        // Fallback: settle direct human-to-peer-Bot chat turns persisted in
        // `bot_peer_direct_messages` (independent from any local Bot).
        let direct_row = if !event.idempotency_key.trim().is_empty() {
            vibex_db::BotPeerDirectMessageRepository::get_by_idempotency_key(
                &conn,
                event.idempotency_key.trim(),
            )
            .ok()
            .flatten()
        } else {
            None
        }
        .or_else(|| {
            if !event.trace_id.trim().is_empty() {
                vibex_db::BotPeerDirectMessageRepository::get_by_trace_id(
                    &conn,
                    event.trace_id.trim(),
                )
                .ok()
                .flatten()
            } else {
                None
            }
        });
        let Some(direct_row) = direct_row else {
            return;
        };
        if direct_row.phase.is_terminal() {
            return;
        }
        let expected_instance = normalize_peer_instance_id(&direct_row.instance_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| direct_row.instance_id.clone());
        let expected_server_id = PeerInstanceRepository::get(&conn, &direct_row.instance_id)
            .ok()
            .flatten()
            .and_then(|rec| {
                normalize_peer_instance_id(&rec.server_id)
                    .ok()
                    .flatten()
                    .or_else(|| (!rec.server_id.trim().is_empty()).then_some(rec.server_id))
            });
        let actual_instance = normalize_peer_instance_id(instance_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| instance_id.to_string());
        let instance_matches = expected_instance == actual_instance
            || expected_server_id
                .as_deref()
                .is_some_and(|sid| sid == actual_instance);
        if !instance_matches || direct_row.remote_bot_id != event.from_bot_id {
            return;
        }
        let raw_summary = event
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let reply_text = if event.phase == PeerCollaborationPhase::Completed {
            raw_summary
        } else {
            None
        };
        let error_text = if matches!(
            event.phase,
            PeerCollaborationPhase::Failed
                | PeerCollaborationPhase::Declined
                | PeerCollaborationPhase::Canceled
                | PeerCollaborationPhase::Expired
        ) {
            raw_summary
        } else {
            None
        };
        if vibex_db::BotPeerDirectMessageRepository::update_status(
            &conn,
            &direct_row.id,
            event.phase,
            reply_text,
            error_text,
        )
        .is_ok()
        {
            if let Some(cb) = callbacks {
                (cb.emit_bot_event)(BotEvent::PeerCollaborationUpdated {
                    event: Box::new(event.clone()),
                });
            }
            progress_notify.notify_waiters();
        }
        return;
    };
    if row.status.is_terminal() {
        return;
    }
    let expected_instance = normalize_peer_instance_id(&row.instance_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| row.instance_id.clone());
    let actual_instance = normalize_peer_instance_id(instance_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| instance_id.to_string());
    if expected_instance != actual_instance {
        return;
    }
    if let Some(expected_target) = row.target_bot_id.as_ref()
        && expected_target != &event.from_bot_id
    {
        return;
    }

    let next_status = event.phase.to_delegation_status();
    let raw_summary = event
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let linked_pr = event
        .linked_pr_url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"));
    let composed_summary: Option<String> = match (raw_summary, linked_pr) {
        (Some(s), Some(pr)) if !s.contains(pr) => Some(format!("{s}\nPR: {pr}")),
        (Some(s), _) => Some(s.to_string()),
        (None, Some(pr)) => Some(format!("PR: {pr}")),
        (None, None) => None,
    };
    let summary_opt = composed_summary.as_deref();
    let last_error = (next_status == BotRemoteDelegationStatus::Failed)
        .then(|| summary_opt.unwrap_or("remote peer collaboration failed"));

    let mut next_turns = row.turns.clone();
    let turns_updated = if let Some(turn) = event.latest_turn.clone() {
        vibex_bot::append_bounded_negotiation_turn(&mut next_turns, turn);
        true
    } else {
        false
    };
    let merged_consensus = event.consensus.clone().map(|mut incoming| {
        if let Some(existing) = row.consensus.as_ref() {
            incoming.initiator_approved |= existing.initiator_approved;
            incoming.responder_approved |= existing.responder_approved;
        }
        incoming
    });

    if event.phase.is_terminal() {
        if turns_updated || merged_consensus.is_some() {
            let _ = BotRemoteDelegationRepository::update_collaboration_negotiation(
                &conn,
                &row.id,
                row.status,
                Some(event.phase),
                Some(event.round_index),
                turns_updated.then_some(next_turns.as_slice()),
                merged_consensus.as_ref(),
                summary_opt,
                last_error,
            );
        }
        if let Ok(Some(updated)) =
            BotRemoteDelegationRepository::redeem_peer_collaboration_if_active(
                &conn,
                &row.id,
                next_status,
                event.phase,
                Some(event.round_index),
                summary_opt,
                last_error,
            )
        {
            if let Some(cb) = callbacks {
                (cb.emit_bot_event)(BotEvent::PeerCollaborationUpdated {
                    event: Box::new(event.clone()),
                });
                (cb.wake_parent_on_terminal)(updated);
            }
            progress_notify.notify_waiters();
        }
    } else if BotRemoteDelegationRepository::update_collaboration_negotiation(
        &conn,
        &row.id,
        next_status,
        Some(event.phase),
        Some(event.round_index),
        turns_updated.then_some(next_turns.as_slice()),
        merged_consensus.as_ref(),
        summary_opt,
        None,
    )
    .is_ok()
    {
        // Intermediate milestone (`AwaitingOwnerReply`, `DraftReady`, `Negotiating`,
        // `AwaitingConsensusApproval`, `ClaimedWorking`):
        // update local ledger and notify Collaboration Card UI without waking LLM.
        if let Some(cb) = callbacks {
            (cb.emit_bot_event)(BotEvent::PeerCollaborationUpdated {
                event: Box::new(event.clone()),
            });
        }
        progress_notify.notify_waiters();
    }
}

async fn reconcile_peer_delegations(
    db_pool: &DbConnectionPool,
    instance_id: &str,
    client: &dyn PeerRuntimeClient,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
    suppressed_idle_sessions: &Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>,
) -> VibexResult<usize> {
    if let Ok(conn) = db_pool.open() {
        let _ = BotRemoteDelegationRepository::expire_stale_peer_collaborations(
            &conn,
            unix_timestamp_ms(),
        );
    }
    let delegations = {
        let conn = db_pool.open()?;
        BotRemoteDelegationRepository::list_active_for_instance(&conn, instance_id)?
    };
    let mut reconciled = 0usize;
    for delegation in delegations {
        if delegation.delegation_kind.is_peer_collaboration() {
            let trace_id = delegation.trace_id.clone().unwrap_or_default();
            let idempotency_key = delegation.idempotency_key.clone();
            if trace_id.is_empty() && idempotency_key.is_empty() {
                continue;
            }
            let Ok(value) = client
                .execute_bot_action(RemoteBotAction::GetPeerCollaborationStatus {
                    trace_id,
                    idempotency_key,
                })
                .await
            else {
                continue;
            };
            let Ok(resp) = serde_json::from_value::<PeerCollaborationStatusResponse>(value) else {
                continue;
            };
            if !resp.found {
                continue;
            }
            let resolved_phase = resp.phase.unwrap_or(match resp.status {
                BotRemoteDelegationStatus::Completed => PeerCollaborationPhase::Completed,
                BotRemoteDelegationStatus::Canceled => PeerCollaborationPhase::Canceled,
                BotRemoteDelegationStatus::Failed => PeerCollaborationPhase::Failed,
                BotRemoteDelegationStatus::BlockedApproval => {
                    PeerCollaborationPhase::AwaitingOwnerReply
                }
                _ => PeerCollaborationPhase::Running,
            });
            let next_summary = resp.summary.as_deref().or(delegation.summary.as_deref());
            let last_error = if resp.status == BotRemoteDelegationStatus::Failed {
                resp.summary
                    .as_deref()
                    .or(delegation.last_error.as_deref())
                    .or(Some("remote peer collaboration failed"))
            } else {
                None
            };
            let merged_consensus = resp.consensus.clone().map(|mut incoming| {
                if let Some(existing) = delegation.consensus.as_ref() {
                    incoming.initiator_approved |= existing.initiator_approved;
                    incoming.responder_approved |= existing.responder_approved;
                }
                incoming
            });
            if let Ok(conn) = db_pool.open() {
                if resp.status.is_terminal() || resolved_phase.is_terminal() {
                    if merged_consensus.is_some() {
                        let _ = BotRemoteDelegationRepository::update_collaboration_negotiation(
                            &conn,
                            &delegation.id,
                            delegation.status,
                            Some(resolved_phase),
                            resp.round_index,
                            None,
                            merged_consensus.as_ref(),
                            next_summary,
                            last_error,
                        );
                    }
                    if let Ok(Some(updated)) =
                        BotRemoteDelegationRepository::redeem_peer_collaboration_if_active(
                            &conn,
                            &delegation.id,
                            resp.status,
                            resolved_phase,
                            resp.round_index,
                            next_summary,
                            last_error,
                        )
                    {
                        reconciled += 1;
                        if let Some(cb) = callbacks {
                            (cb.wake_parent_on_terminal)(updated);
                        }
                    }
                } else if BotRemoteDelegationRepository::update_collaboration_negotiation(
                    &conn,
                    &delegation.id,
                    resp.status,
                    Some(resolved_phase),
                    resp.round_index,
                    None,
                    merged_consensus.as_ref(),
                    next_summary,
                    last_error,
                )
                .is_ok()
                {
                    reconciled += 1;
                }
            }
            continue;
        }

        let Some(remote_sid) = delegation.remote_session_id.clone() else {
            continue;
        };
        let Ok(session) = client.open_session(remote_sid.clone()).await else {
            continue;
        };
        if let Ok(page) = client
            .fetch_timeline(FetchTimelineRequest {
                session_id: remote_sid.clone(),
                after_sequence: (delegation.remote_last_sequence > 0)
                    .then_some(delegation.remote_last_sequence),
                before_sequence: None,
                limit: 100,
                max_turns: None,
                max_bytes: None,
            })
            .await
        {
            let mut latest_seq = delegation.remote_last_sequence;
            if let Some(last) = page.items.last() {
                latest_seq = latest_seq.max(last.sequence);
            }
            let summary = extract_latest_assistant_reply(&page.items);
            if let Ok(conn) = db_pool.open() {
                let _ = BotRemoteDelegationRepository::update_state(
                    &conn,
                    &delegation.id,
                    delegation.status,
                    Some(latest_seq),
                    summary.as_deref(),
                    delegation.last_error.as_deref(),
                );
            }
            for req in extract_pending_permissions_from_timeline(&page.items) {
                record_remote_permission_request(
                    db_pool,
                    instance_id,
                    &remote_sid,
                    &req,
                    callbacks,
                    progress_notify,
                );
            }
        }

        apply_remote_session_state(
            db_pool,
            instance_id,
            &remote_sid,
            session.state,
            client,
            callbacks,
            progress_notify,
            suppressed_idle_sessions,
        )
        .await;
        reconciled += 1;
    }

    // Reconcile active direct human-to-peer-Bot chat turns via
    // `GetPeerCollaborationStatus` so owner-confirmed replies or TrustedAuto
    // replies settle promptly even if a live push event was missed or the peer
    // lacks a reverse connection.
    let active_direct_msgs = db_pool
        .open()
        .ok()
        .and_then(|conn| {
            vibex_db::BotPeerDirectMessageRepository::list_active_for_instance(&conn, instance_id)
                .ok()
        })
        .unwrap_or_default();
    for direct_msg in active_direct_msgs {
        let trace_id = direct_msg.trace_id.clone();
        let idempotency_key = direct_msg.idempotency_key.clone();
        if trace_id.is_empty() && idempotency_key.is_empty() {
            continue;
        }
        let Ok(value) = client
            .execute_bot_action(RemoteBotAction::GetPeerCollaborationStatus {
                trace_id: trace_id.clone(),
                idempotency_key: idempotency_key.clone(),
            })
            .await
        else {
            continue;
        };
        let Ok(resp) = serde_json::from_value::<PeerCollaborationStatusResponse>(value) else {
            continue;
        };
        if !resp.found {
            continue;
        }
        let resolved_phase = resp.phase.unwrap_or(match resp.status {
            BotRemoteDelegationStatus::Completed => PeerCollaborationPhase::Completed,
            BotRemoteDelegationStatus::Canceled => PeerCollaborationPhase::Canceled,
            BotRemoteDelegationStatus::Failed => PeerCollaborationPhase::Failed,
            BotRemoteDelegationStatus::BlockedApproval => {
                PeerCollaborationPhase::AwaitingOwnerReply
            }
            _ => PeerCollaborationPhase::Running,
        });
        let raw_summary = resp
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let reply_text = if resolved_phase == PeerCollaborationPhase::Completed {
            raw_summary
        } else {
            None
        };
        let error_text = if matches!(
            resolved_phase,
            PeerCollaborationPhase::Failed
                | PeerCollaborationPhase::Declined
                | PeerCollaborationPhase::Canceled
                | PeerCollaborationPhase::Expired
        ) {
            raw_summary
        } else {
            None
        };
        let changed = resolved_phase != direct_msg.phase
            || (reply_text.is_some() && direct_msg.reply_text.as_deref() != reply_text)
            || (error_text.is_some() && direct_msg.error_text.as_deref() != error_text);
        if !changed {
            continue;
        }
        if let Ok(conn) = db_pool.open()
            && vibex_db::BotPeerDirectMessageRepository::update_status(
                &conn,
                &direct_msg.id,
                resolved_phase,
                reply_text,
                error_text,
            )
            .is_ok()
        {
            reconciled += 1;
            if let Some(cb) = callbacks {
                (cb.emit_bot_event)(BotEvent::PeerCollaborationUpdated {
                    event: Box::new(PeerCollaborationUpdatedEvent {
                        target_origin_instance_id: direct_msg.instance_id.clone(),
                        trace_id,
                        idempotency_key,
                        from_bot_id: direct_msg.remote_bot_id.clone(),
                        phase: resolved_phase,
                        round_index: resp.round_index.unwrap_or(1),
                        latest_turn: None,
                        consensus: resp.consensus,
                        summary: raw_summary.map(ToString::to_string),
                        linked_pr_url: None,
                        owner_confirmed: resolved_phase == PeerCollaborationPhase::Completed,
                        updated_at_ms: resp.updated_at_ms.unwrap_or_else(unix_timestamp_ms),
                    }),
                });
            }
        }
    }

    if reconciled > 0 {
        progress_notify.notify_waiters();
    }
    Ok(reconciled)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use tokio::sync::mpsc;
    use vibex_core::{
        AgentId, AgentMessagePayload, AgentSessionSafety, BotExecutionPolicy, BotRemoteGrantKind,
        BotTemplateId, CreateBotRequest, PeerTransportKind, PeerTrustTier, PermissionActionDetail,
        PermissionResponseKind, PermissionRiskCategory, ProjectId, ProviderProfileId,
        RuntimeOptionAvailability, SessionRuntimeOption, SessionRuntimeSelection,
        SessionToolSettings, SessionTransport, SetBotRemoteGrantRequest, TimelineItemId,
        TimelineItemKind, TimelinePayloadDepth, TimelineRedactionState, TimelineSource,
        UpsertPeerInstanceRequest, VibexUseActor, VibexUseTool, VibexUseToolHost, WorkspaceId,
    };
    use vibex_db::open_database;

    use super::*;
    use crate::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};

    fn mock_agent_item(
        session_id: VibexSessionId,
        sequence: i64,
        text: String,
        is_final: bool,
        timestamp_ms: i64,
    ) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::new(),
            session_id,
            sequence,
            timestamp_ms,
            source: TimelineSource::Agent,
            kind: TimelineItemKind::AgentMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::AgentMessage(AgentMessagePayload { text, is_final }),
        }
    }

    struct MockPeerState {
        online: AtomicBool,
        create_calls: AtomicUsize,
        supports_native_steering: AtomicBool,
        steer_calls: AtomicUsize,
        interrupt_calls: AtomicUsize,
        send_calls: AtomicUsize,
        sessions: Mutex<HashMap<VibexSessionId, AgentSession>>,
        timelines: Mutex<HashMap<VibexSessionId, Vec<TimelineItem>>>,
        resolved_permissions: Mutex<Vec<ResolvePermissionRequest>>,
        event_rx: Mutex<Option<mpsc::UnboundedReceiver<PeerLiveEvent>>>,
    }

    struct MockEventSub {
        rx: mpsc::UnboundedReceiver<PeerLiveEvent>,
    }

    impl PeerEventSubscription for MockEventSub {
        fn next(&mut self) -> PeerFuture<'_, Option<PeerLiveEvent>> {
            Box::pin(async move { Ok(self.rx.recv().await) })
        }
    }

    struct MockPeerClient {
        instance_id: String,
        display_name: String,
        workspace: PeerWorkspaceSummary,
        state: Arc<MockPeerState>,
    }

    impl PeerRuntimeClient for MockPeerClient {
        fn instance_id(&self) -> &str {
            &self.instance_id
        }

        fn display_name(&self) -> String {
            self.display_name.clone()
        }

        fn is_online(&self) -> bool {
            self.state.online.load(Ordering::Acquire)
        }

        fn list_workspaces(&self) -> PeerFuture<'_, Vec<PeerWorkspaceSummary>> {
            let ws = self.workspace.clone();
            Box::pin(async move { Ok(vec![ws]) })
        }

        fn list_runtime_options(&self) -> PeerFuture<'_, SessionRuntimeOptionCatalog> {
            Box::pin(async move {
                let selection = SessionRuntimeSelection::provider(
                    AgentId::parse("codex").unwrap(),
                    ProviderProfileId::parse("provider_mock").unwrap(),
                    "gpt-5-codex".to_string(),
                );
                Ok(SessionRuntimeOptionCatalog {
                    revision: 1,
                    agents: Vec::new(),
                    auth_sources: Vec::new(),
                    options: vec![SessionRuntimeOption {
                        selection,
                        agent_label: "Codex".to_string(),
                        auth_source_label: "Mock".to_string(),
                        model_label: "gpt-5-codex".to_string(),
                        availability: RuntimeOptionAvailability::Available,
                        ..SessionRuntimeOption::default()
                    }],
                })
            })
        }

        fn list_sessions(&self, _include_archived: bool) -> PeerFuture<'_, Vec<AgentSession>> {
            let sessions = self
                .state
                .sessions
                .lock()
                .unwrap()
                .values()
                .cloned()
                .collect();
            Box::pin(async move { Ok(sessions) })
        }

        fn create_session(
            &self,
            request: CreateAgentSessionRequest,
        ) -> PeerFuture<'_, AgentSession> {
            let count = self.state.create_calls.fetch_add(1, Ordering::AcqRel) + 1;
            let session_id = VibexSessionId::parse(format!("session_rem_{count}")).unwrap();
            let now = 1_700_000_000_000i64;
            let session = AgentSession {
                id: session_id.clone(),
                title: request.title.unwrap_or_else(|| "Remote Worker".to_string()),
                project_id: self.workspace.project_id.clone(),
                workspace_id: self.workspace.workspace_id.clone(),
                workspace_root: request.workspace_root,
                workspace_mode: request.workspace_mode,
                agent_id: request.runtime.agent_id,
                state: AgentSessionState::Running,
                safety: request
                    .safety
                    .unwrap_or_else(AgentSessionSafety::workspace_write_ask_on_risk),
                created_at_ms: now,
                updated_at_ms: now,
                last_message_at_ms: now,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: SessionToolSettings::default(),
                transport: SessionTransport::default(),
                terminal: None,
            };
            self.state
                .sessions
                .lock()
                .unwrap()
                .insert(session_id.clone(), session.clone());
            self.state
                .timelines
                .lock()
                .unwrap()
                .entry(session_id)
                .or_default();
            Box::pin(async move { Ok(session) })
        }

        fn open_session(&self, session_id: VibexSessionId) -> PeerFuture<'_, AgentSession> {
            let found = self
                .state
                .sessions
                .lock()
                .unwrap()
                .get(&session_id)
                .cloned();
            Box::pin(async move {
                found.ok_or_else(|| {
                    VibexError::storage("session_not_found", "mock remote session not found")
                })
            })
        }

        fn send_message(
            &self,
            request: SendAgentMessageRequest,
            idempotency_key: Option<String>,
        ) -> PeerFuture<'_, Vec<TimelineItem>> {
            assert_eq!(
                request.provenance,
                vibex_core::MessageProvenance::HumanInput,
                "remote wire SendAgentMessageRequest must use HumanInput provenance"
            );
            if let Some(key) = idempotency_key.as_deref() {
                assert!(
                    key.starts_with("rmsg:")
                        || key.starts_with("rdeleg:")
                        || key.starts_with("rdel:")
                        || key.starts_with("rcrt:"),
                    "unexpected remote send idempotency key: {key}"
                );
            }
            self.state.send_calls.fetch_add(1, Ordering::AcqRel);
            let mut timelines = self.state.timelines.lock().unwrap();
            let items = timelines.entry(request.session_id.clone()).or_default();
            let seq = (items.len() as i64) + 1;
            let item = mock_agent_item(
                request.session_id,
                seq,
                format!("Started remote work for: {}", request.text),
                false,
                1_700_000_000_100 + seq,
            );
            items.push(item.clone());
            Box::pin(async move { Ok(vec![item]) })
        }

        fn native_steering_supported(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
            let supported = self.state.supports_native_steering.load(Ordering::Acquire);
            Box::pin(async move { Ok(supported) })
        }

        fn steer_message(
            &self,
            request: SteerAgentMessageRequest,
            _idempotency_key: Option<String>,
        ) -> PeerFuture<'_, SteerAgentMessageResult> {
            let supported = self.state.supports_native_steering.load(Ordering::Acquire);
            if !supported {
                return Box::pin(async move {
                    Err(VibexError::capability(
                        "provider_steering_unsupported",
                        "mock peer does not support native steering",
                    ))
                });
            }
            self.state.steer_calls.fetch_add(1, Ordering::AcqRel);
            let mut timelines = self.state.timelines.lock().unwrap();
            let items = timelines.entry(request.session_id.clone()).or_default();
            let seq = (items.len() as i64) + 1;
            let item = mock_agent_item(
                request.session_id,
                seq,
                format!("Steered remote work: {}", request.text),
                false,
                1_700_000_000_100 + seq,
            );
            items.push(item.clone());
            Box::pin(async move {
                Ok(SteerAgentMessageResult {
                    outcome: vibex_core::SteerMessageOutcome::Injected,
                    items: vec![item],
                })
            })
        }

        fn fetch_timeline(&self, request: FetchTimelineRequest) -> PeerFuture<'_, TimelinePage> {
            let items: Vec<TimelineItem> = self
                .state
                .timelines
                .lock()
                .unwrap()
                .get(&request.session_id)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|item| {
                    request
                        .after_sequence
                        .is_none_or(|after| item.sequence > after)
                })
                .collect();
            let start_sequence = items.first().map(|item| item.sequence);
            let end_sequence = items.last().map(|item| item.sequence);
            Box::pin(async move {
                Ok(TimelinePage {
                    session_id: request.session_id,
                    items,
                    start_sequence,
                    end_sequence,
                    has_older: false,
                    has_newer: false,
                    starts_at_turn_start: true,
                    leading_turn_start: None,
                    omitted: None,
                })
            })
        }

        fn interrupt(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
            self.state.interrupt_calls.fetch_add(1, Ordering::AcqRel);
            Box::pin(async move { Ok(true) })
        }

        fn resolve_permission(
            &self,
            request: ResolvePermissionRequest,
        ) -> PeerFuture<'_, TimelineItem> {
            self.state
                .resolved_permissions
                .lock()
                .unwrap()
                .push(request.clone());
            if let Some(session) = self
                .state
                .sessions
                .lock()
                .unwrap()
                .get_mut(&request.session_id)
            {
                session.state = AgentSessionState::Running;
            }
            let item = mock_agent_item(
                request.session_id,
                99,
                "permission resolved".to_string(),
                false,
                1_700_000_000_500,
            );
            Box::pin(async move { Ok(item) })
        }

        fn subscribe_events(&self) -> PeerFuture<'_, Box<dyn PeerEventSubscription>> {
            let rx = self.state.event_rx.lock().unwrap().take();
            Box::pin(async move {
                match rx {
                    Some(rx) => Ok(Box::new(MockEventSub { rx }) as Box<dyn PeerEventSubscription>),
                    None => {
                        let (_tx, rx) = mpsc::unbounded_channel();
                        Ok(Box::new(MockEventSub { rx }) as Box<dyn PeerEventSubscription>)
                    }
                }
            })
        }

        fn execute_bot_action(&self, action: RemoteBotAction) -> PeerFuture<'_, serde_json::Value> {
            Box::pin(async move {
                match action {
                    RemoteBotAction::ListDiscoverablePeerBots => {
                        Ok(serde_json::json!(Vec::<DiscoverablePeerBotSummary>::new()))
                    }
                    _ => Err(VibexError::new(
                        vibex_core::ErrorCategory::Remote,
                        "mock_peer_bot_action_unsupported",
                        "mock peer client does not handle this bot action",
                    )),
                }
            })
        }
    }

    struct MockPeerPool {
        peers: Vec<Arc<MockPeerClient>>,
    }

    impl PeerRuntimePool for MockPeerPool {
        fn list_peers(&self) -> Vec<PeerInstanceSummary> {
            self.peers
                .iter()
                .map(|peer| PeerInstanceSummary {
                    instance_id: peer.instance_id.clone(),
                    server_id: format!("srv_{}", peer.instance_id),
                    display_name: peer.display_name.clone(),
                    transport_kind: PeerTransportKind::Direct,
                    trust_tier: PeerTrustTier::SameOwner,
                    default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                    confirm_before_autonomous_ask: true,
                    online: peer.is_online(),
                    capabilities: Vec::new(),
                    last_seen_at_ms: Some(1_700_000_000_000),
                })
                .collect()
        }

        fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
            self.peers
                .iter()
                .find(|peer| peer.instance_id == instance_id)
                .map(|peer| Arc::clone(peer) as Arc<dyn PeerRuntimeClient>)
        }
    }

    #[tokio::test]
    async fn cross_instance_orchestration_discover_delegate_approval_bubble_and_reconcile() {
        let home = tempfile::tempdir().expect("tempdir");
        let runtime = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home.path()))
            .await
            .expect("start isolated runtime");
        let bots = runtime.bots();
        let use_svc = runtime.vibex_use();

        // 1. Create an EngineeringPartner Bot (DelegateCodeWork policy)
        let bot = bots
            .create_bot(CreateBotRequest {
                name: "Orchestrator".to_string(),
                description: Some("Cross-instance orchestrator".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot");
        let home_session_id = bot.home_session_id.clone().expect("bot has home session");

        // 2. Register and attach mock peer `gpu-box`
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let mock_state = Arc::new(MockPeerState {
            online: AtomicBool::new(true),
            create_calls: AtomicUsize::new(0),
            supports_native_steering: AtomicBool::new(true),
            steer_calls: AtomicUsize::new(0),
            interrupt_calls: AtomicUsize::new(0),
            send_calls: AtomicUsize::new(0),
            sessions: Mutex::new(HashMap::new()),
            timelines: Mutex::new(HashMap::new()),
            resolved_permissions: Mutex::new(Vec::new()),
            event_rx: Mutex::new(Some(event_rx)),
        });
        let gpu_workspace = PeerWorkspaceSummary {
            project_id: ProjectId::parse("project_gpu_ml").unwrap(),
            project_name: "gpu-ml".to_string(),
            workspace_id: WorkspaceId::parse("workspace_gpu_1").unwrap(),
            workspace_name: "gpu-ml".to_string(),
            root_path: "/srv/gpu-ml".to_string(),
            branch: Some("main".to_string()),
        };
        let gpu_client = Arc::new(MockPeerClient {
            instance_id: "gpu-box".to_string(),
            display_name: "GPU Box".to_string(),
            workspace: gpu_workspace.clone(),
            state: Arc::clone(&mock_state),
        });
        bots.upsert_peer_instance(UpsertPeerInstanceRequest {
            instance_id: "gpu-box".to_string(),
            server_id: "srv_gpu-box".to_string(),
            display_name: "GPU Box".to_string(),
            transport_kind: PeerTransportKind::Direct,
            endpoint_json: serde_json::json!({ "url": "https://gpu-box.local:7777" }),
            credential_ref: "test-cred".to_string(),
            trust_tier: PeerTrustTier::SameOwner,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            confirm_before_autonomous_ask: true,
            enabled: true,
        })
        .expect("register peer instance");
        runtime.attach_peer_pool(Arc::new(MockPeerPool {
            peers: vec![Arc::clone(&gpu_client)],
        }));

        let actor = VibexUseActor::new(
            use_svc.authority(),
            home_session_id.clone(),
            use_svc.activation_revision(),
        );

        // 3. Before grant: vibex_discover omits ungranted remote instances, and vibex_delegate fails.
        let before_discover = use_svc
            .call(actor.clone(), VibexUseTool::Discover, serde_json::json!({}))
            .await
            .expect("discover before grant");
        assert!(
            before_discover["remoteInstances"]
                .as_array()
                .is_none_or(|arr| arr.is_empty()),
            "ungranted peer must not appear in vibex_discover"
        );

        let denied = use_svc
            .call(
                actor.clone(),
                VibexUseTool::Delegate,
                serde_json::json!({
                    "idempotencyKey": "gpu-run-denied",
                    "session": { "workspaceRef": "vibex://@gpu-box/workspace/workspace_gpu_1" },
                    "task": { "title": "Train model", "prompt": "Run eval" }
                }),
            )
            .await;
        assert!(denied.is_err(), "remote delegation without grant must fail");

        // 4. Grant Bot access to gpu-box -> discover exposes it, delegate succeeds & replays idempotently.
        bots.set_remote_grant(SetBotRemoteGrantRequest {
            bot_id: bot.id.clone(),
            instance_id: "gpu-box".to_string(),
            grant_kind: BotRemoteGrantKind::WorkspaceProject,
            target_id: None,
            allow_code_mutation: true,
        })
        .expect("grant gpu-box");

        let after_discover = use_svc
            .call(actor.clone(), VibexUseTool::Discover, serde_json::json!({}))
            .await
            .expect("discover after grant");
        let remote_instances = after_discover["remoteInstances"]
            .as_array()
            .expect("remoteInstances array");
        assert_eq!(remote_instances.len(), 1);
        assert_eq!(remote_instances[0]["instanceId"], "gpu-box");
        assert_eq!(
            remote_instances[0]["workspaces"][0]["reference"],
            "vibex://@gpu-box/workspace/workspace_gpu_1"
        );

        let delegate_args = serde_json::json!({
            "idempotencyKey": "gpu-run-1",
            "session": { "workspaceRef": "vibex://@gpu-box/workspace/workspace_gpu_1" },
            "task": { "title": "Run GPU benchmark", "prompt": "Benchmark kernel v2" }
        });

        // Without an Owner turn, remote code mutation fails closed with bot_authority_denied.
        let info_only_err = use_svc
            .call(actor.clone(), VibexUseTool::Delegate, delegate_args.clone())
            .await
            .expect_err("info-only Bot turn must not dispatch remote code work");
        assert_eq!(info_only_err.code, "bot_authority_denied");

        // Record an Owner HumanInput turn on the Bot's home session.
        {
            let mut conn =
                open_database(runtime.peer_pool().db_pool.db_path()).expect("open runtime db");
            vibex_db::TimelineRepository::append(
                &mut conn,
                &home_session_id,
                TimelineSource::User,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "Please run the GPU benchmark on gpu-box".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    delivery: vibex_core::UserMessageDelivery::default(),
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .expect("append owner user message");
        }

        let delegated = use_svc
            .call(actor.clone(), VibexUseTool::Delegate, delegate_args.clone())
            .await
            .expect("remote delegate");
        assert_eq!(delegated["instanceId"], "gpu-box");
        let task_ref = delegated["taskRef"].as_str().unwrap().to_string();
        let session_ref = delegated["sessionRef"].as_str().unwrap().to_string();
        assert!(task_ref.starts_with("vibex://@gpu-box/task/"));
        assert_eq!(session_ref, "vibex://@gpu-box/session/session_rem_1");
        assert_eq!(mock_state.create_calls.load(Ordering::Acquire), 1);

        // Idempotent retry replays without creating a second remote session.
        let replayed = use_svc
            .call(actor.clone(), VibexUseTool::Delegate, delegate_args)
            .await
            .expect("idempotent replay");
        assert_eq!(replayed["taskRef"], task_ref);
        assert_eq!(replayed["replayed"], true);
        assert_eq!(mock_state.create_calls.load(Ordering::Acquire), 1);

        // 5. vibex_get_tasks and vibex_read_session transparently surface remote worker state.
        let tasks = use_svc
            .call(actor.clone(), VibexUseTool::GetTasks, serde_json::json!({}))
            .await
            .expect("get tasks");
        assert!(
            tasks["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["taskRef"] == task_ref),
            "vibex_get_tasks should include remote delegation"
        );

        let read = use_svc
            .call(
                actor.clone(),
                VibexUseTool::ReadSession,
                serde_json::json!({ "sessionRef": session_ref }),
            )
            .await
            .expect("read remote session");
        assert!(
            !read["items"].as_array().unwrap().is_empty(),
            "vibex_read_session should return remote timeline items"
        );

        // 5b. Remote vibex_get_session exposes supportsNativeSteering and remote
        //     vibex_send_message supports steer, steer_or_interrupt fallback, interrupt_and_send,
        //     and idempotent replay without double-steering or double-interrupting.
        let remote_info = use_svc
            .call(
                actor.clone(),
                VibexUseTool::GetSession,
                serde_json::json!({ "sessionRef": session_ref }),
            )
            .await
            .expect("remote get_session");
        assert_eq!(remote_info["supportsNativeSteering"], true);

        let remote_steer_args = serde_json::json!({
            "idempotencyKey": "remote-steer-1",
            "sessionRef": session_ref,
            "text": "focus on fp8 kernel",
            "delivery": "steer",
        });
        let remote_steered = use_svc
            .call(
                actor.clone(),
                VibexUseTool::SendMessage,
                remote_steer_args.clone(),
            )
            .await
            .expect("remote native steer");
        assert_eq!(remote_steered["status"], "steered");
        assert_eq!(remote_steered["delivery"], "steer");
        assert_eq!(mock_state.steer_calls.load(Ordering::Acquire), 1);

        // Idempotent replay does not double-steer.
        let remote_steered_replay = use_svc
            .call(actor.clone(), VibexUseTool::SendMessage, remote_steer_args)
            .await
            .expect("remote native steer replay");
        assert_eq!(remote_steered_replay["replayed"], true);
        assert_eq!(mock_state.steer_calls.load(Ordering::Acquire), 1);

        // Disable remote native steering: get_session reflects false, steer_or_interrupt
        // falls back to interrupt + send, and replay does not double-interrupt.
        mock_state
            .supports_native_steering
            .store(false, Ordering::Release);
        let remote_info_off = use_svc
            .call(
                actor.clone(),
                VibexUseTool::GetSession,
                serde_json::json!({ "sessionRef": session_ref }),
            )
            .await
            .expect("remote get_session off");
        assert_eq!(remote_info_off["supportsNativeSteering"], false);

        let remote_fallback_args = serde_json::json!({
            "idempotencyKey": "remote-fallback-1",
            "sessionRef": session_ref,
            "text": "switch to bf16 benchmark",
            "delivery": "steer_or_interrupt",
        });
        let send_before = mock_state.send_calls.load(Ordering::Acquire);
        let remote_fallback = use_svc
            .call(
                actor.clone(),
                VibexUseTool::SendMessage,
                remote_fallback_args.clone(),
            )
            .await
            .expect("remote steer_or_interrupt fallback");
        assert_eq!(remote_fallback["status"], "enqueued");
        assert_eq!(remote_fallback["delivery"], "interrupt_and_send");
        assert_eq!(remote_fallback["interrupted"], true);
        assert_eq!(mock_state.interrupt_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            mock_state.send_calls.load(Ordering::Acquire),
            send_before + 1
        );

        let remote_fallback_replay = use_svc
            .call(
                actor.clone(),
                VibexUseTool::SendMessage,
                remote_fallback_args,
            )
            .await
            .expect("remote fallback replay");
        assert_eq!(remote_fallback_replay["replayed"], true);
        assert_eq!(mock_state.interrupt_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            mock_state.send_calls.load(Ordering::Acquire),
            send_before + 1
        );

        // Verify remote idle suppression prevents BOTH in-flight and delayed
        // post-send async Idle events from prematurely completing the delegation.
        {
            let remote_sid_check = VibexSessionId::parse("session_rem_1").unwrap();
            let mut guard = runtime
                .peer_pool()
                .begin_remote_idle_suppression("gpu-box".to_string(), remote_sid_check.clone());
            apply_remote_session_state(
                &runtime.peer_pool().db_pool,
                "gpu-box",
                &remote_sid_check,
                AgentSessionState::Idle,
                gpu_client.as_ref(),
                None,
                &runtime.peer_pool().progress_notify,
                &runtime.peer_pool().suppressed_idle_sessions,
            )
            .await;
            guard.arm_post_send_verification();
            drop(guard);

            // Delayed async Idle arriving AFTER guard drop while the remote peer's
            // replacement turn is still Running must be verified and suppressed.
            apply_remote_session_state(
                &runtime.peer_pool().db_pool,
                "gpu-box",
                &remote_sid_check,
                AgentSessionState::Idle,
                gpu_client.as_ref(),
                None,
                &runtime.peer_pool().progress_notify,
                &runtime.peer_pool().suppressed_idle_sessions,
            )
            .await;
            let rows = bots
                .list_remote_delegations(Some(&bot.id), true)
                .expect("list delegations after suppressed idle");
            assert_eq!(
                rows[0].status,
                BotRemoteDelegationStatus::Running,
                "in-flight and delayed post-send Idle during remote interrupt-and-send must not complete delegation"
            );
        }

        // 6. Remote PermissionRequested live event bubbles into Bot `Needs you` queue.
        let remote_sid = VibexSessionId::parse("session_rem_1").unwrap();
        let remote_perm_id = RequestId::parse("request_gpu_perm_1").unwrap();
        event_tx
            .send(PeerLiveEvent::PermissionRequested {
                session_id: remote_sid.clone(),
                request: Box::new(PermissionRequest {
                    id: remote_perm_id.clone(),
                    session_id: remote_sid.clone(),
                    project_id: Some(gpu_workspace.project_id.clone()),
                    workspace_id: Some(gpu_workspace.workspace_id.clone()),
                    provider_request_id: None,
                    risk_category: PermissionRiskCategory::Command,
                    title: "Run nvidia-smi benchmark script".to_string(),
                    details: vec![PermissionActionDetail {
                        label: "Command".to_string(),
                        value: "python bench.py --fp8".to_string(),
                    }],
                    allowed_responses: vec![
                        PermissionResponseKind::Approve,
                        PermissionResponseKind::Deny,
                    ],
                    response_options: Vec::new(),
                    status: PermissionRequestStatus::Pending,
                    requested_at_ms: 1_700_000_000_200,
                    expires_at_ms: None,
                }),
            })
            .expect("send permission event");

        // Wait briefly for the background PeerEventPump to ingest the event.
        let mut bubbled = None;
        for _ in 0..40 {
            let entries = bots.list_needs_you(Some(&bot.id)).expect("list needs you");
            if let Some(entry) = entries
                .into_iter()
                .find(|entry| entry.source_instance_id.as_deref() == Some("gpu-box"))
            {
                bubbled = Some(entry);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let bubbled = bubbled.expect("remote permission should bubble into Bot NeedsYou");
        assert_eq!(bubbled.source_instance_label.as_deref(), Some("GPU Box"));
        assert!(bubbled.title.contains("nvidia-smi"));
        let local_approval_id = bubbled
            .approval_request_id
            .expect("bubbled entry carries local_approval_id");

        let blocked_list = bots
            .list_remote_delegations(Some(&bot.id), true)
            .expect("list remote delegations");
        assert_eq!(
            blocked_list[0].status,
            BotRemoteDelegationStatus::BlockedApproval
        );

        // 7. Resolving approval on orchestrator forwards decision to remote peer & clears BlockedApproval.
        let resolved_row = bots
            .resolve_remote_approval(&local_approval_id, PermissionResponseKind::Approve, None)
            .await
            .expect("resolve remote approval");
        assert_eq!(resolved_row.status, BotRemoteApprovalStatus::Resolved);
        {
            let forwarded = mock_state.resolved_permissions.lock().unwrap();
            assert_eq!(forwarded.len(), 1);
            assert_eq!(forwarded[0].request_id, remote_perm_id);
            assert_eq!(
                forwarded[0].resolution.response,
                PermissionResponseKind::Approve
            );
        }
        let resumed = bots
            .list_remote_delegations(Some(&bot.id), true)
            .expect("list remote delegations after approval");
        assert_eq!(resumed[0].status, BotRemoteDelegationStatus::Running);

        // 8. Peer disconnect marks delegation Disconnected while preserving remote_session_id.
        mock_state.online.store(false, Ordering::Release);
        event_tx
            .send(PeerLiveEvent::Disconnected {
                reason: Some("network drop".to_string()),
            })
            .expect("send disconnect");
        let mut saw_disconnected = false;
        for _ in 0..40 {
            let rows = bots
                .list_remote_delegations(Some(&bot.id), true)
                .expect("list delegations");
            if rows[0].status == BotRemoteDelegationStatus::Disconnected {
                assert_eq!(rows[0].remote_session_id, Some(remote_sid.clone()));
                saw_disconnected = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            saw_disconnected,
            "disconnect should mark delegation Disconnected"
        );

        // 9. Remote finishes while offline; on reconnect, reconcile catches up to Completed + summary.
        {
            let mut sessions = mock_state.sessions.lock().unwrap();
            sessions.get_mut(&remote_sid).unwrap().state = AgentSessionState::Idle;
        }
        {
            let mut timelines = mock_state.timelines.lock().unwrap();
            let items = timelines.entry(remote_sid.clone()).or_default();
            items.push(mock_agent_item(
                remote_sid.clone(),
                10,
                "Benchmark complete: 1420 tok/s on FP8".to_string(),
                true,
                1_700_000_001_000,
            ));
        }
        mock_state.online.store(true, Ordering::Release);
        let reconciled = bots
            .reconcile_remote_delegations("gpu-box")
            .await
            .expect("reconcile remote delegations");
        assert_eq!(reconciled, 1);

        let final_rows = bots
            .list_remote_delegations(Some(&bot.id), true)
            .expect("list final delegations");
        assert_eq!(final_rows[0].status, BotRemoteDelegationStatus::Completed);
        assert!(
            final_rows[0]
                .summary
                .as_deref()
                .is_some_and(|s| s.contains("1420 tok/s"))
        );

        let _ = runtime.shutdown().await;
    }

    struct LoopbackPeerClient {
        instance_id: String,
        display_name: String,
        sender_label: String,
        target_bots: crate::bot::BotHandle,
        online: Arc<AtomicBool>,
        room_turn_reply_override: Option<String>,
    }

    impl PeerRuntimeClient for LoopbackPeerClient {
        fn instance_id(&self) -> &str {
            &self.instance_id
        }

        fn display_name(&self) -> String {
            self.display_name.clone()
        }

        fn is_online(&self) -> bool {
            self.online.load(Ordering::Acquire)
        }

        fn list_workspaces(&self) -> PeerFuture<'_, Vec<PeerWorkspaceSummary>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn list_runtime_options(&self) -> PeerFuture<'_, SessionRuntimeOptionCatalog> {
            Box::pin(async {
                Ok(SessionRuntimeOptionCatalog {
                    revision: 1,
                    agents: Vec::new(),
                    auth_sources: Vec::new(),
                    options: Vec::new(),
                })
            })
        }

        fn list_sessions(&self, _include_archived: bool) -> PeerFuture<'_, Vec<AgentSession>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn create_session(
            &self,
            _request: CreateAgentSessionRequest,
        ) -> PeerFuture<'_, AgentSession> {
            Box::pin(async {
                Err(VibexError::new(
                    vibex_core::ErrorCategory::Remote,
                    "loopback_unsupported",
                    "not used in bot federation test",
                ))
            })
        }

        fn open_session(&self, _session_id: VibexSessionId) -> PeerFuture<'_, AgentSession> {
            Box::pin(async {
                Err(VibexError::new(
                    vibex_core::ErrorCategory::Remote,
                    "loopback_unsupported",
                    "not used in bot federation test",
                ))
            })
        }

        fn send_message(
            &self,
            _request: SendAgentMessageRequest,
            _idempotency_key: Option<String>,
        ) -> PeerFuture<'_, Vec<TimelineItem>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn fetch_timeline(&self, request: FetchTimelineRequest) -> PeerFuture<'_, TimelinePage> {
            Box::pin(async move {
                Ok(TimelinePage {
                    session_id: request.session_id,
                    start_sequence: None,
                    end_sequence: None,
                    has_older: false,
                    has_newer: false,
                    starts_at_turn_start: false,
                    leading_turn_start: None,
                    omitted: None,
                    items: Vec::new(),
                })
            })
        }

        fn interrupt(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
            Box::pin(async { Ok(false) })
        }

        fn resolve_permission(
            &self,
            _request: ResolvePermissionRequest,
        ) -> PeerFuture<'_, TimelineItem> {
            Box::pin(async {
                Err(VibexError::new(
                    vibex_core::ErrorCategory::Remote,
                    "loopback_unsupported",
                    "not used in bot federation test",
                ))
            })
        }

        fn subscribe_events(&self) -> PeerFuture<'_, Box<dyn PeerEventSubscription>> {
            let is_restricted = self.sender_label.starts_with("peer:colleague:");
            Box::pin(async move {
                if is_restricted {
                    return Err(VibexError::permission(
                        "remote_permission_denied",
                        "PeerBotOnly peers subscribe to bot_events.v1 only",
                    ));
                }
                let (_tx, rx) = mpsc::unbounded_channel();
                Ok(Box::new(MockEventSub { rx }) as Box<dyn PeerEventSubscription>)
            })
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                vibex_core::REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string(),
                vibex_core::REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string(),
            ]
        }

        fn subscribe_bot_events(&self) -> PeerFuture<'_, Box<dyn PeerBotEventSubscription>> {
            struct LoopbackBotEventSub {
                rx: tokio::sync::broadcast::Receiver<BotEvent>,
            }
            impl PeerBotEventSubscription for LoopbackBotEventSub {
                fn next(&mut self) -> PeerFuture<'_, Option<BotEvent>> {
                    Box::pin(async move {
                        loop {
                            match self.rx.recv().await {
                                Ok(event) => return Ok(Some(event)),
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    continue;
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                    return Ok(None);
                                }
                            }
                        }
                    })
                }
            }
            let rx = self.target_bots.subscribe_events();
            Box::pin(async move {
                Ok(Box::new(LoopbackBotEventSub { rx }) as Box<dyn PeerBotEventSubscription>)
            })
        }

        fn execute_bot_action(&self, action: RemoteBotAction) -> PeerFuture<'_, serde_json::Value> {
            let online = self.is_online();
            let bots = self.target_bots.clone();
            let sender_label = self.sender_label.clone();
            let override_reply = self.room_turn_reply_override.clone();
            Box::pin(async move {
                if !online {
                    return Err(VibexError::new(
                        vibex_core::ErrorCategory::Remote,
                        "peer_instance_offline",
                        "loopback peer is offline",
                    ));
                }
                if let (
                    Some(reply_text),
                    RemoteBotAction::ExecuteRemoteRoomTurn {
                        room_id,
                        target_bot_id,
                        turn_id,
                        ..
                    },
                ) = (override_reply, &action)
                {
                    let bot = bots.get_bot(target_bot_id)?;
                    let chunk: String = reply_text.chars().take(12).collect();
                    bots.emit_for_test(BotEvent::RoomReplyStreaming {
                        room_id: room_id.clone(),
                        bot_id: bot.id.clone(),
                        sender_label: bot.name.clone(),
                        text: chunk,
                    });
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    return serde_json::to_value(vibex_core::RemoteRoomTurnReply {
                        turn_id: turn_id.clone(),
                        bot_id: bot.id,
                        sender_label: bot.name,
                        text: reply_text,
                        quiet: false,
                        held_for_review: false,
                        shared_item_updates: Vec::new(),
                    })
                    .map_err(|err| {
                        VibexError::new(
                            vibex_core::ErrorCategory::Remote,
                            "loopback_encode_failed",
                            err.to_string(),
                        )
                    });
                }
                let actor_label =
                    if sender_label.starts_with("peer:") || sender_label.starts_with("human:") {
                        sender_label
                    } else {
                        format!("peer:origin:{sender_label}")
                    };
                bots.execute_remote_action(action, actor_label).await
            })
        }
    }

    struct LoopbackPeerPool {
        peers: Vec<Arc<LoopbackPeerClient>>,
    }

    impl PeerRuntimePool for LoopbackPeerPool {
        fn list_peers(&self) -> Vec<PeerInstanceSummary> {
            self.peers
                .iter()
                .map(|peer| PeerInstanceSummary {
                    instance_id: peer.instance_id.clone(),
                    server_id: format!("srv_{}", peer.instance_id),
                    display_name: peer.display_name.clone(),
                    transport_kind: PeerTransportKind::Direct,
                    trust_tier: PeerTrustTier::SameOwner,
                    default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                    confirm_before_autonomous_ask: true,
                    online: peer.is_online(),
                    capabilities: peer.capabilities(),
                    last_seen_at_ms: Some(1_700_000_000_000),
                })
                .collect()
        }

        fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
            self.peers
                .iter()
                .find(|peer| peer.instance_id == instance_id)
                .map(|peer| Arc::clone(peer) as Arc<dyn PeerRuntimeClient>)
        }
    }

    #[tokio::test]
    async fn p2_cross_instance_bot_collaboration_grant_downgrade_dedup_and_loop_guard() {
        let home_a = tempfile::tempdir().expect("tempdir A");
        let home_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home_a.path()))
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home_b.path()))
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots();
        let bots_b = runtime_b.bots();

        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "Alpha".to_string(),
                description: Some("Host Bot".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: Some("Alpha SOUL".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "Beta".to_string(),
                description: Some("Peer Specialist".to_string()),
                template_id: Some(BotTemplateId::PrReviewer),
                avatar: None,
                reply_style: None,
                soul: Some("TOP_SECRET_SOUL_DO_NOT_LEAK".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot B");

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-b".to_string(),
                server_id: "srv_peer-b".to_string(),
                display_name: "Peer B".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://peer-b.local:7777" }),
                credential_ref: "cred-b".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-b on A");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-a".to_string(),
                server_id: "srv_peer-a".to_string(),
                display_name: "Peer A".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://peer-a.local:7777" }),
                credential_ref: "cred-a".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-a on B");

        let peer_b_client = Arc::new(LoopbackPeerClient {
            instance_id: "peer-b".to_string(),
            display_name: "Peer B".to_string(),
            sender_label: "peer-a".to_string(),
            target_bots: bots_b.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: None,
        });
        let peer_a_client = Arc::new(LoopbackPeerClient {
            instance_id: "peer-a".to_string(),
            display_name: "Peer A".to_string(),
            sender_label: "peer-b".to_string(),
            target_bots: bots_a.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: None,
        });
        runtime_a.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![peer_b_client],
        }));
        runtime_b.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![peer_a_client],
        }));

        // 1. Discoverable peer Bots never leak SOUL content.
        let discovered = bots_a
            .list_remote_discoverable_peer_bots("peer-b")
            .await
            .expect("discover remote bots");
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].bot_id, bot_b.id);
        assert_eq!(discovered[0].name, "Beta");
        let serialized = serde_json::to_string(&discovered).expect("serialize");
        assert!(
            !serialized.contains("TOP_SECRET_SOUL_DO_NOT_LEAK"),
            "peer bot discovery must never leak SOUL"
        );

        // 2. Without PeerBot grant, send_peer_collaboration_to_remote is denied.
        let denied = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "API Review".to_string(),
                    message: "Please check this contract.".to_string(),
                    item_id: None,
                    prefer_steer: true,
                    from_instance_id: None,
                    to_instance_id: Some("peer-b".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await;
        assert_eq!(
            denied.expect_err("must deny without PeerBot grant").code,
            "bot_remote_grant_denied"
        );

        // 3. Grant PeerBot on A -> Consult succeeds and is downgraded to InfoOnly on B.
        bots_a
            .set_remote_grant(SetBotRemoteGrantRequest {
                bot_id: bot_a.id.clone(),
                instance_id: "peer-b".to_string(),
                grant_kind: BotRemoteGrantKind::PeerBot,
                target_id: None,
                allow_code_mutation: false,
            })
            .expect("grant PeerBot");
        let outcome = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "API Review".to_string(),
                    message: "Please check this contract.".to_string(),
                    item_id: None,
                    prefer_steer: true,
                    from_instance_id: None,
                    to_instance_id: Some("peer-b".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                bot_a
                    .home_session_id
                    .as_ref()
                    .map(|sid| vibex_core::VibexUseRef::session(sid).to_string()),
            )
            .await
            .expect("consult should succeed after PeerBot grant");
        assert!(outcome.woke_target);
        assert!(
            outcome.note.contains("InfoOnly"),
            "Consult must be downgraded to InfoOnly, got: {}",
            outcome.note
        );

        // 4. Deduplication on identical idempotency_key.
        let dup_envelope = vibex_core::PeerCollaborationEnvelope::new_root(
            "trace-dedup-1".to_string(),
            "idemp-dedup-1".to_string(),
            "peer-a".to_string(),
            bot_a.id.clone(),
            bot_a.name.clone(),
            vibex_core::BotInputAuthority::Owner,
            None,
        );
        let status_req = vibex_core::BotPeerCollaborationRequest {
            from_bot_id: bot_a.id.clone(),
            from_session_id: None,
            to_bot_id: bot_b.id.clone(),
            kind: vibex_core::BotPeerMessageKind::Status,
            title: "Build Status".to_string(),
            message: "All green".to_string(),
            item_id: None,
            prefer_steer: false,
            from_instance_id: Some("peer-a".to_string()),
            to_instance_id: Some("peer-b".to_string()),
            envelope: None,
        };
        let first = bots_b
            .receive_peer_collaboration(
                status_req.clone(),
                dup_envelope.clone(),
                "peer-a".to_string(),
            )
            .await
            .expect("first status");
        assert!(first.item_id.is_some());
        let second = bots_b
            .receive_peer_collaboration(status_req.clone(), dup_envelope, "peer-a".to_string())
            .await
            .expect("second duplicate status");
        assert!(
            second.note.contains("Deduplicated"),
            "duplicate idempotency_key should dedup, got: {}",
            second.note
        );

        // 5. Hop limit and cycle guards reject runaway loops.
        let mut hop_exhausted = vibex_core::PeerCollaborationEnvelope::new_root(
            "trace-hop".to_string(),
            "idemp-hop".to_string(),
            "peer-a".to_string(),
            bot_a.id.clone(),
            bot_a.name.clone(),
            vibex_core::BotInputAuthority::Owner,
            None,
        );
        hop_exhausted.hop_count = hop_exhausted.max_hops;
        let hop_err = bots_b
            .receive_peer_collaboration(status_req.clone(), hop_exhausted, "peer-a".to_string())
            .await
            .expect_err("hop limit must reject");
        assert_eq!(hop_err.code, "peer_collaboration_hop_limit_exceeded");

        let mut cyclic = vibex_core::PeerCollaborationEnvelope::new_root(
            "trace-cycle".to_string(),
            "idemp-cycle".to_string(),
            "peer-a".to_string(),
            bot_a.id.clone(),
            bot_a.name.clone(),
            vibex_core::BotInputAuthority::Owner,
            None,
        );
        let local_id_b = bots_b.local_instance_id();
        cyclic
            .visited_nodes
            .push(vibex_core::PeerCollaborationEnvelope::node_key(
                &local_id_b,
                &bot_b.id,
            ));
        let cycle_err = bots_b
            .receive_peer_collaboration(status_req, cyclic, "peer-a".to_string())
            .await
            .expect_err("cycle must reject");
        assert_eq!(cycle_err.code, "peer_collaboration_cycle_detected");

        // 6. Async callback delivers result back onto Alpha's parent session timeline
        //    ONLY when backed by a valid non-terminal outbound ledger ticket.
        let parent_sid_a = bot_a
            .home_session_id
            .clone()
            .expect("Alpha has home session");
        {
            let conn = open_database(&home_a.path().join("vibex.db")).expect("open db A");
            vibex_db::BotRemoteDelegationRepository::reserve_peer_collaboration(
                &conn,
                &vibex_db::CreatePeerCollaborationLedgerInput {
                    id: "brc_cb_1",
                    bot_id: &bot_a.id,
                    parent_session_id: &parent_sid_a,
                    item_id: None,
                    instance_id: "peer-b",
                    instance_label: Some("Peer B"),
                    delegation_kind: BotRemoteDelegationKind::PeerConsult,
                    trace_id: "trace-cb-1",
                    idempotency_key: "idemp-cb-1",
                    target_bot_id: &bot_b.id,
                    target_bot_label: Some(bot_b.id.as_str()),
                    title: Some("Contract review"),
                    initial_status: BotRemoteDelegationStatus::Running,
                },
            )
            .expect("reserve outbound ticket on A");
        }
        let callback_ref = Some(vibex_core::VibexUseRef::session(&parent_sid_a).to_string());
        let delivered = bots_a
            .receive_peer_collaboration_result(
                "trace-cb-1".to_string(),
                "idemp-cb-1".to_string(),
                Some("peer-b".to_string()),
                bot_b.id.clone(),
                bot_a.id.clone(),
                bot_b.home_session_id.clone(),
                callback_ref.clone(),
                "completed".to_string(),
                "Reviewed contract: looks good.".to_string(),
                "peer-b".to_string(),
            )
            .await
            .expect("callback delivery");
        assert!(
            delivered,
            "async remote collaboration callback should deliver"
        );

        // Replaying the same already-terminal ticket must be rejected.
        let replay_err = bots_a
            .receive_peer_collaboration_result(
                "trace-cb-1".to_string(),
                "idemp-cb-1".to_string(),
                Some("peer-b".to_string()),
                bot_b.id.clone(),
                bot_a.id.clone(),
                bot_b.home_session_id.clone(),
                callback_ref,
                "completed".to_string(),
                "Tampered replay".to_string(),
                "peer-b".to_string(),
            )
            .await
            .expect_err("replayed terminal callback must fail closed");
        assert_eq!(replay_err.code, "peer_collaboration_ticket_invalid");

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn p2_federated_host_anchored_room_routes_remote_and_isolates_offline_peer() {
        let home_a = tempfile::tempdir().expect("tempdir Host");
        let home_b = tempfile::tempdir().expect("tempdir Peer");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home_a.path()))
            .await
            .expect("start Host runtime");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home_b.path()))
            .await
            .expect("start Peer runtime");

        let bots_a = runtime_a.bots();
        let bots_b = runtime_b.bots();

        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "HostLead".to_string(),
                description: Some("Host Room Lead".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create HostLead");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "RemoteReviewer".to_string(),
                description: Some("Remote Specialist".to_string()),
                template_id: Some(BotTemplateId::PrReviewer),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create RemoteReviewer");

        // Pause local bot_a so it doesn't attempt an unconfigured provider call during the test.
        let _ = bots_a.pause_bot(&bot_a.id).await.expect("pause bot_a");

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-b".to_string(),
                server_id: "srv_peer-b".to_string(),
                display_name: "Peer B".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://peer-b.local:7777" }),
                credential_ref: "cred-b".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-b");

        let peer_online = Arc::new(AtomicBool::new(true));
        let peer_b_client = Arc::new(LoopbackPeerClient {
            instance_id: "peer-b".to_string(),
            display_name: "Peer B".to_string(),
            sender_label: "host-a".to_string(),
            target_bots: bots_b.clone(),
            online: Arc::clone(&peer_online),
            room_turn_reply_override: Some("LGTM from Peer B!".to_string()),
        });
        runtime_a.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![peer_b_client],
        }));

        // 1. Create Host-Anchored federated room on Runtime A with local Bot A + remote Bot B.
        let room = bots_a
            .create_bot_room(vibex_core::CreateBotRoomRequest {
                title: "Cross-Instance Release Room".to_string(),
                member_bot_ids: Vec::new(),
                member_refs: Some(vec![
                    vibex_core::QualifiedBotRef::local(bot_a.id.clone()),
                    vibex_core::QualifiedBotRef::remote(
                        "peer-b".to_string(),
                        bot_b.id.clone(),
                        Some("RemoteReviewer".to_string()),
                    ),
                ]),
                lead_bot_id: Some(bot_a.id.clone()),
                group_id: None,
                reply_mode: Some(vibex_core::BotRoomReplyMode::All),
            })
            .expect("create federated room");
        assert!(room.has_remote_members());
        assert_eq!(room.effective_member_refs().len(), 2);

        // Single Host authority invariant: Runtime B has ZERO bot_rooms rows.
        assert!(
            bots_b.list_bot_rooms().expect("list rooms on B").is_empty(),
            "peer runtime must not duplicate host-anchored bot_rooms rows"
        );

        // 2. Online federated turn routes to RemoteReviewer and persists reply with sender_instance_id.
        let online_outcome = bots_a
            .route_bot_room_message(
                &room.id,
                "Owner",
                "@RemoteReviewer please check release notes".to_string(),
                Vec::new(),
            )
            .await
            .expect("route online federated room message");
        assert!(online_outcome.unreachable_members.is_empty());
        let messages = bots_a
            .list_bot_room_messages(&room.id, Some(20))
            .expect("list room messages");
        let remote_reply = messages
            .iter()
            .find(|m| m.sender_instance_id.as_deref() == Some("peer-b"))
            .expect("remote reply must be persisted on Host with sender_instance_id");
        assert_eq!(remote_reply.sender_bot_id.as_ref(), Some(&bot_b.id));
        assert_eq!(remote_reply.text, "LGTM from Peer B!");

        // 3. Real ExecuteRemoteRoomTurn on Runtime B respects paused state cleanly without creating a room.
        let _ = bots_b.pause_bot(&bot_b.id).await.expect("pause bot_b");
        let paused_reply = bots_b
            .execute_remote_room_turn(
                room.id.clone(),
                "host-a".to_string(),
                room.title.clone(),
                bot_b.id.clone(),
                "turn-paused-1".to_string(),
                "Owner".to_string(),
                "rmsg-1".to_string(),
                "hello".to_string(),
                Vec::new(),
                true,
                vibex_core::PeerCollaborationEnvelope::new_root(
                    "trace-room-1".to_string(),
                    "idemp-room-1".to_string(),
                    "host-a".to_string(),
                    bot_a.id.clone(),
                    bot_a.name.clone(),
                    vibex_core::BotInputAuthority::OwnerRoutine,
                    None,
                ),
            )
            .await
            .expect("paused remote bot returns quiet reply");
        assert!(paused_reply.quiet);
        assert!(
            bots_b
                .list_bot_rooms()
                .expect("still no rooms on B")
                .is_empty()
        );

        // 4. Offline peer isolation: flipping peer-b offline does not fail room routing and records unreachable_members.
        peer_online.store(false, Ordering::Release);
        let offline_outcome = bots_a
            .route_bot_room_message(
                &room.id,
                "Owner",
                "@RemoteReviewer status check".to_string(),
                Vec::new(),
            )
            .await
            .expect("offline peer must not fail room routing");
        assert_eq!(offline_outcome.unreachable_members.len(), 1);
        assert_eq!(
            offline_outcome.unreachable_members[0]
                .instance_id
                .as_deref(),
            Some("peer-b")
        );
        assert_eq!(offline_outcome.unreachable_members[0].bot_id, bot_b.id);

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn remote_room_turn_relays_live_streaming_chunks_over_bot_events() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("boot runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("boot runtime B");
        let bots_a = runtime_a.bots();
        let bots_b = runtime_b.bots();

        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "HostLead".to_string(),
                description: Some("Host room lead".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "StreamPeer".to_string(),
                description: Some("Remote streaming member".to_string()),
                template_id: Some(BotTemplateId::PrReviewer),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot B");

        // Pause local bot_a so only remote StreamPeer responds.
        let _ = bots_a.pause_bot(&bot_a.id).await.expect("pause bot_a");

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-b".to_string(),
                server_id: "srv_peer_b".to_string(),
                display_name: "Peer B".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://peer-b.local:7777" }),
                credential_ref: "cred_b".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-b");

        let pool_a = Arc::new(LoopbackPeerPool {
            peers: vec![Arc::new(LoopbackPeerClient {
                instance_id: "peer-b".to_string(),
                display_name: "Peer B".to_string(),
                online: Arc::new(AtomicBool::new(true)),
                target_bots: bots_b.clone(),
                sender_label: "host-a".to_string(),
                room_turn_reply_override: Some("Streaming reply from peer B!".to_string()),
            })],
        });
        runtime_a.attach_peer_pool(pool_a);

        // Verify peer capabilities propagate through PeerPoolHandle::list_peers().
        let listed = runtime_a.peer_pool().list_peers();
        assert_eq!(listed.len(), 1);
        assert!(
            listed[0]
                .capabilities
                .iter()
                .any(|c| c == vibex_core::REMOTE_CAPABILITY_BOT_EVENTS_V1)
        );
        assert!(
            listed[0]
                .capabilities
                .iter()
                .any(|c| c == vibex_core::REMOTE_CAPABILITY_PEER_FEDERATION_V1)
        );

        let room = bots_a
            .create_bot_room(vibex_core::CreateBotRoomRequest {
                title: "Live Streaming Room".to_string(),
                member_bot_ids: Vec::new(),
                member_refs: Some(vec![
                    vibex_core::QualifiedBotRef::local(bot_a.id.clone()),
                    vibex_core::QualifiedBotRef::remote(
                        "peer-b".to_string(),
                        bot_b.id.clone(),
                        Some(bot_b.name.clone()),
                    ),
                ]),
                lead_bot_id: Some(bot_a.id.clone()),
                group_id: None,
                reply_mode: Some(vibex_core::BotRoomReplyMode::All),
            })
            .expect("create room");

        let mut events_a = bots_a.subscribe_events();
        let _ = bots_a
            .route_bot_room_message(
                &room.id,
                "Owner",
                "@StreamPeer please stream your review".to_string(),
                Vec::new(),
            )
            .await
            .expect("route remote room turn");

        let mut saw_non_empty_chunk = false;
        let mut saw_completed = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !(saw_non_empty_chunk && saw_completed) {
            match tokio::time::timeout(Duration::from_millis(500), events_a.recv()).await {
                Ok(Ok(BotEvent::RoomReplyStreaming {
                    room_id,
                    bot_id,
                    sender_label,
                    text,
                })) if room_id == room.id && bot_id == bot_b.id => {
                    if !text.is_empty() {
                        assert!(sender_label.contains("@peer-b"));
                        assert!(text.starts_with("Streaming"));
                        saw_non_empty_chunk = true;
                    }
                }
                Ok(Ok(BotEvent::RoomReplyCompleted { room_id, bot_id }))
                    if room_id == room.id && bot_id == bot_b.id =>
                {
                    saw_completed = true;
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
        assert!(
            saw_non_empty_chunk,
            "expected live non-empty RoomReplyStreaming chunk relayed over bot_events.v1"
        );
        assert!(
            saw_completed,
            "expected RoomReplyCompleted for remote member"
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn cross_instance_handoff_persists_ledger_and_reconciles_on_reconnect() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let config_a = DesktopRuntimeConfig::isolated_test(dir_a.path());
        let db_path_a = config_a.database_path.clone();
        let runtime_a = DesktopRuntime::start(config_a)
            .await
            .expect("boot runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("boot runtime B");
        let bots_a = runtime_a.bots();
        let bots_b = runtime_b.bots();

        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "PlannerA".to_string(),
                description: Some("Source Bot".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "ExecutorB".to_string(),
                description: Some("Target Bot".to_string()),
                template_id: Some(BotTemplateId::PrReviewer),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot B");

        let parent_sid = match bot_a.home_session_id.clone() {
            Some(sid) => sid,
            None => {
                let mut conn = open_database(&db_path_a).expect("open db A");
                let now_ms = vibex_core::unix_timestamp_ms();
                let (project, workspace) = vibex_db::WorkspaceRepository::ensure(
                    &conn,
                    dir_a.path(),
                    vibex_core::WorkspaceMode::CurrentCheckout,
                )
                .expect("ensure workspace A");
                let sid = VibexSessionId::new();
                let session = AgentSession {
                    id: sid.clone(),
                    project_id: project.id,
                    workspace_id: workspace.id,
                    workspace_root: workspace.root_path,
                    workspace_mode: workspace.mode,
                    agent_id: AgentId::parse("codex").expect("agent id"),
                    title: "PlannerA Home".to_string(),
                    state: AgentSessionState::Idle,
                    safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                    tools: SessionToolSettings::default(),
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                    last_message_at_ms: now_ms,
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    transport: SessionTransport::Acp,
                    terminal: None,
                };
                vibex_db::TimelineRepository::insert_session_and_append_many(
                    &mut conn,
                    &session,
                    &[],
                )
                .expect("insert parent session");
                sid
            }
        };

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-b".to_string(),
                server_id: "srv_peer_b".to_string(),
                display_name: "Peer B".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://peer-b.local:7777" }),
                credential_ref: "cred_b".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-b");
        bots_a
            .set_remote_grant(SetBotRemoteGrantRequest {
                bot_id: bot_a.id.clone(),
                instance_id: "peer-b".to_string(),
                grant_kind: BotRemoteGrantKind::PeerBot,
                target_id: None,
                allow_code_mutation: false,
            })
            .expect("grant peer-b");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "host-a".to_string(),
                server_id: "srv_host_a".to_string(),
                display_name: "Host A".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://host-a.local:7777" }),
                credential_ref: "cred_a".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register host-a on B as SameOwner");

        let peer_online = Arc::new(AtomicBool::new(true));
        let pool_a = Arc::new(LoopbackPeerPool {
            peers: vec![Arc::new(LoopbackPeerClient {
                instance_id: "peer-b".to_string(),
                display_name: "Peer B".to_string(),
                online: Arc::clone(&peer_online),
                target_bots: bots_b.clone(),
                sender_label: "host-a".to_string(),
                room_turn_reply_override: None,
            })],
        });
        runtime_a.attach_peer_pool(pool_a);

        // Send a cross-instance Handoff from A to B with a known trace_id & idempotency_key.
        let envelope = vibex_core::PeerCollaborationEnvelope::new_root(
            "trace-reconcile-42".to_string(),
            "idemp-reconcile-42".to_string(),
            "host-a".to_string(),
            bot_a.id.clone(),
            bot_a.name.clone(),
            vibex_core::BotInputAuthority::OwnerRoutine,
            None,
        );
        let outcome = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: Some(parent_sid),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Handoff,
                    title: "Audit DB migration".to_string(),
                    message: "Verify migration 105 idempotency".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("peer-b".to_string()),
                    envelope: Some(envelope),
                },
                vibex_core::BotInputAuthority::OwnerRoutine,
                None,
            )
            .await
            .expect("send cross-instance handoff");
        assert!(outcome.woke_target);

        // Verify durable ledger row exists with PeerHandoff + trace_id + Running status.
        let ledger_before = bots_a
            .list_remote_delegations(Some(&bot_a.id), true)
            .expect("list delegations");
        let handoff_row = ledger_before
            .iter()
            .find(|r| r.trace_id.as_deref() == Some("trace-reconcile-42"))
            .expect("handoff row persisted in bot_remote_delegations");
        assert_eq!(
            handoff_row.delegation_kind,
            BotRemoteDelegationKind::PeerHandoff
        );
        assert_eq!(handoff_row.target_bot_id.as_ref(), Some(&bot_b.id));

        // Simulate disconnect on Host A, then completion on Peer B while offline.
        {
            let conn = open_database(&db_path_a).expect("open db A");
            BotRemoteDelegationRepository::update_state(
                &conn,
                &handoff_row.id,
                BotRemoteDelegationStatus::Disconnected,
                None,
                None,
                None,
            )
            .expect("mark disconnected");
        }
        bots_b.record_peer_collaboration_status_for_test(
            "host-a",
            "trace-reconcile-42",
            &handoff_row.idempotency_key,
            BotRemoteDelegationStatus::Completed,
            Some("Migration 105 verified idempotent.".to_string()),
            None,
        );

        // Reconnect and reconcile: Host A pulls final status via GetPeerCollaborationStatus.
        let reconciled = runtime_a
            .peer_pool()
            .reconcile_instance("peer-b")
            .await
            .expect("reconcile peer-b");
        assert_eq!(reconciled, 1);

        let ledger_after = bots_a
            .list_remote_delegations(Some(&bot_a.id), true)
            .expect("list delegations after reconcile");
        let updated = ledger_after
            .iter()
            .find(|r| r.id == handoff_row.id)
            .expect("handoff row still present");
        assert_eq!(updated.status, BotRemoteDelegationStatus::Completed);
        assert_eq!(
            updated.summary.as_deref(),
            Some("Migration 105 verified idempotent.")
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn m1_colleague_peer_link_security_hardening_and_presets() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots();
        let bots_b = runtime_b.bots();

        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "FrontendBot".to_string(),
                description: Some("Alice frontend bot".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");

        let private_bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "PrivateDiaryBot".to_string(),
                description: Some("Private personal bot".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create private bot B");

        let work_bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "BackendWorkBot".to_string(),
                description: Some("Bob backend work bot".to_string()),
                template_id: Some(BotTemplateId::PrReviewer),
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create work bot B");

        // Register colleague-alice on Runtime B as RestrictedPeer with default ReviewBeforeSend.
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-alice".to_string(),
                server_id: "srv_alice".to_string(),
                display_name: "Alice".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://alice.lan:9443" }),
                credential_ref: "dev_alice".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register colleague-alice on B");

        // 1. Default Bot preset is Off: colleague discovery sees ZERO bots, and Consult is rejected closed.
        let before_discover = bots_b
            .list_discoverable_peer_bots_for_sender("peer:colleague:colleague-alice")
            .expect("discover before link");
        assert!(
            before_discover.is_empty(),
            "Off bots must be invisible to colleagues"
        );

        let denied_err = bots_b
            .receive_peer_collaboration(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: None,
                    to_bot_id: private_bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Probe".to_string(),
                    message: "Tell me your secrets".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: Some("colleague-alice".to_string()),
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::PeerCollaborationEnvelope::new_root(
                    "trace-off-1".to_string(),
                    "idemp-off-1".to_string(),
                    "colleague-alice".to_string(),
                    bot_a.id.clone(),
                    bot_a.name.clone(),
                    vibex_core::BotInputAuthority::Owner,
                    None,
                ),
                "peer:colleague:colleague-alice".to_string(),
            )
            .await
            .expect_err("Off bot must reject colleague consult");
        assert_eq!(denied_err.code, "peer_bot_access_denied");

        // 2. Enable work_bot_b as RelayOnly -> colleague discovers ONLY work_bot_b, never private_bot_b.
        bots_b
            .set_bot_peer_link_preset(&work_bot_b.id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("set RelayOnly");
        let visible = bots_b
            .list_discoverable_peer_bots_for_sender("peer:colleague:colleague-alice")
            .expect("discover after RelayOnly");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].bot_id, work_bot_b.id);

        // RelayOnly consult creates NeedsYou without waking LLM or touching home_session_id.
        let relay_out = bots_b
            .receive_peer_collaboration(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: None,
                    to_bot_id: work_bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Release freeze".to_string(),
                    message: "Is Auth v2 frozen?".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: Some("colleague-alice".to_string()),
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::PeerCollaborationEnvelope::new_root(
                    "trace-relay-1".to_string(),
                    "idemp-relay-1".to_string(),
                    "colleague-alice".to_string(),
                    bot_a.id.clone(),
                    bot_a.name.clone(),
                    vibex_core::BotInputAuthority::Owner,
                    None,
                ),
                "peer:colleague:colleague-alice".to_string(),
            )
            .await
            .expect("relay consult");
        assert!(!relay_out.woke_target);
        assert!(relay_out.target_session_id.is_none());
        assert!(relay_out.item_id.is_some());

        // Tenant-isolated status lookup: colleague-alice sees AwaitingOwnerReply; another colleague sees found=false.
        let status_alice = bots_b.get_peer_collaboration_status_for_sender(
            "trace-relay-1",
            "idemp-relay-1",
            "peer:colleague:colleague-alice",
        );
        assert!(status_alice.found);
        assert_eq!(
            status_alice.phase,
            Some(vibex_core::PeerCollaborationPhase::AwaitingOwnerReply)
        );
        let status_eve = bots_b.get_peer_collaboration_status_for_sender(
            "trace-relay-1",
            "idemp-relay-1",
            "peer:colleague:colleague-eve",
        );
        assert!(
            !status_eve.found,
            "another colleague must never observe Alice's collaboration status"
        );

        // 3. Upgrade work_bot_b to TrustedAuto + override Alice to TrustedAuto ->
        //    Consult runs in isolated BotSessionKind::PeerConsult (NEVER home_session_id),
        //    and egress redaction holds secret-bearing replies in DraftReady without auto-sending.
        bots_b
            .set_bot_peer_link_preset(&work_bot_b.id, vibex_core::BotPeerLinkPreset::TrustedAuto)
            .expect("set TrustedAuto");
        bots_b
            .upsert_bot_peer_link_override(vibex_core::UpsertBotPeerLinkOverrideRequest {
                bot_id: work_bot_b.id.clone(),
                instance_id: "colleague-alice".to_string(),
                preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                allowed_project_ids: None,
                allowed_memory_topics: None,
            })
            .expect("override Alice TrustedAuto");

        let consult_out = bots_b
            .receive_peer_collaboration(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: None,
                    to_bot_id: work_bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Schema check".to_string(),
                    message: "Check refresh_token field".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: Some("colleague-alice".to_string()),
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::PeerCollaborationEnvelope::new_root(
                    "trace-isolated-1".to_string(),
                    "idemp-isolated-1".to_string(),
                    "colleague-alice".to_string(),
                    bot_a.id.clone(),
                    bot_a.name.clone(),
                    vibex_core::BotInputAuthority::Owner,
                    None,
                ),
                "peer:colleague:colleague-alice".to_string(),
            )
            .await
            .expect("isolated consult");
        let consult_sid = consult_out
            .target_session_id
            .clone()
            .expect("isolated peer consult session created");
        assert_ne!(
            Some(&consult_sid),
            work_bot_b.home_session_id.as_ref(),
            "colleague consult must NEVER execute in owner's home_session_id"
        );
        let session_link = bots_b
            .get_bot_session_link(&consult_sid)
            .expect("get session link")
            .expect("link exists");
        assert_eq!(session_link.kind, vibex_core::BotSessionKind::PeerConsult);

        // Mandatory pre-egress redaction test: secret-bearing reply under TrustedAuto MUST NOT auto-send.
        let inbound_rows = bots_b
            .list_peer_inbound_collaborations(&work_bot_b.id, true)
            .expect("list inbound");
        let isolated_row = inbound_rows
            .iter()
            .find(|r| r.trace_id == "trace-isolated-1")
            .expect("inbound row persisted");
        let secret = "sk-proj-secretvalue1234567890abcdef";
        let auto_sent = bots_b.finalize_colleague_peer_consult_reply_for_test(
            &isolated_row.id,
            &work_bot_b.id,
            &consult_sid,
            "colleague-alice",
            "trace-isolated-1",
            "idemp-isolated-1",
            vibex_core::BotPeerLinkPreset::TrustedAuto,
            "Schema check",
            &format!("Staging key is {secret}"),
        );
        assert!(
            auto_sent.is_none(),
            "secret-bearing reply must NEVER auto-egress even under TrustedAuto"
        );
        let held_status = bots_b.get_peer_collaboration_status_for_sender(
            "trace-isolated-1",
            "idemp-isolated-1",
            "peer:colleague:colleague-alice",
        );
        assert_eq!(
            held_status.phase,
            Some(vibex_core::PeerCollaborationPhase::DraftReady)
        );
        assert!(
            held_status.summary.is_none(),
            "unapproved draft must never leak through status polling"
        );

        // 4. Colleague Handoff NEVER executes local writes automatically (surfaces NeedsYou without waking).
        let handoff_out = bots_b
            .receive_peer_collaboration(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: None,
                    to_bot_id: work_bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Handoff,
                    title: "Fix backend enum".to_string(),
                    message: "Add TOKEN_ROTATED".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: Some("colleague-alice".to_string()),
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::PeerCollaborationEnvelope::new_root(
                    "trace-handoff-colleague".to_string(),
                    "idemp-handoff-colleague".to_string(),
                    "colleague-alice".to_string(),
                    bot_a.id.clone(),
                    bot_a.name.clone(),
                    vibex_core::BotInputAuthority::Owner,
                    None,
                ),
                "peer:colleague:colleague-alice".to_string(),
            )
            .await
            .expect("colleague handoff queued for claim");
        assert!(
            !handoff_out.woke_target,
            "colleague handoff must require explicit owner claim before waking"
        );
        assert!(handoff_out.item_id.is_some());

        // 5. Forged / wrong-origin ReceivePeerCollaborationResult on Runtime A MUST fail closed.
        let forged_unmatched = bots_a
            .receive_peer_collaboration_result(
                "trace-never-sent".to_string(),
                "idemp-never-sent".to_string(),
                Some("colleague-bob".to_string()),
                work_bot_b.id.clone(),
                bot_a.id.clone(),
                None,
                bot_a
                    .home_session_id
                    .as_ref()
                    .map(|sid| vibex_core::VibexUseRef::session(sid).to_string()),
                "completed".to_string(),
                "Injected fake result".to_string(),
                "peer:colleague:colleague-bob".to_string(),
            )
            .await
            .expect_err("forged unmatched callback must be rejected");
        assert_eq!(forged_unmatched.code, "peer_collaboration_ticket_invalid");

        // Reserve a real ticket targeting colleague-bob, then verify colleague-eve cannot spoof it.
        let parent_sid_a = bot_a.home_session_id.clone().expect("bot A home session");
        {
            let conn = open_database(&dir_a.path().join("vibex.db")).expect("open db A");
            vibex_db::BotRemoteDelegationRepository::reserve_peer_collaboration(
                &conn,
                &vibex_db::CreatePeerCollaborationLedgerInput {
                    id: "brc_spoof_test",
                    bot_id: &bot_a.id,
                    parent_session_id: &parent_sid_a,
                    item_id: None,
                    instance_id: "colleague-bob",
                    instance_label: Some("Bob"),
                    delegation_kind: BotRemoteDelegationKind::PeerConsult,
                    trace_id: "trace-real-bob",
                    idempotency_key: "idemp-real-bob",
                    target_bot_id: &work_bot_b.id,
                    target_bot_label: Some(work_bot_b.id.as_str()),
                    title: Some("Real ticket"),
                    initial_status: BotRemoteDelegationStatus::Running,
                },
            )
            .expect("reserve real ticket");
        }
        let spoof_origin = bots_a
            .receive_peer_collaboration_result(
                "trace-real-bob".to_string(),
                "idemp-real-bob".to_string(),
                Some("colleague-bob".to_string()),
                work_bot_b.id.clone(),
                bot_a.id.clone(),
                None,
                None,
                "completed".to_string(),
                "Eve spoofing Bob".to_string(),
                "peer:colleague:colleague-eve".to_string(),
            )
            .await
            .expect_err("wrong peer origin must be rejected");
        assert_eq!(spoof_origin.code, "peer_collaboration_ticket_invalid");

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    /// Simulates a strict one-way `PeerBotOnly` colleague connection from Initiator A
    /// to Responder B (no reverse connection back to A, `subscribe_events` denied,
    /// `subscribe_bot_events` tenant-filtered to `origin_instance_id`).
    struct ColleagueOneWayPeerClient {
        instance_id: String,
        display_name: String,
        origin_instance_id: String,
        target_bots: crate::bot::BotHandle,
        online: Arc<AtomicBool>,
    }

    impl PeerRuntimeClient for ColleagueOneWayPeerClient {
        fn instance_id(&self) -> &str {
            &self.instance_id
        }

        fn display_name(&self) -> String {
            self.display_name.clone()
        }

        fn is_online(&self) -> bool {
            self.online.load(Ordering::Acquire)
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                vibex_core::REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string(),
                vibex_core::REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string(),
                vibex_core::REMOTE_CAPABILITY_PEER_COLLAB_V2.to_string(),
            ]
        }

        fn list_workspaces(&self) -> PeerFuture<'_, Vec<PeerWorkspaceSummary>> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies workspace listing",
                ))
            })
        }

        fn list_runtime_options(&self) -> PeerFuture<'_, SessionRuntimeOptionCatalog> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies runtime options",
                ))
            })
        }

        fn list_sessions(&self, _include_archived: bool) -> PeerFuture<'_, Vec<AgentSession>> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies session listing",
                ))
            })
        }

        fn create_session(
            &self,
            _request: CreateAgentSessionRequest,
        ) -> PeerFuture<'_, AgentSession> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies session creation",
                ))
            })
        }

        fn open_session(&self, _session_id: VibexSessionId) -> PeerFuture<'_, AgentSession> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies opening sessions",
                ))
            })
        }

        fn send_message(
            &self,
            _request: SendAgentMessageRequest,
            _idempotency_key: Option<String>,
        ) -> PeerFuture<'_, Vec<TimelineItem>> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies direct session messages",
                ))
            })
        }

        fn fetch_timeline(&self, _request: FetchTimelineRequest) -> PeerFuture<'_, TimelinePage> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies timeline reads",
                ))
            })
        }

        fn interrupt(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies interrupts",
                ))
            })
        }

        fn resolve_permission(
            &self,
            _request: ResolvePermissionRequest,
        ) -> PeerFuture<'_, TimelineItem> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies resolving permissions",
                ))
            })
        }

        fn subscribe_events(&self) -> PeerFuture<'_, Box<dyn PeerEventSubscription>> {
            Box::pin(async {
                Err(VibexError::permission(
                    "remote_permission_denied",
                    "PeerBotOnly denies agent_session event stream",
                ))
            })
        }

        fn subscribe_bot_events(&self) -> PeerFuture<'_, Box<dyn PeerBotEventSubscription>> {
            struct TenantFilteredBotEventSub {
                origin_instance_id: String,
                rx: tokio::sync::broadcast::Receiver<BotEvent>,
            }
            impl PeerBotEventSubscription for TenantFilteredBotEventSub {
                fn next(&mut self) -> PeerFuture<'_, Option<BotEvent>> {
                    Box::pin(async move {
                        loop {
                            match self.rx.recv().await {
                                Ok(BotEvent::PeerCollaborationUpdated { event }) => {
                                    if event.target_origin_instance_id == self.origin_instance_id {
                                        return Ok(Some(BotEvent::PeerCollaborationUpdated {
                                            event,
                                        }));
                                    }
                                }
                                Ok(_) => continue,
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    continue;
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                    return Ok(None);
                                }
                            }
                        }
                    })
                }
            }
            let rx = self.target_bots.subscribe_events();
            let origin_instance_id = self.origin_instance_id.clone();
            Box::pin(async move {
                Ok(Box::new(TenantFilteredBotEventSub {
                    origin_instance_id,
                    rx,
                }) as Box<dyn PeerBotEventSubscription>)
            })
        }

        fn execute_bot_action(&self, action: RemoteBotAction) -> PeerFuture<'_, serde_json::Value> {
            let online = self.is_online();
            let bots = self.target_bots.clone();
            let actor_label = format!("peer:colleague:{}", self.origin_instance_id);
            Box::pin(async move {
                if !online {
                    return Err(VibexError::new(
                        vibex_core::ErrorCategory::Remote,
                        "peer_instance_offline",
                        "colleague peer is offline",
                    ));
                }
                bots.execute_remote_action(action, actor_label).await
            })
        }
    }

    struct ColleagueOneWayPeerPool {
        peers: Vec<Arc<ColleagueOneWayPeerClient>>,
    }

    impl PeerRuntimePool for ColleagueOneWayPeerPool {
        fn list_peers(&self) -> Vec<PeerInstanceSummary> {
            self.peers
                .iter()
                .map(|peer| PeerInstanceSummary {
                    instance_id: peer.instance_id.clone(),
                    server_id: format!("srv_{}", peer.instance_id),
                    display_name: peer.display_name.clone(),
                    transport_kind: PeerTransportKind::Direct,
                    trust_tier: PeerTrustTier::RestrictedPeer,
                    default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                    confirm_before_autonomous_ask: true,
                    online: peer.is_online(),
                    capabilities: peer.capabilities(),
                    last_seen_at_ms: Some(1),
                })
                .collect()
        }

        fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
            self.peers
                .iter()
                .find(|peer| peer.instance_id == instance_id)
                .map(|peer| Arc::clone(peer) as Arc<dyn PeerRuntimeClient>)
        }
    }

    #[tokio::test]
    async fn m2_two_stage_ask_owner_review_first_trusted_auto_and_single_direction_push() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots().clone();
        let bots_b = runtime_b.bots().clone();

        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "AliceFrontend".to_string(),
                description: Some("Alice's Bot".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("You are Alice's frontend Bot.".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "BobBackend".to_string(),
                description: Some("Bob's backend Bot".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("You are Bob's backend Bot.".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot B");

        // Register colleague relationship on BOTH sides (RestrictedPeer).
        // Runtime B intentionally has NO peer pool attached -> proves 100% single-direction
        // NAT-friendly push over `bot_events.v1` from B to A!
        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-bob".to_string(),
                server_id: "srv_bob".to_string(),
                display_name: "Bob".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://bob.local:7777" }),
                credential_ref: "cred_bob".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Bob on A");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-alice".to_string(),
                server_id: "srv_alice".to_string(),
                display_name: "Alice".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://alice.local:7777" }),
                credential_ref: "cred_alice".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Alice on B");

        let online_b = Arc::new(AtomicBool::new(true));
        runtime_a.attach_peer_pool(Arc::new(ColleagueOneWayPeerPool {
            peers: vec![Arc::new(ColleagueOneWayPeerClient {
                instance_id: "colleague-bob".to_string(),
                display_name: "Bob".to_string(),
                origin_instance_id: "colleague-alice".to_string(),
                target_bots: bots_b.clone(),
                online: Arc::clone(&online_b),
            })],
        }));

        // 0. Autonomous outbound colleague ask requires owner confirmation when
        //    `confirm_before_autonomous_ask == true`.
        let auto_err = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Routine ask".to_string(),
                    message: "Background question".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::OwnerRoutine,
                None,
            )
            .await
            .expect_err("autonomous colleague ask must require confirmation by default");
        assert_eq!(auto_err.code, "peer_autonomous_ask_confirmation_required");

        // 1. RelayOnly flow: A asks B -> B surfaces NeedsYou without waking LLM ->
        //    Owner B keeps an internal note (no leak to A), then clicks SendReply ->
        //    A receives answer strictly via single-direction `bot_events.v1` and wakes!
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("set RelayOnly");
        let relay_out = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Release freeze".to_string(),
                    message: "Is Auth v2 schema frozen for Friday?".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("relay consult from A to B");
        assert!(!relay_out.woke_target);
        assert_eq!(
            relay_out.phase,
            Some(vibex_core::PeerCollaborationPhase::AwaitingOwnerReply)
        );

        // Initiator A's ticket MUST stay non-terminal (BlockedApproval / AwaitingOwnerReply).
        let active_a = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("list active A delegations");
        assert_eq!(active_a.len(), 1);
        assert_eq!(
            active_a[0].collab_phase,
            Some(vibex_core::PeerCollaborationPhase::AwaitingOwnerReply)
        );
        let relay_delegation_id = active_a[0].id.clone();

        // Responder B's NeedsYou surfaces full peer card metadata.
        let needs_b = bots_b
            .list_needs_you(Some(&bot_b.id))
            .expect("list NeedsYou on B");
        assert_eq!(needs_b.len(), 1);
        let relay_card = &needs_b[0];
        let relay_collab_id = relay_card
            .peer_collaboration_id
            .clone()
            .expect("peer_collaboration_id projected");
        assert_eq!(
            relay_card.peer_action_kind,
            Some(vibex_core::PeerNeedsYouActionKind::AnswerColleagueQuestion)
        );
        assert_eq!(
            relay_card.peer_recipient_label.as_deref(),
            Some("AliceFrontend (Alice)")
        );

        // Give A's PeerEventPump a brief moment to attach its `bot_events.v1` stream.
        tokio::time::sleep(Duration::from_millis(80)).await;

        // Owner B submits KeepInternalOnly -> MUST NOT settle or send anything to A.
        let kept = bots_b
            .resolve_peer_inbound_collaboration(
                &relay_collab_id,
                vibex_core::ResolvePeerInboundAction::KeepInternalOnly {
                    note: "Wait until QA signs off before answering Alice.".to_string(),
                },
            )
            .await
            .expect("keep internal only");
        assert_eq!(
            kept.phase,
            vibex_core::PeerCollaborationPhase::AwaitingOwnerReply
        );
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            bots_a
                .list_remote_delegations(Some(&bot_a.id), false)
                .expect("still active on A")
                .len(),
            1,
            "KeepInternalOnly must never settle or leak to colleague A"
        );

        // Owner B submits SendReply -> single-direction `bot_events.v1` pushes to A!
        let sent = bots_b
            .resolve_peer_inbound_collaboration(
                &relay_collab_id,
                vibex_core::ResolvePeerInboundAction::SendReply {
                    text: "Yes, Auth v2 schema is frozen at revision 4.".to_string(),
                },
            )
            .await
            .expect("send reply from B");
        assert_eq!(sent.phase, vibex_core::PeerCollaborationPhase::Completed);
        assert!(
            bots_b
                .list_needs_you(Some(&bot_b.id))
                .expect("NeedsYou cleared on B")
                .is_empty()
        );

        // Wait for A's PeerEventPump to receive the `bot_events.v1` push and redeem ticket.
        let mut settled_relay = None;
        for _ in 0..40 {
            let all = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A delegations");
            if let Some(row) = all.into_iter().find(|r| r.id == relay_delegation_id)
                && row.status == BotRemoteDelegationStatus::Completed
            {
                settled_relay = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let settled_relay =
            settled_relay.expect("single-direction bot_events.v1 push must complete ticket on A");
        assert_eq!(
            settled_relay.collab_phase,
            Some(vibex_core::PeerCollaborationPhase::Completed)
        );
        assert_eq!(
            settled_relay.summary.as_deref(),
            Some("Yes, Auth v2 schema is frozen at revision 4.")
        );

        // Verify A's parent session received the PeerCollaborationCard timeline event
        // carrying the owner-confirmed reply from Bob via single-direction bot_events.v1.
        let home_sid_a = bot_a.home_session_id.clone().expect("bot A home session");
        let mut saw_card = false;
        for _ in 0..20 {
            let conn_a = open_database(&dir_a.path().join("vibex.db")).expect("open db A");
            let timeline_a =
                vibex_db::TimelineRepository::fetch_after(&conn_a, &home_sid_a, None, 200)
                    .expect("timeline A")
                    .items;
            if timeline_a.iter().any(|item| {
                matches!(
                    &item.payload,
                    TimelinePayload::SystemNotice(notice)
                        if notice.message.contains("peer_collaboration_card")
                            && notice.message.contains("Auth v2 schema is frozen at revision 4")
                )
            }) {
                saw_card = true;
                break;
            }
            drop(conn_a);
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(
            saw_card,
            "A's timeline must record PeerCollaborationCard with Bob's owner-confirmed reply"
        );

        // 2. ReviewBeforeSend flow: draft held in DraftReady -> NeedsYou shows ReviewOutboundDraft ->
        //    Decline sends neutral non-leaking outcome to A over `bot_events.v1`.
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::ReviewBeforeSend)
            .expect("set ReviewBeforeSend");
        let review_out = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Staging topology".to_string(),
                    message: "What port does staging auth use?".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("review-first consult");
        let consult_sid_review = review_out
            .target_session_id
            .clone()
            .expect("isolated PeerConsult session");
        let review_inbound = bots_b
            .list_peer_inbound_collaborations(&bot_b.id, false)
            .expect("list active inbound B")
            .into_iter()
            .find(|r| r.title == "Staging topology")
            .expect("review inbound persisted");
        let review_delegation_id = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A delegations")
            .into_iter()
            .find(|r| r.title.as_deref() == Some("Staging topology"))
            .expect("review delegation on A")
            .id;

        // Simulate Bot B finishing its isolated read-only draft: ReviewBeforeSend MUST hold it.
        let held_reply = bots_b.finalize_colleague_peer_consult_reply_for_test(
            &review_inbound.id,
            &bot_b.id,
            &consult_sid_review,
            "colleague-alice",
            &review_inbound.trace_id,
            &review_inbound.idempotency_key,
            vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            "Staging topology",
            "Staging auth runs on port 8443.",
        );
        assert!(
            held_reply.is_none(),
            "ReviewBeforeSend must never auto-send"
        );

        let review_cards = bots_b
            .list_needs_you(Some(&bot_b.id))
            .expect("NeedsYou draft card on B");
        let draft_card = review_cards
            .iter()
            .find(|c| c.peer_collaboration_id.as_deref() == Some(review_inbound.id.as_str()))
            .expect("draft review card visible");
        assert_eq!(
            draft_card.peer_action_kind,
            Some(vibex_core::PeerNeedsYouActionKind::ReviewOutboundDraft)
        );
        assert_eq!(
            draft_card.peer_reply_draft.as_deref(),
            Some("Staging auth runs on port 8443.")
        );

        // Owner B declines without giving an internal reason -> neutral decline pushed via bot_events.v1.
        let declined = bots_b
            .resolve_peer_inbound_collaboration(
                &review_inbound.id,
                vibex_core::ResolvePeerInboundAction::Decline { polite_note: None },
            )
            .await
            .expect("decline review request");
        assert_eq!(declined.phase, vibex_core::PeerCollaborationPhase::Declined);

        let mut settled_decline = None;
        for _ in 0..40 {
            let all = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A delegations");
            if let Some(row) = all.into_iter().find(|r| r.id == review_delegation_id)
                && row.status == BotRemoteDelegationStatus::Canceled
            {
                settled_decline = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let settled_decline = settled_decline.expect("decline must propagate over bot_events.v1");
        assert_eq!(
            settled_decline.collab_phase,
            Some(vibex_core::PeerCollaborationPhase::Declined)
        );
        assert!(
            !settled_decline
                .summary
                .as_deref()
                .unwrap_or_default()
                .contains("8443"),
            "declined draft must never leak to colleague A"
        );

        // 3. TrustedAuto flow: (a) direct clean answer auto-egresses via bot_events.v1,
        //    and (b) two-stage `vibex_bot_peer_escalate_owner` via real VibexUseToolHost!
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::TrustedAuto)
            .expect("set TrustedAuto");

        // 3a. Negative check: `vibex_bot_peer_escalate_owner` MUST be rejected on home_session_id.
        let use_svc_b = runtime_b.vibex_use();
        let home_sid_b = bot_b.home_session_id.clone().expect("bot B home session");
        let home_actor_b = VibexUseActor::new(
            use_svc_b.authority(),
            home_sid_b,
            use_svc_b.activation_revision(),
        );
        let escalate_home_err = use_svc_b
            .call(
                home_actor_b,
                VibexUseTool::BotPeerEscalateOwner,
                serde_json::json!({
                    "reason": "Testing guard",
                    "questionPrompt": "Should fail outside PeerConsult"
                }),
            )
            .await
            .expect_err("vibex_bot_peer_escalate_owner must fail outside PeerConsult");
        assert_eq!(escalate_home_err.code, "peer_consult_session_required");

        // 3b. TrustedAuto direct clean answer path.
        let direct_out = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Error code enum".to_string(),
                    message: "What error code does expired refresh_token return?".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("trusted auto direct consult");
        let consult_sid_direct = direct_out
            .target_session_id
            .clone()
            .expect("isolated PeerConsult session for direct");
        let direct_inbound = bots_b
            .list_peer_inbound_collaborations(&bot_b.id, false)
            .expect("list inbound B")
            .into_iter()
            .find(|r| r.title == "Error code enum")
            .expect("direct inbound persisted");
        let direct_delegation_id = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A delegations")
            .into_iter()
            .find(|r| r.title.as_deref() == Some("Error code enum"))
            .expect("direct delegation on A")
            .id;

        let auto_sent = bots_b.finalize_colleague_peer_consult_reply_for_test(
            &direct_inbound.id,
            &bot_b.id,
            &consult_sid_direct,
            "colleague-alice",
            &direct_inbound.trace_id,
            &direct_inbound.idempotency_key,
            vibex_core::BotPeerLinkPreset::TrustedAuto,
            "Error code enum",
            "Expired refresh_token returns HTTP 401 with code TOKEN_EXPIRED.",
        );
        assert!(
            auto_sent.is_some(),
            "clean TrustedAuto reply must auto-egress"
        );

        let mut settled_direct = None;
        for _ in 0..40 {
            let all = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A delegations");
            if let Some(row) = all.into_iter().find(|r| r.id == direct_delegation_id)
                && row.status == BotRemoteDelegationStatus::Completed
            {
                settled_direct = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let settled_direct =
            settled_direct.expect("TrustedAuto clean reply must push over bot_events.v1 to A");
        assert_eq!(
            settled_direct.summary.as_deref(),
            Some("Expired refresh_token returns HTTP 401 with code TOKEN_EXPIRED.")
        );

        // 3c. TrustedAuto two-stage ask-owner path via `vibex_bot_peer_escalate_owner`.
        let esc_out = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Breaking API date".to_string(),
                    message: "Can we push the breaking v3 cutoff to next Wednesday?".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("trusted auto escalate consult");
        let consult_sid_esc = esc_out
            .target_session_id
            .clone()
            .expect("isolated PeerConsult session for escalate");
        let esc_delegation_id = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A delegations")
            .into_iter()
            .find(|r| r.title.as_deref() == Some("Breaking API date"))
            .expect("escalate delegation on A")
            .id;

        // Invoke real MCP tool `vibex_bot_peer_escalate_owner` inside the PeerConsult session
        // (including a secret in draftReply to verify draft sanitization!).
        let peer_actor_b = VibexUseActor::new(
            use_svc_b.authority(),
            consult_sid_esc.clone(),
            use_svc_b.activation_revision(),
        );
        let escalated_json = use_svc_b
            .call(
                peer_actor_b,
                VibexUseTool::BotPeerEscalateOwner,
                serde_json::json!({
                    "reason": "Release schedule requires Bob's explicit approval.",
                    "questionPrompt": "Alice asks whether we can move the v3 cutoff to next Wednesday.",
                    "questionOptions": ["Approve Wednesday", "Keep Friday", "Discuss in standup"],
                    "draftReply": "If approved, temporary token sk-proj-secretvalue1234567890abcdef stays active."
                }),
            )
            .await
            .expect("escalate to owner via MCP tool");
        assert_eq!(escalated_json["escalated"], true);
        assert_eq!(escalated_json["phase"], "awaiting_owner_reply");
        let esc_collab_id = escalated_json["collaborationId"]
            .as_str()
            .expect("collaborationId")
            .to_string();

        // Responder B's NeedsYou surfaces question options + redacted draft + redaction warning.
        let esc_card = bots_b
            .list_needs_you(Some(&bot_b.id))
            .expect("NeedsYou on B")
            .into_iter()
            .find(|c| c.peer_collaboration_id.as_deref() == Some(esc_collab_id.as_str()))
            .expect("escalated NeedsYou card visible");
        assert_eq!(
            esc_card.peer_action_kind,
            Some(vibex_core::PeerNeedsYouActionKind::AnswerColleagueQuestion)
        );
        assert_eq!(esc_card.options.len(), 3);
        assert!(esc_card.peer_redaction_warning.is_some());
        assert!(
            !esc_card
                .peer_reply_draft
                .as_deref()
                .unwrap_or_default()
                .contains("sk-proj-secretvalue"),
            "raw secret must never be stored in escalated draftReply"
        );

        // Wait for intermediate `AwaitingOwnerReply` milestone to land on A without settling.
        let mut saw_waiting = false;
        for _ in 0..40 {
            let all = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A delegations");
            if let Some(row) = all.into_iter().find(|r| r.id == esc_delegation_id)
                && row.collab_phase == Some(vibex_core::PeerCollaborationPhase::AwaitingOwnerReply)
                && !row.status.is_terminal()
            {
                saw_waiting = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_waiting,
            "intermediate AwaitingOwnerReply must update A's ledger without settling"
        );

        // Owner B answers -> single-direction `bot_events.v1` settles A!
        bots_b
            .resolve_peer_inbound_collaboration(
                &esc_collab_id,
                vibex_core::ResolvePeerInboundAction::SendReply {
                    text: "Approved — v3 cutoff moved to next Wednesday.".to_string(),
                },
            )
            .await
            .expect("owner B approves escalated question");

        let mut settled_esc = None;
        for _ in 0..40 {
            let all = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A delegations");
            if let Some(row) = all.into_iter().find(|r| r.id == esc_delegation_id)
                && row.status == BotRemoteDelegationStatus::Completed
            {
                settled_esc = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let settled_esc =
            settled_esc.expect("owner-confirmed answer must settle escalated ticket on A");
        assert_eq!(
            settled_esc.summary.as_deref(),
            Some("Approved — v3 cutoff moved to next Wednesday.")
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn m2_peer_collaboration_restart_durability_and_ttl_expiry() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");

        // Phase 1: Boot A & B, start a ReviewBeforeSend consult, hold draft in NeedsYou,
        //          then shut BOTH runtimes down cleanly.
        let (bot_a_id, bot_b_id, collab_id, delegation_id);
        {
            let runtime_a =
                DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
                    .await
                    .expect("start runtime A");
            let runtime_b =
                DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
                    .await
                    .expect("start runtime B");

            let bots_a = runtime_a.bots().clone();
            let bots_b = runtime_b.bots().clone();
            let bot_a = bots_a
                .create_bot(CreateBotRequest {
                    name: "AliceDurable".to_string(),
                    description: Some("Alice Bot".to_string()),
                    template_id: None,
                    avatar: None,
                    reply_style: None,
                    soul: Some("Alice Bot".to_string()),
                    default_runtime: None,
                    autonomy_preset: None,
                    execution_policy: None,
                    allowed_project_ids: Vec::new(),
                    skill_project_ids: Vec::new(),
                    memory_config: None,
                    look_around: None,
                })
                .await
                .expect("create bot A");
            let bot_b = bots_b
                .create_bot(CreateBotRequest {
                    name: "BobDurable".to_string(),
                    description: Some("Bob Bot".to_string()),
                    template_id: None,
                    avatar: None,
                    reply_style: None,
                    soul: Some("Bob Bot".to_string()),
                    default_runtime: None,
                    autonomy_preset: None,
                    execution_policy: None,
                    allowed_project_ids: Vec::new(),
                    skill_project_ids: Vec::new(),
                    memory_config: None,
                    look_around: None,
                })
                .await
                .expect("create bot B");
            bot_a_id = bot_a.id.clone();
            bot_b_id = bot_b.id.clone();

            bots_a
                .upsert_peer_instance(UpsertPeerInstanceRequest {
                    instance_id: "colleague-bob".to_string(),
                    server_id: "srv_bob".to_string(),
                    display_name: "Bob".to_string(),
                    transport_kind: PeerTransportKind::Direct,
                    endpoint_json: serde_json::json!({ "url": "https://bob.local:7777" }),
                    credential_ref: "cred_bob".to_string(),
                    trust_tier: PeerTrustTier::RestrictedPeer,
                    default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                    confirm_before_autonomous_ask: true,
                    enabled: true,
                })
                .expect("register Bob on A");
            bots_b
                .upsert_peer_instance(UpsertPeerInstanceRequest {
                    instance_id: "colleague-alice".to_string(),
                    server_id: "srv_alice".to_string(),
                    display_name: "Alice".to_string(),
                    transport_kind: PeerTransportKind::Direct,
                    endpoint_json: serde_json::json!({ "url": "https://alice.local:7777" }),
                    credential_ref: "cred_alice".to_string(),
                    trust_tier: PeerTrustTier::RestrictedPeer,
                    default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                    confirm_before_autonomous_ask: true,
                    enabled: true,
                })
                .expect("register Alice on B");
            bots_b
                .set_bot_peer_link_preset(
                    &bot_b_id,
                    vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                )
                .expect("set ReviewBeforeSend");

            runtime_a.attach_peer_pool(Arc::new(ColleagueOneWayPeerPool {
                peers: vec![Arc::new(ColleagueOneWayPeerClient {
                    instance_id: "colleague-bob".to_string(),
                    display_name: "Bob".to_string(),
                    origin_instance_id: "colleague-alice".to_string(),
                    target_bots: bots_b.clone(),
                    online: Arc::new(AtomicBool::new(true)),
                })],
            }));

            let out = bots_a
                .send_peer_collaboration_to_remote(
                    vibex_core::BotPeerCollaborationRequest {
                        from_bot_id: bot_a_id.clone(),
                        from_session_id: bot_a.home_session_id.clone(),
                        to_bot_id: bot_b_id.clone(),
                        kind: vibex_core::BotPeerMessageKind::Consult,
                        title: "Post-restart review".to_string(),
                        message: "Confirm DB pool max connections?".to_string(),
                        item_id: None,
                        prefer_steer: false,
                        from_instance_id: None,
                        to_instance_id: Some("colleague-bob".to_string()),
                        envelope: None,
                    },
                    vibex_core::BotInputAuthority::Owner,
                    None,
                )
                .await
                .expect("send review consult");
            let consult_sid = out.target_session_id.expect("peer consult sid");
            let inbound = bots_b
                .list_peer_inbound_collaborations(&bot_b_id, false)
                .expect("inbound B")
                .into_iter()
                .next()
                .expect("inbound row");
            collab_id = inbound.id.clone();
            delegation_id = bots_a
                .list_remote_delegations(Some(&bot_a_id), false)
                .expect("active A")
                .into_iter()
                .next()
                .expect("delegation row")
                .id;

            assert!(
                bots_b
                    .finalize_colleague_peer_consult_reply_for_test(
                        &collab_id,
                        &bot_b_id,
                        &consult_sid,
                        "colleague-alice",
                        &inbound.trace_id,
                        &inbound.idempotency_key,
                        vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                        "Post-restart review",
                        "DB pool max connections is 32.",
                    )
                    .is_none()
            );

            let _ = runtime_a.shutdown().await;
            let _ = runtime_b.shutdown().await;
        }

        // Phase 2: Reboot fresh Runtime A2 and Runtime B2 from the persisted SQLite DBs.
        let runtime_a2 = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("restart runtime A");
        let runtime_b2 = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("restart runtime B");
        let bots_a2 = runtime_a2.bots().clone();
        let bots_b2 = runtime_b2.bots().clone();

        // Pending NeedsYou review card + draft MUST survive restart intact on B2.
        let needs_after_restart = bots_b2
            .list_needs_you(Some(&bot_b_id))
            .expect("list NeedsYou after restart");
        let card = needs_after_restart
            .iter()
            .find(|c| c.peer_collaboration_id.as_deref() == Some(collab_id.as_str()))
            .expect("peer review card must survive restart");
        assert_eq!(
            card.peer_action_kind,
            Some(vibex_core::PeerNeedsYouActionKind::ReviewOutboundDraft)
        );
        assert_eq!(
            card.peer_reply_draft.as_deref(),
            Some("DB pool max connections is 32.")
        );
        assert_eq!(
            card.peer_recipient_label.as_deref(),
            Some("AliceDurable (Alice)")
        );

        // Owner B approves and sends AFTER restart (while A2 is still detached/offline).
        let resolved = bots_b2
            .resolve_peer_inbound_collaboration(
                &collab_id,
                vibex_core::ResolvePeerInboundAction::SendReply {
                    text: "Confirmed after restart: max connections is 32.".to_string(),
                },
            )
            .await
            .expect("resolve after restart");
        assert_eq!(
            resolved.phase,
            vibex_core::PeerCollaborationPhase::Completed
        );

        // Now attach A2's one-way peer link and reconcile -> A2 pulls the owner-confirmed
        // reply from B2's durable SQLite table!
        runtime_a2.attach_peer_pool(Arc::new(ColleagueOneWayPeerPool {
            peers: vec![Arc::new(ColleagueOneWayPeerClient {
                instance_id: "colleague-bob".to_string(),
                display_name: "Bob".to_string(),
                origin_instance_id: "colleague-alice".to_string(),
                target_bots: bots_b2.clone(),
                online: Arc::new(AtomicBool::new(true)),
            })],
        }));
        let reconciled = runtime_a2
            .peer_pool()
            .reconcile_instance("colleague-bob")
            .await
            .expect("reconcile after restart");
        assert_eq!(reconciled, 1);

        let updated_ticket = bots_a2
            .list_remote_delegations(Some(&bot_a_id), true)
            .expect("list A2 delegations")
            .into_iter()
            .find(|r| r.id == delegation_id)
            .expect("persisted delegation on A2");
        assert_eq!(updated_ticket.status, BotRemoteDelegationStatus::Completed);
        assert_eq!(
            updated_ticket.collab_phase,
            Some(vibex_core::PeerCollaborationPhase::Completed)
        );
        assert_eq!(
            updated_ticket.summary.as_deref(),
            Some("Confirmed after restart: max connections is 32.")
        );

        // Phase 3: TTL expiry sweeps stale inbound NeedsYou and outbound tickets cleanly.
        bots_b2
            .set_bot_peer_link_preset(&bot_b_id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("switch to RelayOnly");
        let _ = bots_a2
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a_id.clone(),
                    from_session_id: None,
                    to_bot_id: bot_b_id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Stale question".to_string(),
                    message: "Will expire after 24h".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("send stale consult");
        assert_eq!(
            bots_b2
                .list_needs_you(Some(&bot_b_id))
                .expect("stale NeedsYou visible")
                .len(),
            1
        );

        let far_future = vibex_core::unix_timestamp_ms() + 48 * 60 * 60 * 1_000;
        let (expired_in, _) = bots_b2
            .expire_stale_peer_collaborations_at(far_future)
            .expect("expire B2");
        let (_, expired_out) = bots_a2
            .expire_stale_peer_collaborations_at(far_future)
            .expect("expire A2");
        assert_eq!(expired_in, 1);
        assert_eq!(expired_out, 1);
        assert!(
            bots_b2
                .list_needs_you(Some(&bot_b_id))
                .expect("expired NeedsYou dismissed")
                .is_empty()
        );

        let _ = runtime_a2.shutdown().await;
        let _ = runtime_b2.shutdown().await;
    }

    #[tokio::test]
    async fn m3_bounded_negotiation_round_cap_stall_breaker_and_consensus_approval() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots().clone();
        let bots_b = runtime_b.bots().clone();
        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "AliceNegotiator".to_string(),
                description: Some("Frontend Bot".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("Frontend Bot".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "BobNegotiator".to_string(),
                description: Some("Backend Bot".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("Backend Bot".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot B");

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-bob".to_string(),
                server_id: "srv_bob".to_string(),
                display_name: "Bob".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://bob.local:7777" }),
                credential_ref: "cred_bob".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Bob on A");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-alice".to_string(),
                server_id: "srv_alice".to_string(),
                display_name: "Alice".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://alice.local:7777" }),
                credential_ref: "cred_alice".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Alice on B");
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::TrustedAuto)
            .expect("set Bob TrustedAuto");

        runtime_a.attach_peer_pool(Arc::new(ColleagueOneWayPeerPool {
            peers: vec![Arc::new(ColleagueOneWayPeerClient {
                instance_id: "colleague-bob".to_string(),
                display_name: "Bob".to_string(),
                origin_instance_id: "colleague-alice".to_string(),
                target_bots: bots_b.clone(),
                online: Arc::new(AtomicBool::new(true)),
            })],
        }));

        // Seed an Owner HumanInput message on A's home session so MCP `vibex_bot_message_peer`
        // executes with Owner authority.
        let home_sid_a = bot_a.home_session_id.clone().expect("bot A home session");
        {
            let mut conn = open_database(&dir_a.path().join("vibex.db")).expect("open db A");
            vibex_db::TimelineRepository::append(
                &mut conn,
                &home_sid_a,
                TimelineSource::User,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "Align auth 422 payload with @BobNegotiator".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: vibex_core::UserMessageDelivery::Prompt,
                    provenance: vibex_core::MessageProvenance::human_input(),
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .expect("seed owner turn on A");
        }

        // 1. Start bounded negotiation via real MCP `vibex_bot_message_peer(mode="negotiate", maxRounds=3)`.
        let use_svc_a = runtime_a.vibex_use();
        let actor_a = VibexUseActor::new(
            use_svc_a.authority(),
            home_sid_a.clone(),
            use_svc_a.activation_revision(),
        );
        let started = use_svc_a
            .call(
                actor_a.clone(),
                VibexUseTool::BotMessagePeer,
                serde_json::json!({
                    "targetBot": "BobNegotiator",
                    "instanceId": "colleague-bob",
                    "mode": "negotiate",
                    "maxRounds": 3,
                    "title": "Auth 422 payload alignment",
                    "message": "Round 1: Frontend expects { code, retryAfterMs } on HTTP 422."
                }),
            )
            .await
            .expect("start negotiation via vibex_bot_message_peer");
        assert_eq!(started["phase"], "negotiating");

        let neg_delegation = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A delegations")
            .into_iter()
            .find(|r| r.title.as_deref() == Some("Auth 422 payload alignment"))
            .expect("negotiation delegation persisted on A");
        assert_eq!(neg_delegation.max_rounds, 3);
        assert_eq!(neg_delegation.turns.len(), 1);

        // Round 2 continues negotiating; Round 3 hits max_rounds budget cap -> AwaitingConsensusApproval!
        let r2 = bots_a
            .send_peer_negotiation_turn(
                &neg_delegation.id,
                "Round 2: Can backend also include fieldErrors array?".to_string(),
                None,
            )
            .await
            .expect("round 2 negotiation turn");
        assert_eq!(
            r2.phase,
            Some(vibex_core::PeerCollaborationPhase::Negotiating)
        );

        let r3 = bots_a
            .send_peer_negotiation_turn(
                &neg_delegation.id,
                "Round 3: Confirming schema v2 with fieldErrors + retryAfterMs.".to_string(),
                None,
            )
            .await
            .expect("round 3 budget cap turn");
        assert_eq!(
            r3.phase,
            Some(vibex_core::PeerCollaborationPhase::AwaitingConsensusApproval),
            "reaching max_rounds must deterministically converge to AwaitingConsensusApproval"
        );

        // 2. Stall breaker test: duplicate identical turn from the same sender trips Failed cleanly.
        let stall_start = use_svc_a
            .call(
                actor_a.clone(),
                VibexUseTool::BotMessagePeer,
                serde_json::json!({
                    "targetBot": "BobNegotiator",
                    "instanceId": "colleague-bob",
                    "mode": "negotiate",
                    "maxRounds": 5,
                    "title": "Stall loop guard",
                    "message": "Repeat exact same proposal"
                }),
            )
            .await
            .expect("start stall test negotiation");
        assert_eq!(stall_start["phase"], "negotiating");
        let stall_del = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A delegations")
            .into_iter()
            .find(|r| r.title.as_deref() == Some("Stall loop guard"))
            .expect("stall delegation on A");
        let stall_out = bots_a
            .send_peer_negotiation_turn(
                &stall_del.id,
                "  repeat   exact SAME proposal  ".to_string(),
                None,
            )
            .await
            .expect("stall breaker return");
        assert_eq!(
            stall_out.phase,
            Some(vibex_core::PeerCollaborationPhase::Failed),
            "repeated identical turn must trip stall breaker"
        );
        assert!(stall_out.note.contains("Negotiation stalled"));

        // 3. `vibex_bot_peer_propose_consensus` via real VibexUseToolHost on B:
        //    - Rejected outside PeerConsult (`home_session_id`)
        //    - Secret in consensus held in DraftReady (redaction guard!)
        //    - Clean consensus surfaces ApproveConsensus on both sides + bilateral signoff completes!
        let use_svc_b = runtime_b.vibex_use();
        let home_sid_b = bot_b.home_session_id.clone().expect("bot B home");
        let home_actor_b = VibexUseActor::new(
            use_svc_b.authority(),
            home_sid_b,
            use_svc_b.activation_revision(),
        );
        let denied_consensus = use_svc_b
            .call(
                home_actor_b,
                VibexUseTool::BotPeerProposeConsensus,
                serde_json::json!({ "summary": "Should fail outside PeerConsult" }),
            )
            .await
            .expect_err("propose_consensus must be denied outside PeerConsult");
        assert_eq!(denied_consensus.code, "peer_consult_session_required");

        let cons_start = use_svc_a
            .call(
                actor_a,
                VibexUseTool::BotMessagePeer,
                serde_json::json!({
                    "targetBot": "BobNegotiator",
                    "instanceId": "colleague-bob",
                    "mode": "negotiate",
                    "maxRounds": 5,
                    "title": "Token rotation contract",
                    "message": "Let's converge on TOKEN_ROTATED behavior."
                }),
            )
            .await
            .expect("start consensus negotiation");
        let consult_sid_b = VibexSessionId::parse(
            cons_start["targetSessionId"]
                .as_str()
                .expect("targetSessionId"),
        )
        .expect("parse consult sid");
        let cons_del_id = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A delegations")
            .into_iter()
            .find(|r| r.title.as_deref() == Some("Token rotation contract"))
            .expect("consensus delegation on A")
            .id;

        let peer_actor_b = VibexUseActor::new(
            use_svc_b.authority(),
            consult_sid_b,
            use_svc_b.activation_revision(),
        );
        // Secret inside consensus proposal MUST be caught and held in DraftReady.
        let secret_res = use_svc_b
            .call(
                peer_actor_b.clone(),
                VibexUseTool::BotPeerProposeConsensus,
                serde_json::json!({
                    "summary": "Use token sk-proj-secretvalue1234567890abcdef for rotation.",
                    "initiatorActions": ["Update client"],
                    "responderActions": ["Update server"]
                }),
            )
            .await
            .expect("redacted consensus call");
        assert_eq!(secret_res["phase"], "draft_ready");
        assert_eq!(secret_res["heldForRedaction"], true);

        // Clean consensus proposal transitions to AwaitingConsensusApproval and pushes to A!
        let clean_res = use_svc_b
            .call(
                peer_actor_b,
                VibexUseTool::BotPeerProposeConsensus,
                serde_json::json!({
                    "summary": "Backend emits TOKEN_ROTATED (401); Frontend refreshes silently once.",
                    "initiatorActions": ["Handle TOKEN_ROTATED in auth interceptor"],
                    "responderActions": ["Return TOKEN_ROTATED code on rotated token reuse"]
                }),
            )
            .await
            .expect("clean consensus call");
        assert_eq!(clean_res["phase"], "awaiting_consensus_approval");
        assert_eq!(clean_res["heldForRedaction"], false);
        let cons_collab_id = clean_res["collaborationId"]
            .as_str()
            .expect("collaborationId")
            .to_string();

        // Wait for A's PeerEventPump to ingest `AwaitingConsensusApproval` + proposal.
        let mut saw_consensus_on_a = false;
        for _ in 0..40 {
            if let Some(row) = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A")
                .into_iter()
                .find(|r| r.id == cons_del_id)
                && row.collab_phase
                    == Some(vibex_core::PeerCollaborationPhase::AwaitingConsensusApproval)
                && row.consensus.is_some()
            {
                saw_consensus_on_a = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_consensus_on_a,
            "consensus proposal must propagate to Initiator A over single-direction bot_events.v1"
        );

        // Bilateral signoff: Alice approves her side, Bob approves his side -> settles Completed!
        let after_alice = bots_a
            .approve_outbound_peer_consensus(&cons_del_id, true)
            .expect("Alice approves consensus");
        assert!(
            after_alice
                .consensus
                .as_ref()
                .is_some_and(|c| c.initiator_approved && !c.responder_approved)
        );
        let after_bob = bots_b
            .resolve_peer_inbound_collaboration(
                &cons_collab_id,
                vibex_core::ResolvePeerInboundAction::ApproveConsensus,
            )
            .await
            .expect("Bob approves consensus");
        assert_eq!(
            after_bob.phase,
            vibex_core::PeerCollaborationPhase::Completed
        );

        let mut settled_a = None;
        for _ in 0..40 {
            if let Some(row) = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A")
                .into_iter()
                .find(|r| r.id == cons_del_id)
                && row.status == BotRemoteDelegationStatus::Completed
            {
                settled_a = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let settled_a = settled_a.expect("bilateral consensus approval must settle A to Completed");
        assert!(
            settled_a
                .consensus
                .as_ref()
                .is_some_and(|c| c.initiator_approved && c.responder_approved)
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn m3_task_handoff_claim_local_owner_execution_and_auto_pr_sync_back() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots().clone();
        let bots_b = runtime_b.bots().clone();
        let bot_a = bots_a
            .create_bot(CreateBotRequest {
                name: "AliceRequester".to_string(),
                description: Some("Requester".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("Requester".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot A");
        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "BobExecutor".to_string(),
                description: Some("Executor".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("Executor".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot B");

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-bob".to_string(),
                server_id: "srv_bob".to_string(),
                display_name: "Bob".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://bob.local:7777" }),
                credential_ref: "cred_bob".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Bob on A");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-alice".to_string(),
                server_id: "srv_alice".to_string(),
                display_name: "Alice".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://alice.local:7777" }),
                credential_ref: "cred_alice".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Alice on B");
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::TrustedAuto)
            .expect("set TrustedAuto");

        runtime_a.attach_peer_pool(Arc::new(ColleagueOneWayPeerPool {
            peers: vec![Arc::new(ColleagueOneWayPeerClient {
                instance_id: "colleague-bob".to_string(),
                display_name: "Bob".to_string(),
                origin_instance_id: "colleague-alice".to_string(),
                target_bots: bots_b.clone(),
                online: Arc::new(AtomicBool::new(true)),
            })],
        }));

        // 1. Alice sends Task Handoff under TrustedAuto -> NEVER executes before Bob claims it!
        let handoff_out = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Handoff,
                    title: "Add TOKEN_ROTATED error code".to_string(),
                    message: "Return HTTP 401 TOKEN_ROTATED and add regression test.".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("send handoff");
        assert!(!handoff_out.woke_target);
        assert_eq!(
            handoff_out.phase,
            Some(vibex_core::PeerCollaborationPhase::AwaitingOwnerReply)
        );
        let handoff_del_id = bots_a
            .list_remote_delegations(Some(&bot_a.id), false)
            .expect("active A")
            .into_iter()
            .next()
            .expect("handoff delegation")
            .id;

        let needs_b = bots_b.list_needs_you(Some(&bot_b.id)).expect("NeedsYou B");
        assert_eq!(needs_b.len(), 1);
        assert_eq!(
            needs_b[0].peer_action_kind,
            Some(vibex_core::PeerNeedsYouActionKind::ClaimHandoffTask)
        );
        let collab_id = needs_b[0].peer_collaboration_id.clone().expect("collab_id");
        let item_id = needs_b[0].item_id.clone().expect("item_id");

        tokio::time::sleep(Duration::from_millis(80)).await;

        // 2. Owner B claims & runs locally -> BotItem binds to B's home_session_id (Working),
        //    and Initiator A observes `ClaimedWorking` over single-direction bot_events.v1!
        let claimed = bots_b
            .resolve_peer_inbound_collaboration(
                &collab_id,
                vibex_core::ResolvePeerInboundAction::ClaimHandoff {
                    run_immediately: true,
                    target_project_id: None,
                },
            )
            .await
            .expect("claim handoff");
        assert_eq!(
            claimed.phase,
            vibex_core::PeerCollaborationPhase::ClaimedWorking
        );
        let mut saw_claimed_working = false;
        for _ in 0..40 {
            if let Some(row) = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A")
                .into_iter()
                .find(|r| r.id == handoff_del_id)
                && row.collab_phase == Some(vibex_core::PeerCollaborationPhase::ClaimedWorking)
            {
                saw_claimed_working = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_claimed_working,
            "ClaimedWorking milestone must push to Initiator A over bot_events.v1"
        );

        // 3. When B's local Bot marks the claimed BotItem `Done` with a merged PR URL,
        //    TrustedAuto automatically syncs completion + PR URL back to A!
        bots_b
            .upsert_item(
                &bot_b.id,
                Some(item_id),
                "Add TOKEN_ROTATED error code".to_string(),
                Some("Implemented TOKEN_ROTATED and added unit test.".to_string()),
                vibex_core::BotItemStatus::Done,
                bot_b.home_session_id.clone(),
                Vec::new(),
                vec![vibex_core::BotPrRef {
                    repo: "vibex-ai/vibex".to_string(),
                    number: 303,
                    url: Some("https://github.com/vibex-ai/vibex/pull/303".to_string()),
                    state: Some("merged".to_string()),
                }],
                None,
            )
            .expect("mark claimed item done with merged PR");

        let mut completed_a = None;
        for _ in 0..40 {
            if let Some(row) = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list A")
                .into_iter()
                .find(|r| r.id == handoff_del_id)
                && row.status == BotRemoteDelegationStatus::Completed
            {
                completed_a = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let completed_a = completed_a.expect("claimed handoff completion must auto-sync back to A");
        let summary = completed_a.summary.as_deref().unwrap_or_default();
        assert!(summary.contains("Implemented TOKEN_ROTATED"));
        assert!(
            summary.contains("https://github.com/vibex-ai/vibex/pull/303"),
            "auto-synced summary must carry linked PR URL, got: {summary}"
        );

        // 4. ReviewBeforeSend handoff completion holds in DraftReady + NeedsYou until Owner B approves.
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::ReviewBeforeSend)
            .expect("switch Bob to ReviewBeforeSend");
        let _ = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Handoff,
                    title: "Audit rate limit headers".to_string(),
                    message: "Verify Retry-After header format.".to_string(),
                    item_id: None,
                    prefer_steer: false,
                    from_instance_id: None,
                    to_instance_id: Some("colleague-bob".to_string()),
                    envelope: None,
                },
                vibex_core::BotInputAuthority::Owner,
                None,
            )
            .await
            .expect("send review handoff");
        let review_card = bots_b
            .list_needs_you(Some(&bot_b.id))
            .expect("NeedsYou B")
            .into_iter()
            .find(|c| c.title.contains("Audit rate limit headers"))
            .expect("review handoff claim card");
        let review_collab_id = review_card.peer_collaboration_id.expect("collab id");
        let review_item_id = review_card.item_id.expect("item id");
        bots_b
            .resolve_peer_inbound_collaboration(
                &review_collab_id,
                vibex_core::ResolvePeerInboundAction::ClaimHandoff {
                    run_immediately: false,
                    target_project_id: None,
                },
            )
            .await
            .expect("claim to backlog");
        bots_b
            .update_item_status(
                &review_item_id,
                vibex_core::BotItemStatus::Done,
                Some("Verified Retry-After header uses integer seconds.".to_string()),
            )
            .expect("finish review handoff item");
        let held_review = bots_b
            .list_needs_you(Some(&bot_b.id))
            .expect("NeedsYou after review handoff done")
            .into_iter()
            .find(|c| c.peer_collaboration_id.as_deref() == Some(review_collab_id.as_str()))
            .expect("ReviewBeforeSend handoff completion must wait in NeedsYou for owner sync");
        assert_eq!(
            held_review.peer_action_kind,
            Some(vibex_core::PeerNeedsYouActionKind::ReviewOutboundDraft)
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn m3_promote_to_federated_room_preset_gating_and_shared_checklist_sync() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let dir_c = tempfile::tempdir().expect("tempdir C");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("start runtime B");
        let runtime_c = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_c.path()))
            .await
            .expect("start runtime C");

        let bots_a = runtime_a.bots().clone();
        let bots_b = runtime_b.bots().clone();
        let bots_c = runtime_c.bots().clone();

        let mk_bot = |name: &str| CreateBotRequest {
            name: name.to_string(),
            description: Some(format!("{name} Bot")),
            template_id: None,
            avatar: None,
            reply_style: None,
            soul: Some(format!("{name} Bot")),
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            memory_config: None,
            look_around: None,
        };
        let bot_a = bots_a.create_bot(mk_bot("AliceHost")).await.expect("bot A");
        let bot_b = bots_b
            .create_bot(mk_bot("BobTrusted"))
            .await
            .expect("bot B");
        let bot_c = bots_c
            .create_bot(mk_bot("CarolRelay"))
            .await
            .expect("bot C");
        let bot_c_off = bots_c
            .create_bot(mk_bot("CarolPrivate"))
            .await
            .expect("bot C off");

        // Register colleagues: Bob = TrustedAuto, Carol = RelayOnly, CarolPrivate = Off.
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-alice".to_string(),
                server_id: "srv_alice".to_string(),
                display_name: "Alice".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://alice.local:7777" }),
                credential_ref: "cred_a".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Alice on B");
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::TrustedAuto)
            .expect("Bob TrustedAuto");

        bots_c
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "colleague-alice".to_string(),
                server_id: "srv_alice".to_string(),
                display_name: "Alice".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://alice.local:7777" }),
                credential_ref: "cred_a".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::RelayOnly,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register Alice on C");
        bots_c
            .set_bot_peer_link_preset(&bot_c.id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("Carol RelayOnly");
        // CarolPrivate stays Off (default)!

        // Seed a converged peer collaboration with consensus on Host A, then promote it to a Room!
        let home_sid_a = bot_a.home_session_id.clone().expect("home sid A");
        {
            let conn = open_database(&dir_a.path().join("vibex.db")).expect("open db A");
            vibex_db::BotRemoteDelegationRepository::reserve_peer_collaboration(
                &conn,
                &vibex_db::CreatePeerCollaborationLedgerInput {
                    id: "brc_promote_1",
                    bot_id: &bot_a.id,
                    parent_session_id: &home_sid_a,
                    item_id: None,
                    instance_id: "colleague-bob",
                    instance_label: Some("Bob"),
                    delegation_kind: BotRemoteDelegationKind::PeerConsult,
                    trace_id: "trace-promote-1",
                    idempotency_key: "idemp-promote-1",
                    target_bot_id: &bot_b.id,
                    target_bot_label: Some("BobTrusted"),
                    title: Some("Auth v2 Launch Room"),
                    initial_status: BotRemoteDelegationStatus::Completed,
                },
            )
            .expect("reserve delegation");
            let consensus = vibex_core::PeerConsensusProposal {
                summary: "Ship Auth v2 together on Friday.".to_string(),
                initiator_actions: vec!["Update frontend login flow".to_string()],
                responder_actions: vec!["Ship backend TOKEN_ROTATED endpoint".to_string()],
                initiator_approved: true,
                responder_approved: true,
            };
            vibex_db::BotRemoteDelegationRepository::update_collaboration_negotiation(
                &conn,
                "brc_promote_1",
                BotRemoteDelegationStatus::Completed,
                Some(vibex_core::PeerCollaborationPhase::Completed),
                Some(2),
                None,
                Some(&consensus),
                Some("Ship Auth v2 together on Friday."),
                None,
            )
            .expect("attach consensus");
        }

        let room = bots_a
            .promote_peer_collaboration_to_room("brc_promote_1", None)
            .expect("promote collaboration to Host-Anchored BotRoom");
        assert_eq!(room.title, "Auth v2 Launch Room");
        assert_eq!(room.member_refs.len(), 2);

        // Verify pinned summary message + auto-seeded shared checklist items!
        let room_msgs = bots_a
            .list_bot_room_messages(&room.id, Some(10))
            .expect("list room messages");
        assert_eq!(room_msgs.len(), 1);
        assert!(
            room_msgs[0]
                .text
                .contains("Ship Auth v2 together on Friday.")
        );

        let seeded_items = bots_a
            .list_bot_room_shared_items(&room.id)
            .expect("list seeded checklist items");
        assert_eq!(seeded_items.len(), 2);
        let alice_item = seeded_items
            .iter()
            .find(|i| i.title == "Update frontend login flow")
            .expect("Alice checklist item");
        let bob_item = seeded_items
            .iter()
            .find(|i| i.title == "Ship backend TOKEN_ROTATED endpoint")
            .expect("Bob checklist item");
        assert_eq!(
            bob_item.assignee_instance_id.as_deref(),
            Some("colleague-bob")
        );
        assert_eq!(bob_item.assignee_bot_id.as_ref(), Some(&bot_b.id));

        // Add Carol (RelayOnly) to the room and wire 3-runtime peer pool on Host A.
        let _ = bots_a
            .update_bot_room(vibex_core::UpdateBotRoomRequest {
                room_id: room.id.clone(),
                title: None,
                lead_bot_id: None,
                member_bot_ids: None,
                member_refs: Some(vec![
                    vibex_core::QualifiedBotRef {
                        instance_id: None,
                        bot_id: bot_a.id.clone(),
                        cached_name: Some("AliceHost".to_string()),
                    },
                    vibex_core::QualifiedBotRef::remote(
                        "colleague-bob".to_string(),
                        bot_b.id.clone(),
                        Some("BobTrusted".to_string()),
                    ),
                    vibex_core::QualifiedBotRef::remote(
                        "colleague-carol".to_string(),
                        bot_c.id.clone(),
                        Some("CarolRelay".to_string()),
                    ),
                ]),
                reply_mode: Some(vibex_core::BotRoomReplyMode::All),
            })
            .expect("add Carol to room");

        // Bob's simulated room reply proposes TWO checklist updates:
        //  1) Bob's own item -> MUST SUCCEED (Done + PR URL)
        //  2) Alice's local item -> MUST BE REJECTED by Host authorization check!
        let bob_reply_text = format!(
            "Backend PR merged and verified!\n[CHECKLIST_UPDATE item={} status=done pr=https://github.com/vibex-ai/vibex/pull/77]\n[CHECKLIST_UPDATE item={} status=done pr=https://github.com/vibex-ai/vibex/pull/999]",
            bob_item.id, alice_item.id
        );
        let bob_peer = Arc::new(LoopbackPeerClient {
            instance_id: "colleague-bob".to_string(),
            display_name: "Bob".to_string(),
            sender_label: "peer:colleague:colleague-alice".to_string(),
            target_bots: bots_b.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: Some(bob_reply_text),
        });
        let carol_peer = Arc::new(LoopbackPeerClient {
            instance_id: "colleague-carol".to_string(),
            display_name: "Carol".to_string(),
            sender_label: "peer:colleague:colleague-alice".to_string(),
            target_bots: bots_c.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: None,
        });
        runtime_a.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![bob_peer, carol_peer],
        }));

        // Verify Off Bot (`CarolPrivate`) rejects ExecuteRemoteRoomTurn with peer_bot_access_denied!
        let off_err = bots_c
            .execute_remote_action(
                RemoteBotAction::ExecuteRemoteRoomTurn {
                    room_id: room.id.clone(),
                    host_instance_id: "colleague-alice".to_string(),
                    room_title: room.title.clone(),
                    target_bot_id: bot_c_off.id.clone(),
                    turn_id: "rturn-off".to_string(),
                    sender_label: "Alice".to_string(),
                    trigger_message_id: "msg-0".to_string(),
                    text: "Hi private bot".to_string(),
                    recent_messages: Vec::new(),
                    allow_quiet: true,
                    envelope: vibex_core::PeerCollaborationEnvelope::new_root(
                        "trace-off-room".to_string(),
                        "idemp-off-room".to_string(),
                        "colleague-alice".to_string(),
                        bot_a.id.clone(),
                        bot_a.name.clone(),
                        vibex_core::BotInputAuthority::InfoOnly,
                        None,
                    ),
                },
                "peer:colleague:colleague-alice".to_string(),
            )
            .await
            .expect_err("Off Bot must reject remote room turns");
        assert_eq!(off_err.code, "peer_bot_access_denied");

        // Route message to @BobTrusted and @CarolRelay in Host room!
        let _ = bots_a
            .route_bot_room_message(
                &room.id,
                "Alice",
                "@BobTrusted @CarolRelay please share status for Friday release!".to_string(),
                Vec::new(),
            )
            .await
            .expect("route room message");

        // Wait for Bob's reply & checklist sync on Host A, and Carol's RelayOnly NeedsYou on C.
        let mut synced = false;
        for _ in 0..40 {
            let items = bots_a
                .list_bot_room_shared_items(&room.id)
                .expect("list items");
            let bob_now = items.iter().find(|i| i.id == bob_item.id).unwrap();
            let alice_now = items.iter().find(|i| i.id == alice_item.id).unwrap();
            if bob_now.status == vibex_core::BotRoomSharedItemStatus::Done {
                assert_eq!(
                    bob_now.linked_pr_url.as_deref(),
                    Some("https://github.com/vibex-ai/vibex/pull/77")
                );
                assert_eq!(
                    alice_now.status,
                    vibex_core::BotRoomSharedItemStatus::Open,
                    "Host MUST reject remote Bot attempting to modify another member's checklist item"
                );
                assert!(alice_now.linked_pr_url.is_none());
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            synced,
            "Bob's authorized checklist update must sync on Room Host"
        );

        // Verify Carol (RelayOnly) surfaced a NeedsYou card locally on Runtime C without blocking room.
        let mut carol_notified = false;
        for _ in 0..30 {
            let needs_c = bots_c.list_needs_you(Some(&bot_c.id)).expect("NeedsYou C");
            if needs_c
                .iter()
                .any(|c| c.title.contains("Auth v2 Launch Room"))
            {
                carol_notified = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            carol_notified,
            "RelayOnly colleague Bot must surface NeedsYou locally on room mention"
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
        let _ = runtime_c.shutdown().await;
    }

    #[tokio::test]
    async fn p1_disconnect_cascade_revocation_audit_and_autonomous_ask_offer() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let config_a = DesktopRuntimeConfig::isolated_test(dir_a.path());
        let db_path_a = config_a.database_path.clone();
        let runtime_a = DesktopRuntime::start(config_a)
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots().clone();
        let bots_b = runtime_b.bots().clone();
        let mk_bot = |name: &str, desc: &str, soul: &str| CreateBotRequest {
            name: name.to_string(),
            description: Some(desc.to_string()),
            template_id: Some(BotTemplateId::Custom),
            avatar: None,
            reply_style: None,
            soul: Some(soul.to_string()),
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: vec![],
            skill_project_ids: vec![],
            memory_config: None,
            look_around: None,
        };
        let bot_a = bots_a
            .create_bot(mk_bot("BotA", "Initiator", "Coordinate via Bot Link."))
            .await
            .expect("create BotA");
        let bot_b = bots_b
            .create_bot(mk_bot("BotB", "Responder", "Answer via Bot Link."))
            .await
            .expect("create BotB");

        // Register a real PeerBotOnly RemoteDevice on Runtime A whose device_id is stored as peer credential_ref.
        let paired_device_id = vibex_core::DeviceId::new();
        {
            let now_ms = unix_timestamp_ms();
            let conn_a = open_database(&db_path_a).expect("open db A");
            vibex_db::RemoteDeviceRepository::upsert(
                &conn_a,
                &vibex_db::RemoteDeviceRecord {
                    detail: vibex_core::RemoteDeviceDetail {
                        device_id: paired_device_id.clone(),
                        display_name: "Peer B".to_string(),
                        public_key: Some("pk_peer_b".to_string()),
                        grant_revision: 1,
                        permission_level: vibex_core::RemoteDevicePermissionLevel::PeerBotOnly,
                        status: vibex_core::RemoteDeviceStatus::Active,
                        paired_at_ms: Some(now_ms),
                        last_seen_at_ms: Some(now_ms),
                        revoked_at_ms: None,
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    },
                    auth_secret_hash: "hash_peer_b".to_string(),
                    device_role: vibex_core::RemoteDeviceRole::PeerInstance,
                },
            )
            .expect("insert remote device");
        }

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-b".to_string(),
                server_id: "srv-peer-b".to_string(),
                display_name: "Peer B".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "deviceId": paired_device_id.as_str() }),
                credential_ref: paired_device_id.as_str().to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-b on A");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-a".to_string(),
                server_id: "srv-peer-a".to_string(),
                display_name: "Peer A".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({}),
                credential_ref: "cred_a".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::RelayOnly,
                confirm_before_autonomous_ask: true,
                enabled: true,
            })
            .expect("register peer-a on B");
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("set BotB RelayOnly");

        let client_a_to_b = Arc::new(LoopbackPeerClient {
            instance_id: "peer-b".to_string(),
            display_name: "Peer B".to_string(),
            sender_label: "peer:colleague:peer-a".to_string(),
            target_bots: bots_b.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: None,
        });
        runtime_a.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![client_a_to_b],
        }));

        // P1-2: Autonomous (InfoOnly) ask with confirm_before_autonomous_ask=true must
        // persist a BotOfferCard (`peer_autonomous_ask_confirm`) and return confirmation_required.
        let auto_err = bots_a
            .send_peer_collaboration_to_remote(
                vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: bot_a.id.clone(),
                    from_session_id: bot_a.home_session_id.clone(),
                    from_instance_id: Some("peer-a".to_string()),
                    to_instance_id: Some("peer-b".to_string()),
                    to_bot_id: bot_b.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Consult,
                    title: "Schema freeze check".to_string(),
                    message: "Check token ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890 status"
                        .to_string(),
                    item_id: None,
                    prefer_steer: false,
                    envelope: None,
                },
                vibex_core::BotInputAuthority::InfoOnly,
                None,
            )
            .await
            .expect_err("autonomous ask must require inline owner confirmation");
        assert_eq!(auto_err.code, "peer_autonomous_ask_confirmation_required");

        let offers = bots_a.list_offers(&bot_a.id).expect("list offers");
        let confirm_offer = offers
            .iter()
            .find(|c| c.kind == "peer_autonomous_ask_confirm" && !c.accepted)
            .expect("inline autonomous ask confirmation BotOfferCard must be persisted");
        assert_eq!(confirm_offer.action_label, "发送询问");
        assert!(
            !confirm_offer
                .description
                .contains("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            "offer card preview must redact detected secrets"
        );

        // Accepting the inline offer card dispatches the ask under Owner authority!
        bots_a
            .accept_offer(&bot_a.id, &confirm_offer.offer_id)
            .expect("accept peer autonomous ask offer");
        let mut dispatched_del = None;
        for _ in 0..40 {
            let dels = bots_a
                .list_remote_delegations(Some(&bot_a.id), true)
                .expect("list delegations");
            if let Some(d) = dels.into_iter().find(|d| d.instance_id == "peer-b") {
                dispatched_del = Some(d);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let dispatched_del =
            dispatched_del.expect("accepting offer card must dispatch peer ask to peer-b");
        assert!(!dispatched_del.status.is_terminal());

        // Also seed an active inbound collaboration + linked NeedsYou BotItem from peer-b on Runtime A.
        let linked_item = bots_a
            .upsert_item(
                &bot_a.id,
                None,
                "Peer B inbound check".to_string(),
                None,
                vibex_core::BotItemStatus::NeedsYou,
                None,
                Vec::new(),
                Vec::new(),
                None,
            )
            .expect("create NeedsYou item on A");
        let inbound_id = "pinb_disconnect_test_1";
        {
            let conn_a = open_database(&db_path_a).expect("open db A");
            vibex_db::BotPeerInboundCollaborationRepository::reserve(
                &conn_a,
                &vibex_db::CreatePeerInboundCollaborationInput {
                    id: inbound_id,
                    origin_instance_id: "peer-b",
                    origin_bot_id: &bot_b.id,
                    origin_bot_name: "BotB",
                    target_bot_id: &bot_a.id,
                    peer_consult_session_id: None,
                    linked_item_id: Some(&linked_item.id),
                    trace_id: "trace-inbound-cancel-1",
                    idempotency_key: "idemp-inbound-cancel-1",
                    mode: vibex_core::PeerCollaborationMode::Consult,
                    effective_preset: vibex_core::BotPeerLinkPreset::RelayOnly,
                    phase: vibex_core::PeerCollaborationPhase::AwaitingOwnerReply,
                    round_index: 1,
                    max_rounds: 1,
                    title: "Inbound from peer-b",
                    request_body: "Can we deploy?",
                    expires_at_ms: unix_timestamp_ms() + 86_400_000,
                },
            )
            .expect("seed active inbound on A");
        }

        // P1-1 + P1-5: Disconnecting peer-b MUST cascade-cancel active outbound delegations,
        // active inbound collaborations, linked NeedsYou items, revoke RemoteDevice, and persist redacted audit logs!
        assert!(
            bots_a
                .remove_peer_instance("peer-b")
                .expect("remove peer-b")
        );

        let conn_a = open_database(&db_path_a).expect("reopen db A");
        let del_after = vibex_db::BotRemoteDelegationRepository::get(&conn_a, &dispatched_del.id)
            .expect("get delegation")
            .expect("delegation exists");
        assert_eq!(del_after.status, BotRemoteDelegationStatus::Canceled);
        assert_eq!(
            del_after.collab_phase,
            Some(vibex_core::PeerCollaborationPhase::Canceled)
        );

        let inbound_after =
            vibex_db::BotPeerInboundCollaborationRepository::get(&conn_a, inbound_id)
                .expect("get inbound")
                .expect("inbound exists");
        assert_eq!(
            inbound_after.phase,
            vibex_core::PeerCollaborationPhase::Canceled
        );

        let item_after = vibex_db::BotItemRepository::get(&conn_a, &linked_item.id)
            .expect("get item")
            .expect("item exists");
        assert_eq!(item_after.status, vibex_core::BotItemStatus::Canceled);

        let dev_after = vibex_db::RemoteDeviceRepository::get(&conn_a, &paired_device_id)
            .expect("get device")
            .expect("device exists");
        assert!(
            dev_after.detail.revoked_at_ms.is_some(),
            "disconnecting peer instance must revoke paired RemoteDevice credential"
        );

        let audits = vibex_db::RemoteAuditRepository::list(
            &conn_a,
            &vibex_core::RemoteAuditListRequest {
                device_id: None,
                limit: Some(50),
            },
        )
        .expect("list remote audits");
        assert!(
            audits
                .iter()
                .any(|a| a.redacted_summary.contains("peer_link.disconnected")),
            "disconnect must record durable peer_link.disconnected audit entry"
        );
        assert!(
            audits
                .iter()
                .any(|a| a.redacted_summary.contains("peer_link.device_revoked")),
            "disconnect must record durable peer_link.device_revoked audit entry"
        );
        assert!(
            audits.iter().all(|a| !a
                .redacted_summary
                .contains("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ")),
            "audit logs must never store unredacted secrets"
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn p1_federated_room_review_first_push_back_and_consensus_split_actions() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let config_a = DesktopRuntimeConfig::isolated_test(dir_a.path());
        let config_b = DesktopRuntimeConfig::isolated_test(dir_b.path());
        let db_path_a = config_a.database_path.clone();
        let db_path_b = config_b.database_path.clone();
        let runtime_a = DesktopRuntime::start(config_a)
            .await
            .expect("start runtime A");
        let runtime_b = DesktopRuntime::start(config_b)
            .await
            .expect("start runtime B");

        let bots_a = runtime_a.bots().clone();
        let bots_b = runtime_b.bots().clone();
        let mk_bot = |name: &str, desc: &str, soul: &str| CreateBotRequest {
            name: name.to_string(),
            description: Some(desc.to_string()),
            template_id: Some(BotTemplateId::Custom),
            avatar: None,
            reply_style: None,
            soul: Some(soul.to_string()),
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: vec![],
            skill_project_ids: vec![],
            memory_config: None,
            look_around: None,
        };
        let bot_a = bots_a
            .create_bot(mk_bot("HostLead", "Room host", "Host federated room."))
            .await
            .expect("create HostLead");
        let bot_b = bots_b
            .create_bot(mk_bot(
                "PeerReviewBot",
                "Review-first remote participant",
                "Participate carefully.",
            ))
            .await
            .expect("create PeerReviewBot");

        bots_a
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-b".to_string(),
                server_id: "srv-peer-b".to_string(),
                display_name: "Peer B".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({}),
                credential_ref: "cred_b".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: false,
                enabled: true,
            })
            .expect("register peer-b on A");
        bots_b
            .upsert_peer_instance(UpsertPeerInstanceRequest {
                instance_id: "peer-a".to_string(),
                server_id: "srv-peer-a".to_string(),
                display_name: "Peer A".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({}),
                credential_ref: "cred_a".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::RelayOnly,
                confirm_before_autonomous_ask: false,
                enabled: true,
            })
            .expect("register peer-a on B");
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("set PeerReviewBot RelayOnly");

        let client_a_to_b = Arc::new(LoopbackPeerClient {
            instance_id: "peer-b".to_string(),
            display_name: "Peer B".to_string(),
            sender_label: "peer:colleague:peer-a".to_string(),
            target_bots: bots_b.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: None,
        });
        runtime_a.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![client_a_to_b],
        }));

        // P1-4: Host A creates a federated BotRoom including remote PeerReviewBot (RelayOnly / held_for_review).
        let room = bots_a
            .create_bot_room(vibex_core::CreateBotRoomRequest {
                title: "Release Sync Room".to_string(),
                member_bot_ids: vec![bot_a.id.clone()],
                member_refs: Some(vec![
                    vibex_core::QualifiedBotRef {
                        instance_id: None,
                        bot_id: bot_a.id.clone(),
                        cached_name: Some("HostLead".to_string()),
                    },
                    vibex_core::QualifiedBotRef::remote(
                        "peer-b".to_string(),
                        bot_b.id.clone(),
                        Some("PeerReviewBot".to_string()),
                    ),
                ]),
                lead_bot_id: Some(bot_a.id.clone()),
                group_id: None,
                reply_mode: Some(vibex_core::BotRoomReplyMode::All),
            })
            .expect("create federated room");

        bots_a
            .route_bot_room_message(
                &room.id,
                "Owner A",
                "@PeerReviewBot please confirm release branch cut time".to_string(),
                Vec::new(),
            )
            .await
            .expect("route message in host room");

        // Wait for PeerReviewBot on Runtime B to persist a room:<room_id>:<turn_id> inbound record.
        let mut room_inbound = None;
        for _ in 0..40 {
            let inbounds = bots_b
                .list_peer_inbound_collaborations(&bot_b.id, false)
                .expect("list inbound on B");
            if let Some(rec) = inbounds
                .into_iter()
                .find(|r| r.trace_id.starts_with(&format!("room:{}:", room.id)))
            {
                room_inbound = Some(rec);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let room_inbound =
            room_inbound.expect("held federated room turn must persist inbound collaboration on B");
        assert!(room_inbound.linked_item_id.is_some());

        // Owner B reviews and clicks SendReply -> must auto-post back into Host A's BotRoom over bot_events.v1!
        bots_b
            .resolve_peer_inbound_collaboration(
                &room_inbound.id,
                vibex_core::ResolvePeerInboundAction::SendReply {
                    text: "Release branch cuts at 16:00 UTC today.".to_string(),
                },
            )
            .await
            .expect("Owner B approves room reply");

        let mut posted_in_host_room = false;
        for _ in 0..50 {
            let msgs = bots_a
                .list_bot_room_messages(&room.id, Some(20))
                .expect("list host room messages");
            if msgs.iter().any(|m| {
                m.sender_bot_id.as_ref() == Some(&bot_b.id)
                    && m.text.contains("Release branch cuts at 16:00 UTC today.")
            }) {
                posted_in_host_room = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            posted_in_host_room,
            "owner-approved remote room reply must auto-post into Host BotRoom over single-direction bot_events.v1"
        );

        // UI-2 Backend: Verify RequestConsensusChanges & ApproveConsensusPlanOnly transitions + propagation!
        let trace_cons = "trace-consensus-split-1";
        let idemp_cons = "idemp-consensus-split-1";
        {
            let conn_a = open_database(&db_path_a).expect("open db A");
            let (ticket, _) = vibex_db::BotRemoteDelegationRepository::reserve_peer_collaboration(
                &conn_a,
                &vibex_db::CreatePeerCollaborationLedgerInput {
                    id: "brc_cons_split_1",
                    bot_id: &bot_a.id,
                    parent_session_id: bot_a.home_session_id.as_ref().expect("home sid A"),
                    item_id: None,
                    instance_id: "peer-b",
                    instance_label: Some("Peer B"),
                    delegation_kind: vibex_core::BotRemoteDelegationKind::PeerConsult,
                    trace_id: trace_cons,
                    idempotency_key: idemp_cons,
                    target_bot_id: &bot_b.id,
                    target_bot_label: Some("PeerReviewBot"),
                    title: Some("API v3 alignment"),
                    initial_status: BotRemoteDelegationStatus::BlockedApproval,
                },
            )
            .expect("reserve consensus ticket on A");
            let _ = vibex_db::BotRemoteDelegationRepository::update_collaboration_negotiation(
                &conn_a,
                &ticket.id,
                BotRemoteDelegationStatus::BlockedApproval,
                Some(vibex_core::PeerCollaborationPhase::AwaitingConsensusApproval),
                Some(2),
                None,
                Some(&vibex_core::PeerConsensusProposal {
                    summary: "Unify error codes".to_string(),
                    initiator_actions: vec!["Update client parser".to_string()],
                    responder_actions: vec!["Add 422 code map".to_string()],
                    initiator_approved: false,
                    responder_approved: false,
                }),
                None,
                None,
            );
            runtime_a.peer_pool().ensure_pump("peer-b");
        }
        let cons_inbound_id = "pinb_cons_split_1";
        {
            let conn_b = open_database(&db_path_b).expect("open db B");
            vibex_db::BotPeerInboundCollaborationRepository::reserve(
                &conn_b,
                &vibex_db::CreatePeerInboundCollaborationInput {
                    id: cons_inbound_id,
                    origin_instance_id: "peer-a",
                    origin_bot_id: &bot_a.id,
                    origin_bot_name: "HostLead",
                    target_bot_id: &bot_b.id,
                    peer_consult_session_id: None,
                    linked_item_id: None,
                    trace_id: trace_cons,
                    idempotency_key: idemp_cons,
                    mode: vibex_core::PeerCollaborationMode::Negotiate,
                    effective_preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                    phase: vibex_core::PeerCollaborationPhase::AwaitingConsensusApproval,
                    round_index: 2,
                    max_rounds: 5,
                    title: "API v3 alignment",
                    request_body: "Align API v3 error codes",
                    expires_at_ms: unix_timestamp_ms() + 86_400_000,
                },
            )
            .expect("seed consensus inbound on B");
            let _ = vibex_db::BotPeerInboundCollaborationRepository::update_state(
                &conn_b,
                cons_inbound_id,
                vibex_core::PeerCollaborationPhase::AwaitingConsensusApproval,
                None,
                None,
                None,
                None,
                Some(2),
                None,
                Some(&vibex_core::PeerConsensusProposal {
                    summary: "Unify error codes".to_string(),
                    initiator_actions: vec!["Update client parser".to_string()],
                    responder_actions: vec!["Add 422 code map".to_string()],
                    initiator_approved: false,
                    responder_approved: false,
                }),
            );
        }

        // Wait briefly for A's pump to attach to B's event bus before emitting consensus revision.
        tokio::time::sleep(Duration::from_millis(120)).await;

        let revised = bots_b
            .resolve_peer_inbound_collaboration(
                cons_inbound_id,
                vibex_core::ResolvePeerInboundAction::RequestConsensusChanges {
                    feedback: "Keep legacy 400 fallback for mobile v1".to_string(),
                },
            )
            .await
            .expect("request consensus changes");
        assert_eq!(
            revised.phase,
            vibex_core::PeerCollaborationPhase::Negotiating
        );
        assert_eq!(revised.round_index, 3);

        let mut saw_revision_on_a = false;
        for _ in 0..40 {
            let conn_a = open_database(&db_path_a).expect("open db A");
            if let Ok(Some(row)) =
                vibex_db::BotRemoteDelegationRepository::get(&conn_a, "brc_cons_split_1")
                && row.collab_phase == Some(vibex_core::PeerCollaborationPhase::Negotiating)
                && row
                    .turns
                    .iter()
                    .any(|t| t.summary.contains("Keep legacy 400 fallback"))
            {
                saw_revision_on_a = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_revision_on_a,
            "RequestConsensusChanges must transition back to Negotiating and propagate feedback to Initiator A"
        );

        let plan_only = bots_b
            .resolve_peer_inbound_collaboration(
                cons_inbound_id,
                vibex_core::ResolvePeerInboundAction::ApproveConsensusPlanOnly,
            )
            .await
            .expect("approve consensus plan only");
        assert_eq!(
            plan_only.phase,
            vibex_core::PeerCollaborationPhase::Completed
        );
        assert!(
            plan_only
                .final_reply
                .as_deref()
                .is_some_and(|s| s.starts_with("[Plan Approved]"))
        );
        assert!(
            plan_only
                .consensus
                .as_ref()
                .is_some_and(|c| c.responder_approved)
        );

        let _ = runtime_a.shutdown().await;
        let _ = runtime_b.shutdown().await;
    }

    #[tokio::test]
    async fn peer_pool_recovers_from_poisoned_mutexes_and_caps_suppressed_idle_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        {
            let mut conn = open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
        }
        let handle = PeerPoolHandle::new(db_path);

        // Poison pumps and suppressed_idle_sessions mutexes.
        let _ = std::thread::spawn({
            let pumps = Arc::clone(&handle.pumps);
            move || {
                let _guard = pumps.lock().unwrap();
                panic!("intentional pumps poison");
            }
        })
        .join();
        assert!(handle.pumps.is_poisoned());

        let _ = std::thread::spawn({
            let suppressed = Arc::clone(&handle.suppressed_idle_sessions);
            move || {
                let _guard = suppressed.lock().unwrap();
                panic!("intentional suppressed_idle_sessions poison");
            }
        })
        .join();
        assert!(handle.suppressed_idle_sessions.is_poisoned());

        // Shutdown and try_exit_pump_if_idle recover cleanly from poisoned pumps.
        assert!(handle.try_exit_pump_if_idle("peer-alpha"));
        handle.shutdown();

        // Keep one active in-flight guard and insert > MAX_SUPPRESSED_IDLE_SESSIONS armed entries;
        // the map stays capped at MAX_SUPPRESSED_IDLE_SESSIONS and preserves the active in-flight entry.
        let active_session = VibexSessionId::new();
        let active_guard =
            handle.begin_remote_idle_suppression("peer-alpha".to_string(), active_session.clone());

        let mut stale_sessions = Vec::new();
        for _ in 0..(MAX_SUPPRESSED_IDLE_SESSIONS + 64) {
            let sid = VibexSessionId::new();
            let mut g = handle.begin_remote_idle_suppression("peer-alpha".to_string(), sid.clone());
            g.arm_post_send_verification();
            drop(g);
            stale_sessions.push(sid);
        }

        {
            let guard = handle
                .suppressed_idle_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            assert_eq!(guard.len(), MAX_SUPPRESSED_IDLE_SESSIONS);
            assert!(
                guard.contains_key(&("peer-alpha".to_string(), active_session.clone())),
                "active in-flight suppression entry must be preserved over stale verification entries"
            );
            assert!(
                !guard.contains_key(&("peer-alpha".to_string(), stale_sessions[0].clone())),
                "oldest stale verification entry should have been evicted"
            );
            assert!(
                guard.contains_key(&(
                    "peer-alpha".to_string(),
                    stale_sessions.last().unwrap().clone()
                )),
                "newest verification entry should be retained"
            );
        }

        drop(active_guard);
    }

    #[tokio::test]
    async fn peer_direct_message_keeps_pump_active_and_reconciles_owner_reply() {
        let dir_a = tempfile::tempdir().expect("tempdir A");
        let dir_b = tempfile::tempdir().expect("tempdir B");
        let runtime_a = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_a.path()))
            .await
            .expect("boot runtime A");
        let runtime_b = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(dir_b.path()))
            .await
            .expect("boot runtime B");
        let bots_a = runtime_a.bots();
        let bots_b = runtime_b.bots();

        let bot_b = bots_b
            .create_bot(CreateBotRequest {
                name: "Dev Steward".to_string(),
                description: Some("Remote linked bot".to_string()),
                template_id: Some(BotTemplateId::EngineeringPartner),
                avatar: None,
                reply_style: None,
                soul: Some("Answer safely.".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: Some(BotExecutionPolicy::DelegateCodeWork),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot_b");
        bots_b
            .set_bot_peer_link_preset(&bot_b.id, vibex_core::BotPeerLinkPreset::RelayOnly)
            .expect("enable RelayOnly on bot_b");

        let peer_b_client = Arc::new(LoopbackPeerClient {
            instance_id: "peer-dev".to_string(),
            display_name: "公司".to_string(),
            sender_label: "peer:colleague:peer:device:dev_local_colleague".to_string(),
            target_bots: bots_b.clone(),
            online: Arc::new(AtomicBool::new(true)),
            room_turn_reply_override: None,
        });
        runtime_a.attach_peer_pool(Arc::new(LoopbackPeerPool {
            peers: vec![peer_b_client],
        }));

        // 1. Send direct peer message from A -> B (RelayOnly -> AwaitingOwnerReply).
        let sent = bots_a
            .send_peer_direct_message(vibex_core::SendPeerDirectChatRequest {
                instance_id: "peer-dev".to_string(),
                remote_bot_id: bot_b.id.clone(),
                remote_bot_name: bot_b.name.clone(),
                text: "你最近在干什么？".to_string(),
            })
            .await
            .expect("send peer direct message");
        assert_eq!(sent.phase, PeerCollaborationPhase::AwaitingOwnerReply);
        assert!(sent.reply_text.is_none());

        // Pump must NOT consider itself idle while an active direct peer chat message awaits reply.
        assert!(
            !runtime_a.peer_pool().try_exit_pump_if_idle("peer-dev"),
            "pump must stay active while direct peer chat message is non-terminal"
        );

        // 2. Owner on B replies via NeedsYou (`resolve_peer_inbound_collaboration`),
        //    without B holding any reverse peer pool connection back to A.
        let inbound_list = bots_b
            .list_peer_inbound_collaborations(&bot_b.id, false)
            .expect("list inbound on B");
        assert_eq!(inbound_list.len(), 1);
        bots_b
            .resolve_peer_inbound_collaboration(
                &inbound_list[0].id,
                vibex_core::ResolvePeerInboundAction::SendReply {
                    text: "我正在修 Bot 互联的回复同步问题。".to_string(),
                },
            )
            .await
            .expect("resolve inbound reply on B");

        // 3. Reconcile on A pulls the completed reply via GetPeerCollaborationStatus.
        let reconciled = runtime_a
            .peer_pool()
            .reconcile_instance("peer-dev")
            .await
            .expect("reconcile peer-dev");
        assert!(reconciled >= 1);

        let thread = bots_a
            .list_peer_direct_messages("peer-dev", &bot_b.id)
            .expect("list direct thread on A");
        assert_eq!(thread.len(), 1);
        assert_eq!(thread[0].phase, PeerCollaborationPhase::Completed);
        assert_eq!(
            thread[0].reply_text.as_deref(),
            Some("我正在修 Bot 互联的回复同步问题。")
        );

        // Once settled, pump can cleanly exit as idle.
        assert!(runtime_a.peer_pool().try_exit_pump_if_idle("peer-dev"));
    }

    #[test]
    fn list_peers_uses_live_transport_kind_when_online_and_preserves_db_when_offline() {
        struct StaticPeerPool {
            summary: Mutex<PeerInstanceSummary>,
        }

        impl PeerRuntimePool for StaticPeerPool {
            fn list_peers(&self) -> Vec<PeerInstanceSummary> {
                vec![self.summary.lock().unwrap().clone()]
            }

            fn get_peer(&self, _instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
                None
            }

            fn is_peer_online(&self, instance_id: &str) -> bool {
                let summary = self.summary.lock().unwrap();
                summary.instance_id == instance_id && summary.online
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("vibex.db");
        let mut conn = open_database(&db_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        PeerInstanceRepository::upsert(
            &conn,
            &UpsertPeerInstanceRequest {
                instance_id: "peer-lan".to_string(),
                server_id: "srv-lan".to_string(),
                display_name: "LAN Peer".to_string(),
                transport_kind: PeerTransportKind::Relay,
                endpoint_json: serde_json::json!({}),
                credential_ref: "dev-1".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            },
        )
        .unwrap();
        drop(conn);

        let handle = PeerPoolHandle::new(db_path);
        let live_pool = Arc::new(StaticPeerPool {
            summary: Mutex::new(PeerInstanceSummary {
                instance_id: "peer-lan".to_string(),
                server_id: "srv-lan".to_string(),
                display_name: "LAN Peer".to_string(),
                transport_kind: PeerTransportKind::Direct,
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                online: true,
                capabilities: Vec::new(),
                last_seen_at_ms: Some(1_000),
            }),
        });
        handle.attach_pool(live_pool.clone());

        let peers_online = handle.list_peers();
        assert_eq!(peers_online.len(), 1);
        assert!(peers_online[0].online);
        assert_eq!(peers_online[0].transport_kind, PeerTransportKind::Direct);

        live_pool.summary.lock().unwrap().online = false;
        let peers_offline = handle.list_peers();
        assert_eq!(peers_offline.len(), 1);
        assert!(!peers_offline[0].online);
        assert_eq!(peers_offline[0].transport_kind, PeerTransportKind::Relay);
    }

    #[test]
    fn extract_latest_assistant_reply_preserves_long_markdown_without_400_char_truncation() {
        let sid = VibexSessionId::new();
        let long_reply = format!(
            "Hi! 我最近主要在跟进 `vibex` 仓库的专项修复和 PR。\n\n**正在推进**\n{}\n- **PR #146**: Bot 互联回复渲染与完整性修复",
            (1..=12)
                .map(|i| format!(
                    "- **任务 #{i}**: 完整保留 Markdown 列表、行内代码 `crate_{i}` 与详细进度说明，不应在 400 字处被截断。"
                ))
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert!(
            long_reply.chars().count() > 600,
            "fixture must exceed the old 400-char preview cap"
        );
        let items = vec![
            mock_agent_item(sid.clone(), 1, "Intermediate note".into(), false, 100),
            mock_agent_item(sid.clone(), 2, long_reply.clone(), true, 200),
            mock_agent_item(
                sid.clone(),
                3,
                "Trailing non-final draft".into(),
                false,
                300,
            ),
        ];

        let extracted = extract_latest_assistant_reply(&items).expect("full reply");
        assert_eq!(extracted, long_reply);

        // Falls back to the latest non-empty AgentMessage when no item sets `is_final`.
        let non_final_only = vec![
            mock_agent_item(sid.clone(), 1, "First".into(), false, 100),
            mock_agent_item(sid.clone(), 2, long_reply.clone(), false, 200),
        ];
        assert_eq!(
            extract_latest_assistant_reply(&non_final_only).as_deref(),
            Some(long_reply.as_str())
        );

        // Still caps absurdly oversized payloads cleanly on a UTF-8 char boundary.
        let huge = "中".repeat(vibex_bot::PEER_REPLY_MAX_BYTES / 2);
        let huge_items = vec![mock_agent_item(sid, 1, huge, true, 400)];
        let capped = extract_latest_assistant_reply(&huge_items).expect("capped reply");
        assert!(capped.ends_with('…'));
        assert!(capped.len() <= vibex_bot::PEER_REPLY_MAX_BYTES + '…'.len_utf8());
    }
}
