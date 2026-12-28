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

    fn is_relay_route(&self) -> Option<bool> {
        self.is_online()
            .then(|| self.backend.transport().is_relay_route())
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
type ReciprocalPeerClaimCallback = Arc<
    dyn Fn(
            String,
            Option<String>,
            BotPeerLinkPreset,
        ) -> PeerFuture<'static, vibex_core::PeerInstanceRecord>
        + Send
        + Sync,
>;

/// Thread-safe projection of desktop's [`crate::runtime_pool::RuntimeConnectionPool`]
/// implementing [`PeerRuntimePool`] for the local [`vibex_desktop_runtime::DesktopRuntime`].
#[derive(Default)]
pub struct DesktopPeerPool {
    slots: RwLock<BTreeMap<String, DesktopPeerSlot>>,
    on_peer_online: RwLock<Option<PeerOnlineCallback>>,
    on_reciprocal_peer_claim: RwLock<Option<ReciprocalPeerClaimCallback>>,
}

impl DesktopPeerPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_on_peer_online(&self, callback: PeerOnlineCallback) {
        let mut guard = self
            .on_peer_online
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(callback);
    }

    pub fn set_on_reciprocal_peer_claim(&self, callback: ReciprocalPeerClaimCallback) {
        let mut guard = self
            .on_reciprocal_peer_claim
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(callback);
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
            .backend
            .transport()
            .server_info()
            .map(|info| info.server_display_name)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| {
                client
                    .credential
                    .display_name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
            })
            .unwrap_or_else(|| runtime_id.to_string());
        let server_id = client.credential.expected_server_id.clone();
        let peer_client: Arc<dyn PeerRuntimeClient> = Arc::new(WebRemotePeerClient::new(
            instance_id.clone(),
            display_name.clone(),
            Arc::clone(&client.backend),
        ));
        {
            let mut guard = self
                .slots
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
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
        let callback = self
            .on_peer_online
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = callback {
            cb(&instance_id);
        }
    }

    pub fn mark_offline(&self, runtime_id: &str, kind: RemoteRuntimeKind) {
        let instance_id = Self::normalize_slot_id(runtime_id);
        let mut guard = self
            .slots
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get_mut(&instance_id) {
            slot.online = false;
            slot.client = None;
            slot.transport_kind = Self::transport_for(kind, None);
        }
    }

    pub fn remove(&self, runtime_id: &str) {
        let instance_id = Self::normalize_slot_id(runtime_id);
        let mut guard = self
            .slots
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(&instance_id);
    }

    pub fn clear(&self) {
        let mut guard = self
            .slots
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clear();
    }
}

impl PeerRuntimePool for DesktopPeerPool {
    fn list_peers(&self) -> Vec<PeerInstanceSummary> {
        let guard = self
            .slots
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
                let transport_kind = match (
                    slot.transport_kind,
                    online
                        .then(|| {
                            slot.client
                                .as_ref()
                                .and_then(|client| client.is_relay_route())
                        })
                        .flatten(),
                ) {
                    (PeerTransportKind::SshTunnel, _) => PeerTransportKind::SshTunnel,
                    (_, Some(true)) => PeerTransportKind::Relay,
                    (_, Some(false)) => PeerTransportKind::Direct,
                    (kind, None) => kind,
                };
                PeerInstanceSummary {
                    instance_id: slot.instance_id.clone(),
                    server_id: slot.server_id.clone(),
                    display_name: slot.display_name.clone(),
                    transport_kind,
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
        let guard = self
            .slots
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(&key).and_then(|slot| {
            if slot.online {
                slot.client.clone()
            } else {
                None
            }
        })
    }

    fn claim_reciprocal_peer_link(
        &self,
        pairing_link: String,
        sender_display_name: Option<String>,
        default_preset: BotPeerLinkPreset,
    ) -> PeerFuture<'_, vibex_core::PeerInstanceRecord> {
        let cb = self
            .on_reciprocal_peer_claim
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Box::pin(async move {
            let Some(cb) = cb else {
                return Err(VibexError::capability(
                    "reciprocal_peer_link_unsupported",
                    "desktop peer pool reciprocal handler is not attached",
                ));
            };
            cb(pairing_link, sender_display_name, default_preset).await
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use vibex_core::{DeviceId, RemoteAuthProof, RemoteServerKind};
    use vibex_remote_client::{
        AutoRemoteTransport, AutoRemoteTransportConfig, DirectCandidate, RemoteClientConfig,
        RemoteCredentialRecord,
    };

    use super::*;
    use crate::remote_client::DesktopRemoteCredential;

    struct StubPeerClient {
        instance_id: String,
        display_name: String,
    }

    impl PeerRuntimeClient for StubPeerClient {
        fn instance_id(&self) -> &str {
            &self.instance_id
        }

        fn display_name(&self) -> String {
            self.display_name.clone()
        }

        fn is_online(&self) -> bool {
            true
        }

        fn capabilities(&self) -> Vec<String> {
            vec!["bot".to_string()]
        }

        fn list_workspaces(&self) -> PeerFuture<'_, Vec<PeerWorkspaceSummary>> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn list_runtime_options(&self) -> PeerFuture<'_, SessionRuntimeOptionCatalog> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn list_sessions(&self, _include_archived: bool) -> PeerFuture<'_, Vec<AgentSession>> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn create_session(
            &self,
            _request: CreateAgentSessionRequest,
        ) -> PeerFuture<'_, AgentSession> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn open_session(&self, _session_id: VibexSessionId) -> PeerFuture<'_, AgentSession> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn send_message(
            &self,
            _request: SendAgentMessageRequest,
            _idempotency_key: Option<String>,
        ) -> PeerFuture<'_, Vec<TimelineItem>> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn native_steering_supported(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn steer_message(
            &self,
            _request: SteerAgentMessageRequest,
            _idempotency_key: Option<String>,
        ) -> PeerFuture<'_, SteerAgentMessageResult> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn fetch_timeline(&self, _request: FetchTimelineRequest) -> PeerFuture<'_, TimelinePage> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn interrupt(&self, _session_id: VibexSessionId) -> PeerFuture<'_, bool> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn resolve_permission(
            &self,
            _request: ResolvePermissionRequest,
        ) -> PeerFuture<'_, TimelineItem> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn subscribe_events(&self) -> PeerFuture<'_, Box<dyn PeerEventSubscription>> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn subscribe_bot_events(&self) -> PeerFuture<'_, Box<dyn PeerBotEventSubscription>> {
            unimplemented!("unused in pool poison recovery test")
        }

