//! Adapter bridging `apps/desktop`'s [`RuntimeConnectionPool`] and
//! [`WebRemoteBackend`] into `vibex-desktop-runtime`'s [`PeerRuntimePool`] /
//! [`PeerRuntimeClient`] traits for cross-instance Bot worker orchestration.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use vibex_backend::{
    AgentBackend, BackendError, BackendErrorKind, BackendEvent, BackendEventSubscription,
    BotBackend, BotEventSubscription, MutationRequest, WorkspaceBackend,
};
use vibex_core::{
    AgentSession, BotEvent, BotPeerLinkPreset, CreateAgentSessionRequest, ErrorCategory,
    FetchTimelineRequest, PeerInstanceSummary, PeerTransportKind, PeerTrustTier,
    PeerWorkspaceSummary, ResolvePermissionRequest, SendAgentMessageRequest,
    SessionRuntimeOptionCatalog, SteerAgentMessageRequest, SteerAgentMessageResult, TimelineItem,
    TimelinePage, VibexError, VibexSessionId, normalize_peer_instance_id,
};
use vibex_desktop_runtime::{
    PeerBotEventSubscription, PeerEventSubscription, PeerFuture, PeerLiveEvent, PeerRuntimeClient,
    PeerRuntimePool,
};
use vibex_remote_client::{RemoteConnectionState, WebRemoteBackend};

use crate::runtime_pool::{DesktopRemoteClient, RemoteRuntimeKind, RuntimeRouteBadge};

fn backend_error_to_vibex(error: BackendError) -> VibexError {
    let category = match error.kind {
        BackendErrorKind::Unsupported => ErrorCategory::Capability,
        BackendErrorKind::Permission => ErrorCategory::Permission,
        BackendErrorKind::Conflict => ErrorCategory::Conflict,
        BackendErrorKind::Offline | BackendErrorKind::Loading => ErrorCategory::Remote,
        BackendErrorKind::Failed => ErrorCategory::Process,
    };
    let mut mapped = VibexError::new(category, error.code, error.message);
    if let Some(hint) = error.recovery_hint {
        mapped.recovery_hint = Some(hint);
    }
    mapped.correlation_id = error.correlation_id;
    mapped.diagnostics = error.diagnostics;
    mapped
}

/// [`PeerRuntimeClient`] backed by an already-connected desktop [`WebRemoteBackend`].
pub struct WebRemotePeerClient {
    instance_id: String,
    display_name: String,
    backend: Arc<WebRemoteBackend>,
}

impl WebRemotePeerClient {
    pub fn new(instance_id: String, display_name: String, backend: Arc<WebRemoteBackend>) -> Self {
        Self {
            instance_id,
            display_name,
            backend,
        }
    }
}

struct WebRemotePeerEventSubscription {
    inner: Box<dyn BackendEventSubscription>,
}

impl PeerEventSubscription for WebRemotePeerEventSubscription {
    fn next(&mut self) -> PeerFuture<'_, Option<PeerLiveEvent>> {
        Box::pin(async move {
            loop {
                match self.inner.next().await.map_err(backend_error_to_vibex)? {
                    None => return Ok(None),
                    Some(BackendEvent::Disconnected) => {
                        return Ok(Some(PeerLiveEvent::Disconnected { reason: None }));
                    }
                    Some(BackendEvent::SessionUpdated(session)) => {
                        return Ok(Some(PeerLiveEvent::SessionStateChanged {
                            session_id: session.id,
                            state: session.state,
                        }));
                    }
                    Some(BackendEvent::Timeline(live)) => {
                        return Ok(Some(PeerLiveEvent::TimelineItem {
                            session_id: live.session_id,
                            sequence: live.sequence,
                            item: Box::new(live.item),
                        }));
                    }
                    Some(_) => continue,
                }
            }
        })
    }
}

struct WebRemotePeerBotEventSubscription {
    inner: Box<dyn BotEventSubscription>,
}

impl PeerBotEventSubscription for WebRemotePeerBotEventSubscription {
    fn next(&mut self) -> PeerFuture<'_, Option<BotEvent>> {
        Box::pin(async move { self.inner.next().await.map_err(backend_error_to_vibex) })
    }
}

impl PeerRuntimeClient for WebRemotePeerClient {
    fn instance_id(&self) -> &str {
        &self.instance_id
    }

    fn display_name(&self) -> String {
        self.display_name.clone()
    }

    fn is_online(&self) -> bool {
        matches!(
            self.backend.connection_state().state,
            RemoteConnectionState::Online
                | RemoteConnectionState::Degraded
                | RemoteConnectionState::Syncing
        )
    }

    fn capabilities(&self) -> Vec<String> {
        self.backend.server_capabilities()
    }

