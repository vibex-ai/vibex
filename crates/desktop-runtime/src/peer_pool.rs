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
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;
use vibex_core::{
    AgentSession, AgentSessionState, BotEvent, BotRemoteApprovalKind, BotRemoteApprovalStatus,
    BotRemoteDelegationKind, BotRemoteDelegationRecord, BotRemoteDelegationStatus,
    CreateAgentSessionRequest, DiscoverablePeerBotSummary, FetchTimelineRequest,
    PeerCollaborationStatusResponse, PeerInstanceSummary, PeerWorkspaceSummary, PermissionRequest,
    PermissionRequestStatus, REMOTE_CAPABILITY_BOT_EVENTS_V1, RemoteBotAction, RequestId,
    ResolvePermissionRequest, SendAgentMessageRequest, SessionRuntimeOptionCatalog,
    SteerAgentMessageRequest, SteerAgentMessageResult, TimelineItem, TimelinePage, TimelinePayload,
    VibexError, VibexResult, VibexSessionId, normalize_peer_instance_id,
};
use vibex_db::{
    BotRemoteApprovalRepository, BotRemoteDelegationRepository, PeerInstanceRepository,
    open_database,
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
    db_path: PathBuf,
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

#[derive(Debug, Default)]
struct RemoteIdleSuppressionState {
    in_flight: usize,
    verify_next_idle: bool,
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
        let mut guard = self.suppressed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(&self.key) {
            entry.in_flight = entry.in_flight.saturating_sub(1);
            if self.verify_after_drop {
                entry.verify_next_idle = true;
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
            db_path,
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
        let mut guard = self
            .suppressed_idle_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.entry(key.clone()).or_default().in_flight += 1;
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
        if let Ok(mut guard) = self.pool.write() {
            *guard = pool;
        }
        self.ensure_pumps_for_active_delegations();
    }

    pub fn attach_callbacks(&self, callbacks: PeerPumpCallbacks) {
        if let Ok(mut guard) = self.callbacks.write() {
            *guard = Some(callbacks);
        }
    }

    fn current_pool(&self) -> Arc<dyn PeerRuntimePool> {
        self.pool
            .read()
            .map(|guard| Arc::clone(&guard))
            .unwrap_or_else(|_| Arc::new(NoopPeerRuntimePool))
    }

    fn current_callbacks(&self) -> Option<PeerPumpCallbacks> {
        self.callbacks.read().ok().and_then(|guard| guard.clone())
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

        if let Ok(conn) = open_database(&self.db_path)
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
                    if existing.display_name.trim().is_empty() {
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
        if let Ok(conn) = open_database(&self.db_path)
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
        let Ok(mut pumps) = self.pumps.lock() else {
            return;
        };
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

    /// Scans `bot_remote_delegations` for any non-terminal delegations and
    /// ensures a pump is running for each referenced peer instance.
    pub fn ensure_pumps_for_active_delegations(&self) {
        let Ok(conn) = open_database(&self.db_path) else {
            return;
        };
        let Ok(records) = BotRemoteDelegationRepository::list(&conn, None, false) else {
            return;
        };
        let mut seen = HashSet::new();
        for record in records {
            if seen.insert(record.instance_id.clone()) {
                self.ensure_pump(&record.instance_id);
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut pumps) = self.pumps.lock() {
            for (_, task) in pumps.drain() {
                task.abort();
            }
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
            &self.db_path,
            &normalized,
            client.as_ref(),
            self.current_callbacks().as_ref(),
            &self.progress_notify,
            &self.suppressed_idle_sessions,
        )
        .await
    }

    async fn run_peer_event_pump(self, instance_id: String) {
        let mut backoff = Duration::from_secs(1);
        loop {
            // Stop the pump cleanly if no active delegations remain for this peer.
            let has_active = open_database(&self.db_path)
                .ok()
                .and_then(|conn| {
                    BotRemoteDelegationRepository::list_active_for_instance(&conn, &instance_id)
                        .ok()
                })
                .is_some_and(|rows| !rows.is_empty());
            if !has_active {
                break;
            }

            let Some(client) = self.get_peer(&instance_id) else {
                mark_instance_disconnected(&self.db_path, &instance_id, &self.progress_notify);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            };

            if !client.is_online() {
                mark_instance_disconnected(&self.db_path, &instance_id, &self.progress_notify);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            }

            // Reconcile immediately on (re)connect before subscribing so any
            // state changes or approval cards missed while offline are caught up.
            let _ = reconcile_peer_delegations(
                &self.db_path,
                &instance_id,
                client.as_ref(),
                self.current_callbacks().as_ref(),
                &self.progress_notify,
                &self.suppressed_idle_sessions,
            )
            .await;

            let mut subscription = match client.subscribe_events().await {
                Ok(sub) => {
                    backoff = Duration::from_secs(1);
                    sub
                }
                Err(error) => {
                    tracing::debug!(
                        target: "vibex_bot_peer",
                        instance_id = %instance_id,
                        error = %error,
                        "peer event subscription failed; retrying"
                    );
                    mark_instance_disconnected(&self.db_path, &instance_id, &self.progress_notify);
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                    continue;
                }
            };

            let peer_caps = client.capabilities();
            let lacks_bot_events = !peer_caps.is_empty()
                && !peer_caps
                    .iter()
                    .any(|cap| cap == REMOTE_CAPABILITY_BOT_EVENTS_V1);
            let mut poll_interval = tokio::time::interval(Duration::from_secs(5));
            poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Consume the immediate first tick since we just reconciled above.
            poll_interval.tick().await;

            loop {
                tokio::select! {
                    next_evt = subscription.next() => {
                        match next_evt {
                            Ok(Some(event)) => {
                                let reconnect = matches!(event, PeerLiveEvent::Reconnected);
                                handle_peer_live_event(
                                    &self.db_path,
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
                                        &self.db_path,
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
                                    &self.db_path,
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
                                    &self.db_path,
                                    &instance_id,
                                    &self.progress_notify,
                                );
                                break;
                            }
                        }
                    }
                    _ = poll_interval.tick() => {
                        let active_rows = open_database(&self.db_path)
                            .ok()
                            .and_then(|conn| {
                                BotRemoteDelegationRepository::list_active_for_instance(
                                    &conn,
                                    &instance_id,
                                )
                                .ok()
                            })
                            .unwrap_or_default();
                        if active_rows.is_empty() {
                            return;
                        }
                        let has_peer_collab = active_rows
                            .iter()
                            .any(|row| row.delegation_kind.is_peer_collaboration());
                        if lacks_bot_events || has_peer_collab {
                            let _ = reconcile_peer_delegations(
                                &self.db_path,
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
                let still_active = open_database(&self.db_path)
                    .ok()
                    .and_then(|conn| {
                        BotRemoteDelegationRepository::list_active_for_instance(&conn, &instance_id)
                            .ok()
                    })
                    .is_some_and(|rows| !rows.is_empty());
                if !still_active {
                    return;
                }
            }

            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(10));
        }
    }
}

fn mark_instance_disconnected(db_path: &Path, instance_id: &str, progress_notify: &Notify) {
    if let Ok(conn) = open_database(db_path)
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
    db_path: &Path,
    instance_id: &str,
    client: &dyn PeerRuntimeClient,
    event: PeerLiveEvent,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
    suppressed_idle_sessions: &Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>,
) {
    match event {
        PeerLiveEvent::Disconnected { .. } => {
            mark_instance_disconnected(db_path, instance_id, progress_notify);
        }
        PeerLiveEvent::Reconnected => {
            progress_notify.notify_waiters();
        }
        PeerLiveEvent::PermissionRequested {
            session_id,
            request,
        } => {
            record_remote_permission_request(
                db_path,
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
                db_path,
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
                        db_path,
                        instance_id,
                        &session_id,
                        req,
                        callbacks,
                        progress_notify,
                    );
                }
                TimelinePayload::PermissionResolution(res) => {
                    record_remote_permission_resolved(
                        db_path,
                        instance_id,
                        &session_id,
                        res.request_id.as_str(),
                        callbacks,
                        progress_notify,
                    );
                }
                _ => {}
            }
            if let Ok(conn) = open_database(db_path)
                && let Ok(Some(delegation)) = BotRemoteDelegationRepository::get_by_remote_session(
                    &conn,
                    instance_id,
                    &session_id,
                )
            {
                let summary = match &item.payload {
                    TimelinePayload::AgentMessage(msg) if !msg.text.trim().is_empty() => {
                        let trimmed = msg.text.trim();
                        let mut preview: String = trimmed.chars().take(400).collect();
                        if trimmed.chars().count() > 400 {
                            preview.push('…');
                        }
                        Some(preview)
                    }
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
                db_path,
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
    db_path: &Path,
    instance_id: &str,
    session_id: &VibexSessionId,
    request: &PermissionRequest,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
) {
    let Ok(conn) = open_database(db_path) else {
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
    db_path: &Path,
    instance_id: &str,
    session_id: &VibexSessionId,
    remote_request_id: &str,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
) {
    let Ok(conn) = open_database(db_path) else {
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
    db_path: &Path,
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
            .ok()
            .and_then(|map| map.get(&key).map(|e| (e.in_flight, e.verify_next_idle)))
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
            if let Ok(mut map) = suppressed_idle_sessions.lock()
                && let Some(entry) = map.get_mut(&key)
            {
                entry.verify_next_idle = false;
                if entry.in_flight == 0 {
                    map.remove(&key);
                }
            }
        }
    } else if state == AgentSessionState::Error
        && let Ok(mut map) = suppressed_idle_sessions.lock()
        && let Some(entry) = map.get_mut(&key)
    {
        entry.verify_next_idle = false;
        if entry.in_flight == 0 {
            map.remove(&key);
        }
    }
    let delegation = match open_database(db_path).and_then(|conn| {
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
        if let Some(summary) = extract_latest_assistant_summary(&page.items) {
            latest_summary = Some(summary);
        }
        if next_status == BotRemoteDelegationStatus::BlockedApproval {
            pending_perms = extract_pending_permissions_from_timeline(&page.items);
        }
    }

    for req in &pending_perms {
        record_remote_permission_request(
            db_path,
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

    let updated = match open_database(db_path).and_then(|conn| {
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

async fn reconcile_peer_delegations(
    db_path: &Path,
    instance_id: &str,
    client: &dyn PeerRuntimeClient,
    callbacks: Option<&PeerPumpCallbacks>,
    progress_notify: &Notify,
    suppressed_idle_sessions: &Mutex<HashMap<(String, VibexSessionId), RemoteIdleSuppressionState>>,
) -> VibexResult<usize> {
    let delegations = {
        let conn = open_database(db_path)?;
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
            let next_summary = resp.summary.as_deref().or(delegation.summary.as_deref());
            let last_error = if resp.status == BotRemoteDelegationStatus::Failed {
                resp.summary
                    .as_deref()
                    .or(delegation.last_error.as_deref())
                    .or(Some("remote peer collaboration failed"))
            } else {
                None
            };
            if let Ok(conn) = open_database(db_path)
                && let Ok(updated) = BotRemoteDelegationRepository::update_state(
                    &conn,
                    &delegation.id,
                    resp.status,
                    None,
                    next_summary,
                    last_error,
                )
            {
                reconciled += 1;
                if updated.status.is_terminal()
                    && !delegation.status.is_terminal()
                    && let Some(cb) = callbacks
                {
                    (cb.wake_parent_on_terminal)(updated);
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
            let summary = extract_latest_assistant_summary(&page.items);
            if let Ok(conn) = open_database(db_path) {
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
                    db_path,
                    instance_id,
                    &remote_sid,
                    &req,
                    callbacks,
                    progress_notify,
                );
            }
        }

        apply_remote_session_state(
            db_path,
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
            let mut conn = open_database(&runtime.peer_pool().db_path).expect("open runtime db");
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
                &runtime.peer_pool().db_path,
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
                &runtime.peer_pool().db_path,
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
            Box::pin(async {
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
                    })
                    .map_err(|err| {
                        VibexError::new(
                            vibex_core::ErrorCategory::Remote,
                            "loopback_encode_failed",
                            err.to_string(),
                        )
                    });
                }
                bots.execute_remote_action(action, sender_label).await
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

        // 6. Async callback delivers result back onto Alpha's callback session timeline.
        let callback_ref = bot_a
            .home_session_id
            .as_ref()
            .map(|sid| vibex_core::VibexUseRef::session(sid).to_string());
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
}
