//! Headless [`PeerRuntimePool`] implementation for `vibex-server`.
//!
//! Reads enabled `peer_instances` records from `vibex.db`, maintains live
//! [`WebRemoteBackend`] connections for peers that carry valid Direct/Relay
//! connection metadata, and exposes them to [`DesktopRuntime`] so headless Bots
//! can orchestrate workers across peer Vibex instances without a Desktop host.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vibex_backend::{
    AgentBackend, BackendError, BackendErrorKind, BackendEvent, BackendEventSubscription,
    BotBackend, BotEventSubscription, MutationRequest, WorkspaceBackend,
};
use vibex_core::{
    AgentSession, BotEvent, CreateAgentSessionRequest, ErrorCategory, FetchTimelineRequest,
    PeerInstanceRecord, PeerInstanceSummary, PeerWorkspaceSummary, RelayPeerId, RelayRoomId,
    RemoteAuthProof, RemoteClientType, ResolvePermissionRequest, SendAgentMessageRequest,
    SessionRuntimeOptionCatalog, SteerAgentMessageRequest, SteerAgentMessageResult, TimelineItem,
    TimelinePage, VibexError, VibexSessionId, normalize_peer_instance_id, unix_timestamp_ms,
};
use vibex_db::{DbConnectionPool, PeerInstanceRepository, RuntimeIdentityRepository};
use vibex_desktop_runtime::{
    PeerBotEventSubscription, PeerEventSubscription, PeerFuture, PeerLiveEvent, PeerPoolHandle,
    PeerRuntimeClient, PeerRuntimePool,
};
use vibex_remote_client::{
    AutoRemoteTransport, AutoRemoteTransportConfig, ClientDeviceIdentity, DirectCandidate,
    RelayClientConfig, RemoteClientConfig, RemoteConnectionState, WebRemoteBackend,
};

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

const PEER_CREDENTIAL_MAX_BYTES: u64 = 256 * 1024;
const PEER_RECONNECT_INITIAL: Duration = Duration::from_secs(2);
const PEER_RECONNECT_MAX: Duration = Duration::from_secs(60);
const PEER_LIVENESS_POLL_INTERVAL: Duration = Duration::from_secs(5);
const PEER_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const PEER_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(5);
const PEER_DISPLAY_NAME_MAX_CHARS: usize = 128;

/// Pairing offers (`create_pairing_offer_v2` / `claim_pairing_offer`) always
/// mint a `RemoteDeviceRole::Client` grant, which accepts `DesktopWeb` and
/// rejects `PeerRuntime` with `remote_device_role_mismatch`.
const RECIPROCAL_OFFER_CLIENT_TYPE: RemoteClientType = RemoteClientType::DesktopWeb;

/// Optional JSON schema stored inside `peer_instances.endpoint_json` (or in a
/// referenced credential file under `<home_dir>/peers/<credential_ref>.json`)
/// allowing a headless `vibex-server` to dial a peer over Remote v2.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeadlessPeerEndpointConfig {
    pub url: String,
    pub auth: RemoteAuthProof,
    #[serde(default)]
    pub client_type: Option<RemoteClientType>,
    #[serde(default)]
    pub identity_private_key: Option<String>,
    #[serde(default)]
    pub expected_server_id: Option<String>,
    #[serde(default)]
    pub expected_server_identity_public_key: Option<String>,
    #[serde(default)]
    pub pinned_tls_certificate_der: Option<String>,
    #[serde(default)]
    pub allow_insecure_local_dev: bool,
    #[serde(default)]
    pub relay: Option<HeadlessPeerRelayConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeadlessPeerRelayConfig {
    pub url: String,
    pub room_id: RelayRoomId,
    pub local_peer_id: RelayPeerId,
    pub pc_peer_id: RelayPeerId,
    pub pc_public_key: String,
}

impl HeadlessPeerEndpointConfig {
    fn from_record(home_dir: &Path, record: &PeerInstanceRecord) -> Option<Self> {
        let mut cfg = if let Ok(cfg) = serde_json::from_value::<Self>(record.endpoint_json.clone())
            && !cfg.url.trim().is_empty()
            && !cfg.auth.auth_token.trim().is_empty()
        {
            cfg
        } else {
            let cred_ref = record.credential_ref.trim();
            if cred_ref.is_empty()
                || cred_ref.contains('/')
                || cred_ref.contains('\\')
                || cred_ref.contains("..")
            {
                return None;
            }
            let path = home_dir.join("peers").join(format!("{cred_ref}.json"));
            let raw = crate::read_regular_file_bounded(&path, PEER_CREDENTIAL_MAX_BYTES).ok()?;
            let cfg = serde_json::from_slice::<Self>(&raw).ok()?;
            if cfg.url.trim().is_empty() || cfg.auth.auth_token.trim().is_empty() {
                return None;
            }
            cfg
        };
        vibex_core::migrate_official_relay_origin(&mut cfg.url);
        if let Some(relay) = cfg.relay.as_mut() {
            vibex_core::migrate_official_relay_origin(&mut relay.url);
        }
        Some(cfg)
    }

    fn is_relay_only(&self) -> bool {
        self.relay
            .as_ref()
            .is_some_and(|relay| relay.url == self.url)
    }