        fn execute_bot_action(
            &self,
            _action: vibex_core::RemoteBotAction,
        ) -> PeerFuture<'_, serde_json::Value> {
            unimplemented!("unused in pool poison recovery test")
        }
    }

    fn test_desktop_remote_client(runtime_id: &str) -> DesktopRemoteClient {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "test-peer-token".to_string(),
        };
        let url = "https://peer.example.test:8791".to_string();
        let config = RemoteClientConfig::new(url.clone(), auth.clone());
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote: config,
            direct_candidates: vec![DirectCandidate {
                url: url.clone(),
                label: runtime_id.to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: None,
        })
        .expect("transport");
        let backend = Arc::new(WebRemoteBackend::from_auto(transport));
        let credential = DesktopRemoteCredential {
            schema_version: "1".to_string(),
            record: RemoteCredentialRecord {
                server_url: url,
                auth,
                device_identity_public_key: String::new(),
                server_identity_public_key: None,
            },
            identity_private_key: String::new(),
            expected_server_id: "srv-peer-2".to_string(),
            allow_insecure_local_dev: false,
            display_name: Some("Peer Two".to_string()),
            server_kind: RemoteServerKind::Unknown,
            pinned_tls_certificate_der: None,
            relay: None,
        };
        DesktopRemoteClient {
            runtime_id: runtime_id.to_string(),
            credential,
            backend,
        }
    }

    #[test]
    fn desktop_peer_pool_recovers_from_poisoned_slots_and_callback_locks() {
        let pool = Arc::new(DesktopPeerPool::new());
        {
            let mut guard = pool.slots.write().unwrap();
            guard.insert(
                "peer-one".to_string(),
                DesktopPeerSlot {
                    instance_id: "peer-one".to_string(),
                    server_id: "srv-peer-1".to_string(),
                    display_name: "Peer One".to_string(),
                    transport_kind: PeerTransportKind::Direct,
                    trust_tier: PeerTrustTier::SameOwner,
                    default_peer_link_preset: BotPeerLinkPreset::ReviewBeforeSend,
                    confirm_before_autonomous_ask: true,
                    online: true,
                    last_seen_at_ms: Some(1234),
                    client: Some(Arc::new(StubPeerClient {
                        instance_id: "peer-one".to_string(),
                        display_name: "Peer One".to_string(),
                    })),
                },
            );
        }

        // Poison both `slots` and `on_peer_online` locks via panicking threads.
        let pool_for_slots = Arc::clone(&pool);
        let _ = std::thread::spawn(move || {
            let _guard = pool_for_slots.slots.write().unwrap();
            panic!("intentional slots RwLock poison");
        })
        .join();
        assert!(pool.slots.read().is_err());

        let pool_for_cb = Arc::clone(&pool);
        let _ = std::thread::spawn(move || {
            let _guard = pool_for_cb.on_peer_online.write().unwrap();
            panic!("intentional on_peer_online RwLock poison");
        })
        .join();
        assert!(pool.on_peer_online.read().is_err());

        // Read paths recover cleanly.
        let peers = pool.list_peers();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].instance_id, "peer-one");
        assert!(peers[0].online);
        assert!(pool.get_peer("peer-one").is_some());

        // Callback registration + `mark_online` recover both locks and fire callback.
        let notified = Arc::new(Mutex::new(Vec::<String>::new()));
        let notified_clone = Arc::clone(&notified);
        pool.set_on_peer_online(Arc::new(move |peer_id| {
            notified_clone.lock().unwrap().push(peer_id.to_string());
        }));
        let client = test_desktop_remote_client("peer-two");
        pool.mark_online(
            "peer-two",
            RemoteRuntimeKind::Ssh,
            RuntimeRouteBadge::Ssh,
            &client,
            5678,
        );
        assert_eq!(notified.lock().unwrap().as_slice(), ["peer-two"]);
        assert_eq!(pool.list_peers().len(), 2);
        assert!(pool.get_peer("peer-two").is_some());

        // Offline, remove, and clear recover cleanly.
        pool.mark_offline("peer-one", RemoteRuntimeKind::DirectOrRelay);
        assert!(pool.get_peer("peer-one").is_none());
        pool.remove("peer-one");
        assert_eq!(pool.list_peers().len(), 1);
        pool.clear();
        assert!(pool.list_peers().is_empty());
    }
}