    fn list_workspaces(&self) -> PeerFuture<'_, Vec<PeerWorkspaceSummary>> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            let workspaces = WorkspaceBackend::list_workspaces(backend.as_ref())
                .await
                .map_err(backend_error_to_vibex)?;
            Ok(workspaces
                .into_iter()
                .map(|ws| {
                    let workspace_name = std::path::Path::new(&ws.workspace.root_path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&ws.project.name)
                        .to_string();
                    PeerWorkspaceSummary {
                        project_id: ws.project.id,
                        project_name: ws.project.name,
                        workspace_id: ws.workspace.id,
                        workspace_name,
                        root_path: ws.workspace.root_path,
                        branch: ws.git_branch,
                    }
                })
                .collect())
        })
    }

    fn list_runtime_options(&self) -> PeerFuture<'_, SessionRuntimeOptionCatalog> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::list_runtime_options(backend.as_ref())
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn list_sessions(&self, include_archived: bool) -> PeerFuture<'_, Vec<AgentSession>> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::list_sessions(backend.as_ref(), include_archived)
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn create_session(&self, request: CreateAgentSessionRequest) -> PeerFuture<'_, AgentSession> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::create_session(backend.as_ref(), MutationRequest::new(request))
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn open_session(&self, session_id: VibexSessionId) -> PeerFuture<'_, AgentSession> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::open_session(backend.as_ref(), session_id)
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn send_message(
        &self,
        request: SendAgentMessageRequest,
        idempotency_key: Option<String>,
    ) -> PeerFuture<'_, Vec<TimelineItem>> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            let mut mutation = MutationRequest::new(request);
            if let Some(key) = idempotency_key {
                mutation = mutation.with_idempotency_key(key);
            }
            AgentBackend::send_message(backend.as_ref(), mutation)
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn native_steering_supported(&self, session_id: VibexSessionId) -> PeerFuture<'_, bool> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::native_steering_supported(backend.as_ref(), session_id)
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn steer_message(
        &self,
        request: SteerAgentMessageRequest,
        idempotency_key: Option<String>,
    ) -> PeerFuture<'_, SteerAgentMessageResult> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            let mut mutation = MutationRequest::new(request);
            if let Some(key) = idempotency_key {
                mutation = mutation.with_idempotency_key(key);
            }
            AgentBackend::steer_message(backend.as_ref(), mutation)
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn fetch_timeline(&self, request: FetchTimelineRequest) -> PeerFuture<'_, TimelinePage> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::fetch_timeline(backend.as_ref(), request)
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn interrupt(&self, session_id: VibexSessionId) -> PeerFuture<'_, bool> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::interrupt(backend.as_ref(), MutationRequest::new(session_id))
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn resolve_permission(
        &self,
        request: ResolvePermissionRequest,
    ) -> PeerFuture<'_, TimelineItem> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            AgentBackend::resolve_permission(backend.as_ref(), MutationRequest::new(request))
                .await
                .map_err(backend_error_to_vibex)
        })
    }

    fn subscribe_events(&self) -> PeerFuture<'_, Box<dyn PeerEventSubscription>> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            let inner =
                AgentBackend::subscribe(backend.as_ref()).map_err(backend_error_to_vibex)?;
            Ok(Box::new(WebRemotePeerEventSubscription { inner })
                as Box<dyn PeerEventSubscription>)
        })
    }

    fn subscribe_bot_events(&self) -> PeerFuture<'_, Box<dyn PeerBotEventSubscription>> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            let inner = BotBackend::subscribe_bot_events(backend.as_ref())
                .map_err(backend_error_to_vibex)?;
            Ok(Box::new(WebRemotePeerBotEventSubscription { inner })
                as Box<dyn PeerBotEventSubscription>)
        })
    }

    fn execute_bot_action(
        &self,
        action: vibex_core::RemoteBotAction,
    ) -> PeerFuture<'_, serde_json::Value> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            backend
                .execute_bot_action_raw(action)
                .await
                .map_err(backend_error_to_vibex)
        })
    }
}

#[derive(Clone)]
struct DesktopPeerSlot {
    instance_id: String,
    server_id: String,
    display_name: String,
    transport_kind: PeerTransportKind,
    trust_tier: PeerTrustTier,
    default_peer_link_preset: BotPeerLinkPreset,
    confirm_before_autonomous_ask: bool,
    online: bool,
    last_seen_at_ms: Option<i64>,
    client: Option<Arc<dyn PeerRuntimeClient>>,
}

type PeerOnlineCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Thread-safe projection of desktop's [`crate::runtime_pool::RuntimeConnectionPool`]
/// implementing [`PeerRuntimePool`] for the local [`vibex_desktop_runtime::DesktopRuntime`].
#[derive(Default)]
pub struct DesktopPeerPool {
    slots: RwLock<BTreeMap<String, DesktopPeerSlot>>,
    on_peer_online: RwLock<Option<PeerOnlineCallback>>,
}