    fn build_transport_config(
        &self,
        record: &PeerInstanceRecord,
    ) -> Option<AutoRemoteTransportConfig> {
        let relay_only = self.is_relay_only();
        let mut config = RemoteClientConfig::new(self.url.clone(), self.auth.clone());
        config.client_id = "vibex-server-peer".to_string();
        config.client_type = self.client_type.unwrap_or(RemoteClientType::DesktopWeb);
        config.expected_server_id = self
            .expected_server_id
            .clone()
            .or_else(|| (!record.server_id.trim().is_empty()).then(|| record.server_id.clone()));
        config.expected_server_identity_public_key =
            self.expected_server_identity_public_key.clone();
        // A pinned TLS certificate belongs only to a direct LAN/SSH listener,
        // never to a Relay origin.
        config.pinned_tls_certificate_der = if relay_only {
            None
        } else {
            self.pinned_tls_certificate_der.clone()
        };
        config.allow_insecure_local_dev = self.allow_insecure_local_dev && cfg!(debug_assertions);
        if let Some(private_key) = self
            .identity_private_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            && let Ok(identity) = ClientDeviceIdentity::from_private_key_base64(
                self.auth.device_id.clone(),
                private_key,
            )
        {
            config.device_identity = Some(identity);
        }
        config.validate().ok()?;

        let direct_candidates = if relay_only {
            Vec::new()
        } else {
            vec![DirectCandidate {
                url: self.url.clone(),
                label: format!("peer-{}", record.instance_id),
                priority: 0,
                tls_certificate_der: self.pinned_tls_certificate_der.clone(),
            }]
        };
        let relay = self.relay.as_ref().and_then(|r| {
            if r.pc_public_key.trim().is_empty() {
                return None;
            }
            let mut relay_config = config.clone();
            relay_config.base_url = r.url.clone();
            relay_config.pinned_tls_certificate_der = None;
            relay_config.validate().ok()?;
            Some(RelayClientConfig {
                relay_url: r.url.clone(),
                room_id: r.room_id.clone(),
                local_peer_id: r.local_peer_id.clone(),
                pc_peer_id: r.pc_peer_id.clone(),
                pc_public_key: Some(r.pc_public_key.clone()),
                remote: relay_config,
            })
        });
        Some(AutoRemoteTransportConfig {
            remote: config,
            direct_candidates,
            relay,
        })
    }

    fn build_backend(&self, record: &PeerInstanceRecord) -> Option<Arc<WebRemoteBackend>> {
        let transport_cfg = self.build_transport_config(record)?;
        let transport = AutoRemoteTransport::new(transport_cfg).ok()?;
        Some(Arc::new(WebRemoteBackend::from_auto(transport)))
    }
}

struct ServerPeerClient {
    instance_id: String,
    display_name: String,
    backend: Arc<WebRemoteBackend>,
}

struct ServerPeerEventSubscription {
    inner: Box<dyn BackendEventSubscription>,
}

impl PeerEventSubscription for ServerPeerEventSubscription {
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

struct ServerPeerBotEventSubscription {
    inner: Box<dyn BotEventSubscription>,
}

impl PeerBotEventSubscription for ServerPeerBotEventSubscription {
    fn next(&mut self) -> PeerFuture<'_, Option<BotEvent>> {
        Box::pin(async move { self.inner.next().await.map_err(backend_error_to_vibex) })
    }
}

impl PeerRuntimeClient for ServerPeerClient {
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
                    let workspace_name = Path::new(&ws.workspace.root_path)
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
            Ok(Box::new(ServerPeerEventSubscription { inner }) as Box<dyn PeerEventSubscription>)
        })
    }

    fn subscribe_bot_events(&self) -> PeerFuture<'_, Box<dyn PeerBotEventSubscription>> {
        let backend = Arc::clone(&self.backend);
        Box::pin(async move {
            let inner = BotBackend::subscribe_bot_events(backend.as_ref())
                .map_err(backend_error_to_vibex)?;
            Ok(Box::new(ServerPeerBotEventSubscription { inner })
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

struct ServerPeerSlot {
    record: PeerInstanceRecord,
    backend: Option<Arc<WebRemoteBackend>>,
    client: Option<Arc<dyn PeerRuntimeClient>>,
    last_seen_at_ms: Option<i64>,
    supervisor_task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for ServerPeerSlot {
    fn drop(&mut self) {
        if let Some(task) = self.supervisor_task.take() {
            task.abort();
        }
    }
}

struct PeerSupervisorContext {
    instance_id: String,
    cfg: HeadlessPeerEndpointConfig,
    record: PeerInstanceRecord,
    backend: Arc<WebRemoteBackend>,
    slots: Arc<RwLock<BTreeMap<String, ServerPeerSlot>>>,
    handle: PeerPoolHandle,
    db_pool: DbConnectionPool,
}

fn is_terminal_peer_connect_error(error: &BackendError) -> bool {
    matches!(
        error.code.as_str(),
        "remote_device_revoked"
            | "relay_session_revoked"
            | "remote_protocol_incompatible"
            | "remote_device_role_mismatch"
            | "remote_server_identity_mismatch"
            | "remote_client_identity_mismatch"
            | "remote_auth_invalid"
            | "remote_device_unknown"
    ) || error.code.starts_with("remote_protocol")
}

fn sanitize_peer_display_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(PEER_DISPLAY_NAME_MAX_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn resolve_local_peer_display_name(db_pool: &DbConnectionPool) -> String {
    if let Ok(conn) = db_pool.open()
        && let Ok(Some(name)) = RuntimeIdentityRepository::display_name(&conn)
        && let Some(clean) = sanitize_peer_display_name(&name)
    {
        return clean;
    }
    if let Ok(hostname) = std::env::var("HOSTNAME")
        && let Some(clean) = sanitize_peer_display_name(&hostname)
    {
        return clean;
    }
    #[cfg(unix)]
    if let Ok(bytes) = crate::read_regular_file_bounded(Path::new("/etc/hostname"), 256)
        && let Ok(text) = String::from_utf8(bytes)
        && let Some(clean) = sanitize_peer_display_name(&text)
    {
        return clean;
    }
    "Vibex Server".to_string()
}

fn is_placeholder_peer_name(slot: &ServerPeerSlot) -> bool {
    let cur = slot.record.display_name.trim();
    cur.is_empty()
        || cur.eq_ignore_ascii_case(&slot.record.instance_id)
        || (!slot.record.server_id.trim().is_empty()
            && cur.eq_ignore_ascii_case(&slot.record.server_id))
}

fn slot_owns_backend(
    slots: &RwLock<BTreeMap<String, ServerPeerSlot>>,
    instance_id: &str,
    backend: &Arc<WebRemoteBackend>,
) -> bool {
    let guard = slots
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .get(instance_id)
        .and_then(|slot| slot.backend.as_ref())
        .is_some_and(|current| Arc::ptr_eq(current, backend))
}

fn spawn_peer_supervisor(
    tokio_handle: &tokio::runtime::Handle,
    mut ctx: PeerSupervisorContext,
) -> tokio::task::JoinHandle<()> {
    tokio_handle.spawn(async move {
        let mut backoff = PEER_RECONNECT_INITIAL;
        let mut tried_client_type_fallback = false;

        loop {
            if !slot_owns_backend(&ctx.slots, &ctx.instance_id, &ctx.backend) {
                return;
            }

            match ctx.backend.connect().await {
                Ok(_) => {
                    backoff = PEER_RECONNECT_INITIAL;
                    let now = unix_timestamp_ms();
                    let observed_name = ctx
                        .backend
                        .transport()
                        .server_info()
                        .map(|info| info.server_display_name)
                        .filter(|name| !name.trim().is_empty());
                    if let Some(ref name) = observed_name
                        && let Ok(conn) = ctx.db_pool.open()
                    {
                        let _ = PeerInstanceRepository::update_display_name_if_placeholder(
                            &conn,
                            &ctx.instance_id,
                            name,
                            now,
                        );
                    }
                    {
                        let mut guard = ctx
                            .slots
                            .write()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Some(slot) = guard.get_mut(&ctx.instance_id) {
                            if !slot
                                .backend
                                .as_ref()
                                .is_some_and(|current| Arc::ptr_eq(current, &ctx.backend))
                            {
                                return;
                            }
                            slot.last_seen_at_ms = Some(now);
                            if let Some(name) = observed_name
                                && is_placeholder_peer_name(slot)
                            {
                                slot.record.display_name = name.clone();
                                slot.client = Some(Arc::new(ServerPeerClient {
                                    instance_id: ctx.instance_id.clone(),
                                    display_name: name,
                                    backend: Arc::clone(&ctx.backend),
                                })
                                    as Arc<dyn PeerRuntimeClient>);
                            }
                        } else {
                            return;
                        }
                    }
                    ctx.handle.ensure_pump(&ctx.instance_id);
                    ctx.handle.notify_progress();

                    // Monitor liveness and send periodic heartbeats while connected so
                    // half-open sockets or remote restarts are detected and reconnected.
                    let mut last_heartbeat = tokio::time::Instant::now();
                    loop {
                        tokio::time::sleep(PEER_LIVENESS_POLL_INTERVAL).await;
                        if !slot_owns_backend(&ctx.slots, &ctx.instance_id, &ctx.backend) {
                            return;
                        }
                        let conn_state = ctx.backend.connection_state().state;
                        if matches!(
                            conn_state,
                            RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                        ) {
                            eprintln!(
                                "peer_pool=stopped instance_id={} state={conn_state:?}",
                                ctx.instance_id
                            );
                            ctx.handle.notify_progress();
                            return;
                        }
                        if !matches!(
                            conn_state,
                            RemoteConnectionState::Online
                                | RemoteConnectionState::Degraded
                                | RemoteConnectionState::Syncing
                        ) {
                            eprintln!(
                                "peer_pool=disconnected instance_id={} state={conn_state:?}",
                                ctx.instance_id
                            );
                            ctx.handle.notify_progress();
                            break;
                        }
                        if last_heartbeat.elapsed() >= PEER_HEARTBEAT_INTERVAL {
                            last_heartbeat = tokio::time::Instant::now();
                            match ctx
                                .backend
                                .transport()
                                .heartbeat_with_timeout(PEER_HEARTBEAT_TIMEOUT)
                                .await
                            {
                                Ok(()) => {
                                    let mut guard = ctx
                                        .slots
                                        .write()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                                    if let Some(slot) = guard.get_mut(&ctx.instance_id)
                                        && slot.backend.as_ref().is_some_and(|current| {
                                            Arc::ptr_eq(current, &ctx.backend)
                                        })
                                    {
                                        slot.last_seen_at_ms = Some(unix_timestamp_ms());
                                    }
                                }
                                Err(err) => {
                                    eprintln!(
                                        "peer_pool=heartbeat_failed instance_id={} error_code={} message={}",
                                        ctx.instance_id, err.code, err.message
                                    );
                                    if is_terminal_peer_connect_error(&err) {
                                        ctx.handle.notify_progress();
                                        return;
                                    }
                                    if err.kind != BackendErrorKind::Offline {
                                        let _ = ctx.backend.disconnect().await;
                                    }
                                    ctx.handle.notify_progress();
                                    break;
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    // Self-heal legacy reciprocal Bot Link rows stored with
                    // `PeerRuntime` against a `Client`-role pairing offer grant.
                    if err.code == "remote_device_role_mismatch"
                        && !tried_client_type_fallback
                        && ctx.cfg.client_type == Some(RemoteClientType::PeerRuntime)
                        && ctx.record.trust_tier == vibex_core::PeerTrustTier::RestrictedPeer
                    {
                        tried_client_type_fallback = true;
                        ctx.cfg.client_type = Some(RECIPROCAL_OFFER_CLIENT_TYPE);
                        if let Some(rebuilt) = ctx.cfg.build_backend(&ctx.record) {
                            let old_backend = Arc::clone(&ctx.backend);
                            let replaced = {
                                let mut guard = ctx
                                    .slots
                                    .write()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                if let Some(slot) = guard.get_mut(&ctx.instance_id)
                                    && slot.backend.as_ref().is_some_and(|current| {
                                        Arc::ptr_eq(current, &old_backend)
                                    })
                                {
                                    slot.backend = Some(Arc::clone(&rebuilt));
                                    slot.client = Some(Arc::new(ServerPeerClient {
                                        instance_id: ctx.instance_id.clone(),
                                        display_name: slot.record.display_name.clone(),
                                        backend: Arc::clone(&rebuilt),
                                    })
                                        as Arc<dyn PeerRuntimeClient>);
                                    true
                                } else {
                                    false
                                }
                            };
                            if !replaced {
                                return;
                            }
                            let _ = old_backend.disconnect().await;
                            ctx.backend = rebuilt;
                            eprintln!(
                                "peer_pool=client_type_fallback instance_id={} from=peer_runtime to=desktop_web",
                                ctx.instance_id
                            );
                            continue;
                        }
                    }

                    eprintln!(
                        "peer_pool=connect_failed instance_id={} error_code={} message={}",
                        ctx.instance_id, err.code, err.message
                    );
                    if is_terminal_peer_connect_error(&err) {
                        return;
                    }
                }
            }

            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(PEER_RECONNECT_MAX);
        }
    })
}

pub struct ServerPeerPool {
    home_dir: PathBuf,
    db_pool: DbConnectionPool,
    tokio_handle: tokio::runtime::Handle,
    peer_pool_handle: PeerPoolHandle,
    slots: Arc<RwLock<BTreeMap<String, ServerPeerSlot>>>,
}

impl ServerPeerPool {
    pub fn new(
        home_dir: PathBuf,
        db_path: PathBuf,
        tokio_handle: tokio::runtime::Handle,
        peer_pool_handle: PeerPoolHandle,
    ) -> Arc<Self> {
        let db_pool = DbConnectionPool::new(&db_path);
        let pool = Arc::new(Self {
            home_dir,
            db_pool,
            tokio_handle,
            peer_pool_handle,
            slots: Arc::new(RwLock::new(BTreeMap::new())),
        });
        pool.refresh_from_registry();
        pool
    }

    fn normalize_key(instance_id: &str) -> String {
        normalize_peer_instance_id(instance_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| instance_id.trim().to_ascii_lowercase())
    }
}

impl PeerRuntimePool for ServerPeerPool {
    fn list_peers(&self) -> Vec<PeerInstanceSummary> {
        let guard = self
            .slots
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .values()
            .map(|slot| {
                let online = slot
                    .client
                    .as_ref()
                    .is_some_and(|client| client.is_online());
                let capabilities = slot
                    .client
                    .as_ref()
                    .map(|client| client.capabilities())
                    .unwrap_or_default();
                let transport_kind = match (
                    slot.record.transport_kind,
                    online
                        .then(|| {
                            slot.client
                                .as_ref()
                                .and_then(|client| client.is_relay_route())
                        })
                        .flatten(),
                ) {
                    (vibex_core::PeerTransportKind::SshTunnel, _) => {
                        vibex_core::PeerTransportKind::SshTunnel
                    }
                    (_, Some(true)) => vibex_core::PeerTransportKind::Relay,
                    (_, Some(false)) => vibex_core::PeerTransportKind::Direct,
                    (kind, None) => kind,
                };
                PeerInstanceSummary {
                    instance_id: slot.record.instance_id.clone(),
                    server_id: slot.record.server_id.clone(),
                    display_name: slot.record.display_name.clone(),
                    transport_kind,
                    trust_tier: slot.record.trust_tier,
                    default_peer_link_preset: slot.record.default_peer_link_preset,
                    confirm_before_autonomous_ask: slot.record.confirm_before_autonomous_ask,
                    online,
                    capabilities,
                    last_seen_at_ms: slot.last_seen_at_ms,
                }
            })
            .collect()
    }

    fn get_peer(&self, instance_id: &str) -> Option<Arc<dyn PeerRuntimeClient>> {
        let key = Self::normalize_key(instance_id);
        let guard = self
            .slots
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(&key).and_then(|slot| slot.client.clone())
    }

    fn refresh_from_registry(&self) {
        let Ok(conn) = self.db_pool.open() else {
            return;
        };
        let Ok(records) = PeerInstanceRepository::list(&conn, true) else {
            return;
        };

        let mut active_ids = std::collections::HashSet::new();
        let mut displaced_backends: Vec<Arc<WebRemoteBackend>> = Vec::new();

        {
            let mut guard = self
                .slots
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for record in records {
                let key = Self::normalize_key(&record.instance_id);
                active_ids.insert(key.clone());
                let needs_rebuild = match guard.get(&key) {
                    Some(existing) => {
                        existing.record.endpoint_json != record.endpoint_json
                            || existing.record.credential_ref != record.credential_ref
                            || existing.record.server_id != record.server_id
                    }
                    None => true,
                };
                if !needs_rebuild {
                    if let Some(existing) = guard.get_mut(&key) {
                        existing.record = record;
                        let supervisor_dead = existing
                            .supervisor_task
                            .as_ref()
                            .is_none_or(tokio::task::JoinHandle::is_finished);
                        if supervisor_dead
                            && let Some(backend) = existing.backend.clone()
                            && !matches!(
                                backend.connection_state().state,
                                RemoteConnectionState::Revoked
                                    | RemoteConnectionState::Incompatible
                            )
                            && let Some(cfg) = HeadlessPeerEndpointConfig::from_record(
                                &self.home_dir,
                                &existing.record,
                            )
                        {
                            existing.supervisor_task = Some(spawn_peer_supervisor(
                                &self.tokio_handle,
                                PeerSupervisorContext {
                                    instance_id: key.clone(),
                                    cfg,
                                    record: existing.record.clone(),
                                    backend,
                                    slots: Arc::clone(&self.slots),
                                    handle: self.peer_pool_handle.clone(),
                                    db_pool: self.db_pool.clone(),
                                },
                            ));
                        }
                    }
                    continue;
                }
                let endpoint_cfg = HeadlessPeerEndpointConfig::from_record(&self.home_dir, &record);
                let backend = endpoint_cfg
                    .as_ref()
                    .and_then(|cfg| cfg.build_backend(&record));
                let client: Option<Arc<dyn PeerRuntimeClient>> = backend.as_ref().map(|b| {
                    Arc::new(ServerPeerClient {
                        instance_id: key.clone(),
                        display_name: record.display_name.clone(),
                        backend: Arc::clone(b),
                    }) as Arc<dyn PeerRuntimeClient>
                });
                let supervisor_task = match (endpoint_cfg, backend.clone()) {
                    (Some(cfg), Some(b)) => Some(spawn_peer_supervisor(
                        &self.tokio_handle,
                        PeerSupervisorContext {
                            instance_id: key.clone(),
                            cfg,
                            record: record.clone(),
                            backend: b,
                            slots: Arc::clone(&self.slots),
                            handle: self.peer_pool_handle.clone(),
                            db_pool: self.db_pool.clone(),
                        },
                    )),
                    _ => None,
                };
                if let Some(old_slot) = guard.insert(
                    key,
                    ServerPeerSlot {
                        last_seen_at_ms: None,
                        record,
                        backend,
                        client,
                        supervisor_task,
                    },
                ) && let Some(old_backend) = old_slot.backend.clone()
                {
                    displaced_backends.push(old_backend);
                }
            }
            let stale_keys: Vec<String> = guard
                .keys()
                .filter(|k| !active_ids.contains(*k))
                .cloned()
                .collect();
            for stale_key in stale_keys {
                if let Some(removed) = guard.remove(&stale_key)
                    && let Some(old_backend) = removed.backend.clone()
                {
                    displaced_backends.push(old_backend);
                }
            }
        }

        for backend in displaced_backends {
            self.tokio_handle.spawn(async move {
                let _ = backend.disconnect().await;
            });
        }
    }

    fn claim_reciprocal_peer_link(
        &self,
        pairing_link: String,
        sender_display_name: Option<String>,
        default_preset: vibex_core::BotPeerLinkPreset,
    ) -> PeerFuture<'_, PeerInstanceRecord> {
        let db_pool = self.db_pool.clone();
        let home_dir = self.home_dir.clone();
        let slots = Arc::clone(&self.slots);
        let peer_pool_handle = self.peer_pool_handle.clone();
        let tokio_handle = self.tokio_handle.clone();
        Box::pin(async move {
            use vibex_core::{
                DeviceId, PeerTransportKind, PeerTrustTier, RemotePairingTransport, RequestId,
                UpsertPeerInstanceRequest,
            };
            use vibex_remote_client::{
                PAIRING_ENTRY_HINT_SCHEMA_VERSION, PairingClaimRoute, PairingEntryHint,
                PairingEntryHintKind, claim_pairing_offer_via_relay,
                claim_pairing_offer_with_pinned_certificate, pairing_claim_request,
                pairing_offer_link_transport, parse_pairing_offer_fragment,
                select_pairing_claim_route,
            };

            let allow_insecure = cfg!(debug_assertions);
            let offer = parse_pairing_offer_fragment(&pairing_link, unix_timestamp_ms())
                .map_err(backend_error_to_vibex)?;
            let transport = match pairing_offer_link_transport(&pairing_link)
                .map_err(backend_error_to_vibex)?
            {
                Some(t) => t,
                None => [
                    RemotePairingTransport::Direct,
                    RemotePairingTransport::Tailnet,
                ]
                .into_iter()
                .find(|candidate_transport| {
                    offer
                        .summary
                        .direct_candidates
                        .iter()
                        .any(|candidate| candidate.transport == *candidate_transport)
                })
                .or_else(|| {
                    offer
                        .summary
                        .relay_candidate
                        .as_ref()
                        .map(|_| RemotePairingTransport::SelfHostedRelay)
                })
                .ok_or_else(|| {
                    VibexError::validation(
                        "remote_pairing_offer_no_route",
                        "reciprocal pairing offer carries no usable route",
                    )
                })?,
            };
            let hint = PairingEntryHint {
                schema_version: PAIRING_ENTRY_HINT_SCHEMA_VERSION.to_string(),
                kind: PairingEntryHintKind::MobileApp,
                origin: None,
                transport: Some(transport),
            };
            let route =
                select_pairing_claim_route(&offer, &hint).map_err(backend_error_to_vibex)?;
            let relay_cfg = offer.summary.relay_candidate.as_ref().and_then(|rc| {
                Some(HeadlessPeerRelayConfig {
                    url: rc.url.clone(),
                    room_id: rc.relay_room_id.clone()?,
                    local_peer_id: RelayPeerId::new(),
                    pc_peer_id: rc.relay_pc_peer_id.clone()?,
                    pc_public_key: rc.relay_pc_public_key.clone()?,
                })
            });
            let identity =
                ClientDeviceIdentity::generate(DeviceId::new()).map_err(backend_error_to_vibex)?;
            let local_label = resolve_local_peer_display_name(&db_pool);
            let request = pairing_claim_request(
                &offer,
                &local_label,
                identity.public_key_base64(),
                RequestId::new().into_string(),
            )
            .map_err(backend_error_to_vibex)?;

            let (server_url, response, pinned_tls_certificate_der) = match route {
                PairingClaimRoute::Direct { claim_base_url, .. } => {
                    let direct_pinned_cert =
                        offer
                            .pinned_tls_certificate_der
                            .as_deref()
                            .and_then(|cert| {
                                reqwest::Url::parse(&claim_base_url)
                                    .ok()
                                    .filter(|u| {
                                        u.scheme() == "https"
                                            && vibex_core::url_host_is_local_network(u)
                                    })
                                    .map(|_| cert.to_string())
                            });
                    match claim_pairing_offer_with_pinned_certificate(
                        claim_base_url.clone(),
                        request.clone(),
                        allow_insecure,
                        direct_pinned_cert.clone(),
                    )
                    .await
                    {
                        Ok(resp) => (claim_base_url, resp, direct_pinned_cert),
                        Err(direct_err)
                            if direct_err.kind == BackendErrorKind::Offline
                                && relay_cfg.is_some() =>
                        {
                            let r = relay_cfg.as_ref().expect("checked above");
                            let resp = claim_pairing_offer_via_relay(
                                r.url.clone(),
                                r.room_id.clone(),
                                RelayPeerId::new(),
                                r.pc_peer_id.clone(),
                                r.pc_public_key.clone(),
                                request.clone(),
                                identity.clone(),
                                allow_insecure,
                            )
                            .await
                            .map_err(|_| backend_error_to_vibex(direct_err))?;
                            (r.url.clone(), resp, None)
                        }
                        Err(direct_err) => return Err(backend_error_to_vibex(direct_err)),
                    }
                }
                PairingClaimRoute::Relay(_) => {
                    let r = relay_cfg.as_ref().ok_or_else(|| {
                        VibexError::validation(
                            "remote_pairing_relay_routing_invalid",
                            "reciprocal pairing offer relay route is incomplete",
                        )
                    })?;
                    let resp = claim_pairing_offer_via_relay(
                        r.url.clone(),
                        r.room_id.clone(),
                        RelayPeerId::new(),
                        r.pc_peer_id.clone(),
                        r.pc_public_key.clone(),
                        request.clone(),
                        identity.clone(),
                        allow_insecure,
                    )
                    .await
                    .map_err(backend_error_to_vibex)?;
                    (r.url.clone(), resp, None)
                }
            };

            let server_id = offer.summary.server_id.clone();
            let instance_id = normalize_peer_instance_id(&server_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| server_id.clone());
            let display_name = sender_display_name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| server_id.clone());
            let endpoint_cfg = HeadlessPeerEndpointConfig {
                url: server_url,
                auth: RemoteAuthProof {
                    device_id: response.device.device_id.clone(),
                    auth_token: response.device_grant_token.clone(),
                },
                client_type: Some(RECIPROCAL_OFFER_CLIENT_TYPE),
                identity_private_key: Some(identity.private_key_base64()),
                expected_server_id: Some(server_id.clone()),
                expected_server_identity_public_key: Some(
                    offer.summary.server_identity_public_key.clone(),
                ),
                pinned_tls_certificate_der,
                allow_insecure_local_dev: allow_insecure,
                relay: relay_cfg,
            };
            let transport_kind = if endpoint_cfg.is_relay_only() {
                PeerTransportKind::Relay
            } else {
                PeerTransportKind::Direct
            };
            let endpoint_json = serde_json::to_value(&endpoint_cfg).map_err(|err| {
                VibexError::process(
                    "peer_endpoint_encode_failed",
                    format!("failed to encode reciprocal peer endpoint: {err}"),
                )
            })?;
            let conn = db_pool.open()?;
            let record = PeerInstanceRepository::upsert(
                &conn,
                &UpsertPeerInstanceRequest {
                    instance_id: instance_id.clone(),
                    server_id,
                    display_name,
                    transport_kind,
                    endpoint_json,
                    credential_ref: response.device.device_id.as_str().to_string(),
                    trust_tier: PeerTrustTier::RestrictedPeer,
                    default_peer_link_preset: default_preset,
                    confirm_before_autonomous_ask: true,
                    enabled: true,
                },
            )?;
            drop(conn);

            // Immediately establish and supervise the live outbound peer connection.
            if let Some(cfg) = HeadlessPeerEndpointConfig::from_record(&home_dir, &record)
                && let Some(backend) = cfg.build_backend(&record)
            {
                let key = Self::normalize_key(&record.instance_id);
                let client: Arc<dyn PeerRuntimeClient> = Arc::new(ServerPeerClient {
                    instance_id: key.clone(),
                    display_name: record.display_name.clone(),
                    backend: Arc::clone(&backend),
                });
                let supervisor_task = spawn_peer_supervisor(
                    &tokio_handle,
                    PeerSupervisorContext {
                        instance_id: key.clone(),
                        cfg,
                        record: record.clone(),
                        backend: Arc::clone(&backend),
                        slots: Arc::clone(&slots),
                        handle: peer_pool_handle.clone(),
                        db_pool: db_pool.clone(),
                    },
                );
                let displaced = {
                    let mut guard = slots
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard
                        .insert(
                            key.clone(),
                            ServerPeerSlot {
                                last_seen_at_ms: None,
                                record: record.clone(),
                                backend: Some(backend),
                                client: Some(client),
                                supervisor_task: Some(supervisor_task),
                            },
                        )
                        .and_then(|old| old.backend.clone())
                };
                if let Some(old_backend) = displaced {
                    tokio_handle.spawn(async move {
                        let _ = old_backend.disconnect().await;
                    });
                }
            }

            Ok(record)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{BotPeerLinkPreset, DeviceId, PeerTransportKind, PeerTrustTier};

    fn test_peer_record(credential_ref: &str) -> PeerInstanceRecord {
        PeerInstanceRecord {
            instance_id: "peer-test".to_string(),
            server_id: "srv-peer".to_string(),
            display_name: "Peer Test".to_string(),
            transport_kind: PeerTransportKind::Direct,
            endpoint_json: serde_json::Value::Null,
            credential_ref: credential_ref.to_string(),
            trust_tier: PeerTrustTier::default(),
            default_peer_link_preset: BotPeerLinkPreset::default(),
            confirm_before_autonomous_ask: true,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn from_record_reads_regular_peer_credential_and_rejects_symlinks_dirs_and_oversized() {
        let temp = tempfile::tempdir().unwrap();
        let peers_dir = temp.path().join("peers");
        std::fs::create_dir_all(&peers_dir).unwrap();

        let valid_cfg = HeadlessPeerEndpointConfig {
            url: "https://peer.example.test:8791".to_string(),
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "secret-peer-token".to_string(),
            },
            client_type: None,
            identity_private_key: None,
            expected_server_id: None,
            expected_server_identity_public_key: None,
            pinned_tls_certificate_der: None,
            allow_insecure_local_dev: false,
            relay: None,
        };
        let valid_json = serde_json::to_vec(&valid_cfg).unwrap();

        let regular_path = peers_dir.join("valid-cred.json");
        std::fs::write(&regular_path, &valid_json).unwrap();
        let loaded =
            HeadlessPeerEndpointConfig::from_record(temp.path(), &test_peer_record("valid-cred"))
                .expect("valid regular peer credential file must load");
        assert_eq!(loaded.url, valid_cfg.url);
        assert_eq!(loaded.auth.auth_token, valid_cfg.auth.auth_token);

        // Oversized credential file (> 256 KiB) is rejected.
        let oversized_path = peers_dir.join("huge-cred.json");
        let mut oversized = vec![b' '; PEER_CREDENTIAL_MAX_BYTES as usize + 1];
        oversized[..valid_json.len()].copy_from_slice(&valid_json);
        std::fs::write(&oversized_path, &oversized).unwrap();
        assert!(
            HeadlessPeerEndpointConfig::from_record(temp.path(), &test_peer_record("huge-cred"))
                .is_none(),
            "oversized peer credential file must be rejected"
        );

        // Directory at credential path is rejected.
        std::fs::create_dir(peers_dir.join("dir-cred.json")).unwrap();
        assert!(
            HeadlessPeerEndpointConfig::from_record(temp.path(), &test_peer_record("dir-cred"))
                .is_none(),
            "directory at peer credential path must be rejected"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = temp.path().join("outside-cred.json");
            std::fs::write(&outside, &valid_json).unwrap();
            symlink(&outside, peers_dir.join("link-cred.json")).unwrap();
            assert!(
                HeadlessPeerEndpointConfig::from_record(
                    temp.path(),
                    &test_peer_record("link-cred")
                )
                .is_none(),
                "symlinked peer credential file must be rejected"
            );
        }
    }

    #[test]
    fn server_peer_pool_recovers_from_poisoned_slots_lock() {
        use vibex_core::UpsertPeerInstanceRequest;

        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let mut conn = vibex_db::open_database(&db_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        PeerInstanceRepository::upsert(
            &conn,
            &UpsertPeerInstanceRequest {
                instance_id: "peer-alpha".to_string(),
                server_id: "srv-alpha".to_string(),
                display_name: "Peer Alpha".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::Value::Null,
                credential_ref: String::new(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            },
        )
        .unwrap();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let pool = ServerPeerPool::new(
            temp.path().to_path_buf(),
            db_path.clone(),
            runtime.handle().clone(),
            PeerPoolHandle::new(db_path.clone()),
        );
        assert_eq!(pool.list_peers().len(), 1);

        // Attach a built client to peer-alpha so `get_peer` can verify recovery too.
        let cfg = HeadlessPeerEndpointConfig {
            url: "https://peer.example.test:8791".to_string(),
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "secret-peer-token".to_string(),
            },
            client_type: None,
            identity_private_key: None,
            expected_server_id: None,
            expected_server_identity_public_key: None,
            pinned_tls_certificate_der: None,
            allow_insecure_local_dev: false,
            relay: None,
        };
        let record = test_peer_record("");
        let backend = cfg.build_backend(&record).unwrap();
        {
            let mut guard = pool.slots.write().unwrap();
            let slot = guard.get_mut("peer-alpha").unwrap();
            slot.client = Some(Arc::new(ServerPeerClient {
                instance_id: "peer-alpha".to_string(),
                display_name: "Peer Alpha".to_string(),
                backend: Arc::clone(&backend),
            }));
            slot.backend = Some(backend);
        }

        // Poison `pool.slots` via a panicking writer thread.
        let slots_for_poison = Arc::clone(&pool.slots);
        let _ = std::thread::spawn(move || {
            let _guard = slots_for_poison.write().unwrap();
            panic!("intentional ServerPeerPool slots RwLock poison");
        })
        .join();
        assert!(pool.slots.read().is_err());

        // `list_peers` and `get_peer` recover cleanly after poisoning.
        let listed = pool.list_peers();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].instance_id, "peer-alpha");
        assert!(pool.get_peer("peer-alpha").is_some());

        // `refresh_from_registry` recovers and picks up newly added peer records.
        PeerInstanceRepository::upsert(
            &conn,
            &UpsertPeerInstanceRequest {
                instance_id: "peer-beta".to_string(),
                server_id: "srv-beta".to_string(),
                display_name: "Peer Beta".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::Value::Null,
                credential_ref: String::new(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            },
        )
        .unwrap();
        pool.refresh_from_registry();
        let refreshed_ids: Vec<String> = pool
            .list_peers()
            .into_iter()
            .map(|peer| peer.instance_id)
            .collect();
        assert_eq!(refreshed_ids, vec!["peer-alpha", "peer-beta"]);
    }

    #[test]
    fn reciprocal_offer_client_type_is_accepted_by_client_device_role() {
        assert!(
            vibex_core::RemoteDeviceRole::Client.accepts_client_type(RECIPROCAL_OFFER_CLIENT_TYPE),
            "pairing offers always mint RemoteDeviceRole::Client, so reciprocal links must send an accepted client_type"
        );
    }

    #[test]
    fn build_transport_config_handles_relay_only_and_strips_pinned_cert_for_relay() {
        let relay = HeadlessPeerRelayConfig {
            url: "https://relay.example.test".to_string(),
            room_id: RelayRoomId::new(),
            local_peer_id: RelayPeerId::new(),
            pc_peer_id: RelayPeerId::new(),
            pc_public_key: "pc-public-key".to_string(),
        };
        let record = test_peer_record("");

        // Relay-only endpoint must not emit the Relay origin as a Direct candidate.
        let relay_only_cfg = HeadlessPeerEndpointConfig {
            url: relay.url.clone(),
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "secret-peer-token".to_string(),
            },
            client_type: Some(RECIPROCAL_OFFER_CLIENT_TYPE),
            identity_private_key: None,
            expected_server_id: None,
            expected_server_identity_public_key: None,
            pinned_tls_certificate_der: None,
            allow_insecure_local_dev: false,
            relay: Some(relay.clone()),
        };
        let built = relay_only_cfg
            .build_transport_config(&record)
            .expect("relay-only transport config must validate");
        assert!(
            built.direct_candidates.is_empty(),
            "relay-only endpoint must not probe the Relay origin as a Direct gateway"
        );
        let built_relay = built.relay.expect("relay config must be preserved");
        assert_eq!(built_relay.remote.base_url, relay.url);
        assert!(built_relay.remote.pinned_tls_certificate_der.is_none());

        // Direct + Relay endpoint keeps the Direct candidate and rebinds Relay's
        // remote base_url without carrying a direct TLS pin onto the Relay route.
        let direct_and_relay_cfg = HeadlessPeerEndpointConfig {
            url: "https://192.168.1.20:8791".to_string(),
            relay: Some(relay.clone()),
            ..relay_only_cfg
        };
        let built_dual = direct_and_relay_cfg
            .build_transport_config(&record)
            .expect("direct + relay transport config must validate");
        assert_eq!(built_dual.direct_candidates.len(), 1);
        assert_eq!(
            built_dual.direct_candidates[0].url,
            "https://192.168.1.20:8791"
        );
        let dual_relay = built_dual.relay.expect("relay fallback must be preserved");
        assert_eq!(dual_relay.remote.base_url, relay.url);
        assert!(dual_relay.remote.pinned_tls_certificate_der.is_none());
    }

    #[test]
    fn terminal_peer_connect_error_classifies_permanent_vs_retryable_failures() {
        assert!(is_terminal_peer_connect_error(&BackendError::permission(
            "remote_device_revoked",
            "revoked"
        )));
        assert!(is_terminal_peer_connect_error(&BackendError::permission(
            "remote_device_role_mismatch",
            "role mismatch"
        )));
        assert!(is_terminal_peer_connect_error(&BackendError::unsupported(
            "remote_protocol_incompatible",
            "incompatible"
        )));
        assert!(!is_terminal_peer_connect_error(&BackendError::offline(
            "remote_candidates_unreachable",
            "peer offline"
        )));
        assert!(!is_terminal_peer_connect_error(&BackendError::offline(
            "relay_peer_offline",
            "host offline"
        )));
    }

    #[test]
    fn resolve_local_peer_display_name_prefers_runtime_identity_from_db() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let mut conn = vibex_db::open_database(&db_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        RuntimeIdentityRepository::set_display_name(&conn, "dev-home", unix_timestamp_ms())
            .unwrap();
        drop(conn);

        assert_eq!(
            resolve_local_peer_display_name(&DbConnectionPool::new(&db_path)),
            "dev-home"
        );
    }

    #[test]
    fn dropping_peer_slot_aborts_supervisor_task() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let task = runtime.spawn(async {
            std::future::pending::<()>().await;
        });
        let abort_handle = task.abort_handle();
        let slot = ServerPeerSlot {
            record: test_peer_record(""),
            backend: None,
            client: None,
            last_seen_at_ms: None,
            supervisor_task: Some(task),
        };
        assert!(!abort_handle.is_finished());
        drop(slot);
        runtime.block_on(tokio::task::yield_now());
        assert!(abort_handle.is_finished());
    }
}