impl DesktopPeerPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_on_peer_online(&self, callback: PeerOnlineCallback) {
        if let Ok(mut guard) = self.on_peer_online.write() {
            *guard = Some(callback);
        }
    }

    fn normalize_slot_id(runtime_id: &str) -> String {
        normalize_peer_instance_id(runtime_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| runtime_id.trim().to_ascii_lowercase())
    }

    fn transport_for(
        kind: RemoteRuntimeKind,
        route: Option<RuntimeRouteBadge>,
    ) -> PeerTransportKind {
        match (kind, route) {
            (RemoteRuntimeKind::Ssh, _) | (_, Some(RuntimeRouteBadge::Ssh)) => {
                PeerTransportKind::SshTunnel
            }
            (RemoteRuntimeKind::Wsl, _) | (_, Some(RuntimeRouteBadge::Wsl)) => {
                PeerTransportKind::Direct
            }
            (_, Some(RuntimeRouteBadge::Relay)) => PeerTransportKind::Relay,
            _ => PeerTransportKind::Direct,
        }
    }

    pub fn mark_online(
        &self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        route: RuntimeRouteBadge,
        client: &DesktopRemoteClient,
        now_ms: i64,
    ) {
        self.mark_online_with_trust(
            runtime_id,
            kind,
            route,
            client,
            PeerTrustTier::SameOwner,
            BotPeerLinkPreset::ReviewBeforeSend,
            true,
            now_ms,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mark_online_with_trust(
        &self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        route: RuntimeRouteBadge,
        client: &DesktopRemoteClient,
        trust_tier: PeerTrustTier,
        default_peer_link_preset: BotPeerLinkPreset,
        confirm_before_autonomous_ask: bool,
        now_ms: i64,
    ) {
        let instance_id = Self::normalize_slot_id(runtime_id);
        let display_name = client
            .credential
            .display_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| runtime_id.to_string());
        let server_id = client.credential.expected_server_id.clone();
        let peer_client: Arc<dyn PeerRuntimeClient> = Arc::new(WebRemotePeerClient::new(
            instance_id.clone(),
            display_name.clone(),
            Arc::clone(&client.backend),
        ));
        if let Ok(mut guard) = self.slots.write() {
            let (effective_trust, effective_preset, effective_confirm) =
                match guard.get(&instance_id) {
                    Some(existing) if existing.trust_tier == PeerTrustTier::RestrictedPeer => (
                        existing.trust_tier,
                        existing.default_peer_link_preset,
                        existing.confirm_before_autonomous_ask,
                    ),
                    _ => (
                        trust_tier,
                        default_peer_link_preset,
                        confirm_before_autonomous_ask,
                    ),
                };
            guard.insert(
                instance_id.clone(),
                DesktopPeerSlot {
                    instance_id: instance_id.clone(),
                    server_id,
                    display_name,
                    transport_kind: Self::transport_for(kind, Some(route)),
                    trust_tier: effective_trust,
                    default_peer_link_preset: effective_preset,
                    confirm_before_autonomous_ask: effective_confirm,
                    online: true,
                    last_seen_at_ms: Some(now_ms),
                    client: Some(peer_client),
                },
            );
        }
        if let Ok(guard) = self.on_peer_online.read()
            && let Some(cb) = guard.as_ref()
        {
            cb(&instance_id);
        }
    }

    pub fn mark_offline(&self, runtime_id: &str, kind: RemoteRuntimeKind) {
        let instance_id = Self::normalize_slot_id(runtime_id);
        if let Ok(mut guard) = self.slots.write()
            && let Some(slot) = guard.get_mut(&instance_id)
        {
            slot.online = false;
            slot.client = None;
            slot.transport_kind = Self::transport_for(kind, None);
        }
    }

    pub fn remove(&self, runtime_id: &str) {
        let instance_id = Self::normalize_slot_id(runtime_id);
        if let Ok(mut guard) = self.slots.write() {
            guard.remove(&instance_id);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.slots.write() {
            guard.clear();
        }
    }
}

impl PeerRuntimePool for DesktopPeerPool {
    fn list_peers(&self) -> Vec<PeerInstanceSummary> {
        let Ok(guard) = self.slots.read() else {
            return Vec::new();
        };
        guard
            .values()
            .map(|slot| {
                let online = slot.online
                    && slot
                        .client
                        .as_ref()
                        .is_some_and(|client| client.is_online());
                let capabilities = slot
                    .client
                    .as_ref()
                    .map(|client| client.capabilities())
                    .unwrap_or_default();
                PeerInstanceSummary {
                    instance_id: slot.instance_id.clone(),
                    server_id: slot.server_id.clone(),
                    display_name: slot.display_name.clone(),
                    transport_kind: slot.transport_kind,
                    trust_tier: slot.trust_tier,
                    default_peer_link_preset: slot.default_peer_link_preset,
                    confirm_before_autonomous_ask: slot.confirm_before_autonomous_ask,
                    online,
                    capabilities,
                    last_seen_at_ms: slot.last_seen_at_ms,
                }
            })
            .collect()
    }

    fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
        let key = Self::normalize_slot_id(instance_id);
        let guard = self.slots.read().ok()?;
        guard.get(&key).and_then(|slot| {
            if slot.online {
                slot.client.clone()
            } else {
                None
            }
        })
    }
}
