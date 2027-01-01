use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN, HOST,
    ORIGIN, RETRY_AFTER, SEC_WEBSOCKET_PROTOCOL, VARY,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_server::Handle as AxumServerHandle;
use axum_server::tls_rustls::RustlsConfig;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::OsRng;
use serde::de::DeserializeOwned;
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use url::Url;
use vibex_core::{
    CorrelationId, DeviceId, ErrorCategory, EventId, REMOTE_CAPABILITY_ANDROID_VSCREEN_V1,
    REMOTE_CAPABILITY_BOT_EVENTS_V1, REMOTE_CAPABILITY_CATALOG_DELTA_V1,
    REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1, REMOTE_CAPABILITY_CONNECTION_AUTH_V1,
    REMOTE_CAPABILITY_EVENT_BATCH_V1, REMOTE_CAPABILITY_EVENT_REPLAY_V1,
    REMOTE_CAPABILITY_FRAME_DEFLATE_V1, REMOTE_CAPABILITY_PEER_COLLAB_V2,
    REMOTE_CAPABILITY_PEER_FEDERATION_V1, REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1,
    REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1, REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES,
    REMOTE_CHUNKED_RESPONSE_MAX_BYTES, REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH,
    REMOTE_EVENT_BATCH_MAX_BYTES, REMOTE_EVENT_BATCH_MAX_EVENTS, REMOTE_EVENT_BATCH_WINDOW_MS,
    REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES, REMOTE_FRAME_DEFLATE_MIN_BYTES,
    REMOTE_LOCAL_LAN_TLS_HOSTNAME, REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH,
    REMOTE_PHONE_STREAM_ID_PREFIX, REMOTE_V2_MAX_BINARY_PAYLOAD_BYTES, RelayEncryptedFrame,
    RelayRemoteHandshakeContext, RelaySessionId, RemoteActionClass, RemoteAttachmentAcceptedV2,
    RemoteAttachmentKind, RemoteAuthContext, RemoteAuthProof, RemoteBinaryFrame,
    RemoteBinaryFrameHeader, RemoteBinaryFrameKind, RemoteCancelPairingOfferRequest,
    RemoteClaimPairingCodeRequest, RemoteClaimPairingCodeResponse, RemoteClaimPairingOfferRequest,
    RemoteClaimPairingOfferResponse, RemoteCloseCode, RemoteCloseReason, RemoteControlMessageV2,
    RemoteCreatePairingOfferRequest, RemoteCreatePairingOfferResponse, RemoteDeviceEventV2,
    RemoteDeviceLanPairingResponse, RemoteDeviceListResponse, RemoteDevicePermissionLevel,
    RemoteDeviceRequest, RemoteDeviceRole, RemoteDeviceRpcRequestV2, RemoteDeviceRpcResponseV2,
    RemoteEventV2, RemoteHello, RemoteJsonMessageV2, RemoteLanPairingDiscoverySummary,
    RemoteLanPairingRequest, RemoteLanPairingRequestAccepted, RemoteLanPairingStatusRequest,
    RemoteLanPairingStatusResponse, RemoteLanPairingWindowSnapshot, RemoteLiveEventEnvelope,
    RemoteMutationContract, RemoteOperationKind, RemotePairingCandidate, RemotePairingOfferSummary,
    RemotePairingTransport, RemotePhoneFrameAckV2, RemotePing, RemoteProtocolError,
    RemoteProtocolVersion, RemoteProtocolVersionRange, RemoteResyncRequired, RemoteRetryClass,
    RemoteRpcRequestV2, RemoteRpcResponseChunkV2, RemoteRpcResponseV2, RemoteRpcResultMetadata,
    RemoteServerInfoV2, RemoteSubscribeRequestV2, RemoteSubscriptionAcceptedV2, RemoteTimeoutClass,
    RemoteWsTicketRequest, RemoteWsTicketResponse, RemoteZeroConfigLanPairingHello, RequestId,
    TerminalId, TimelineLiveEvent, VibexError, VibexResult, VibexSessionId, WorkspaceId,
    remote_device_action_allowed, remote_device_capabilities_for_role,
    remote_device_rpc_capability_requirement, remote_device_rpc_target_role,
    remote_permissions_for_handshake, split_rpc_response_chunks, unix_timestamp_ms,
};
use vibex_db::{DbConnection, DbConnectionPool, RemotePairingOfferRepository};
use vibex_terminal::TerminalManager;
use x25519_dalek::{PublicKey, StaticSecret};

use super::catalog::{CatalogChangeKind, RemoteCatalogLog};
use super::connection_auth::{self, ConnectionAuth};
use super::lan_pairing::{LanPairingCoordinator, normalize_https_origin};
#[cfg(test)]
use super::open_migrated_database;
use super::pairing_v2::secure_secret;
use super::zero_config_pairing::{
    ZERO_CONFIG_PAIRING_CLAIM_PATH, ZERO_CONFIG_PAIRING_HELLO_PATH,
    ZERO_CONFIG_PAIRING_REQUEST_PATH, ZERO_CONFIG_PAIRING_STATUS_PATH, ZeroConfigLanSession,
    derive_local_lan_tls_identity, establish_server_session, open_json as open_zero_config_json,
    seal_json as seal_zero_config_json,
};
use super::{
    RemoteDispatcher, RemoteIdentity, RemoteIdentityStore, RemoteLanPairingSource,
    RemotePairingRouteSource, RemoteRecoverySource, RemoteRequestEnvelope, RemoteResponseEnvelope,
    RemoteServiceConfig, RemoteTrustService, build_router_with_dispatcher,
    file_service_for_workspace, remote_timeline_event, replay_agent_timelines,
};

const DEFAULT_WS_TICKET_TTL_MS: u32 = 30_000;
const MAX_WS_TICKET_TTL_MS: u32 = 60_000;
const DEFAULT_WS_KEEPALIVE_INTERVAL_MS: u64 = 20_000;
const DEFAULT_WS_IDLE_TIMEOUT_MS: u64 = 45_000;
const DEFAULT_OUTBOUND_QUEUE_CAPACITY: usize = 128;
const DEFAULT_MAX_CONNECTIONS: usize = 16;
const DEFAULT_MAX_IN_FLIGHT_RPCS_PER_CONNECTION: usize = 32;
/// Slots of a connection's RPC limit that only priority RPCs (interactive
/// requests and catalogue reads, see `RemoteRpcRequestV2::is_priority`) may
/// take, so a burst of slow session reads cannot lock out the catalogue.
const MAX_PRIORITY_RESERVED_RPCS_PER_CONNECTION: usize = 4;
/// Admitted RPCs a connection may hold per execution slot, counting those
/// still executing and those whose finished response waits for room in the
/// outbound queue. Bounds the tasks and responses a stalled reader can pile up.
const PENDING_RPCS_PER_SLOT: usize = 2;
const MAX_IDEMPOTENCY_CACHE_ENTRIES: usize = 1024;
const MAX_RELAY_ATTACHMENT_TASKS: usize = 32;
const DOMAIN_EVENT_QUEUE_CAPACITY: usize = 256;
const MAX_DOMAIN_EVENT_SEQUENCE_KEYS: usize = 1024;
const SIDEBAR_INVALIDATION_COALESCE_WINDOW: Duration = Duration::from_millis(250);
const IDEMPOTENCY_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const REMOTE_V2_SUBPROTOCOL: &str = "vibex-v2";
const REMOTE_V2_TICKET_PREFIX: &str = "vibex-ticket.";
const MAX_FILE_TRANSFER_BYTES: usize = 64 * 1024 * 1024;
const FILE_TRANSFER_CHUNK_BYTES: usize = 64 * 1024;
const LAN_PAIRING_MAX_CONCURRENT_REQUESTS: usize = 16;
const LAN_PAIRING_MAX_BODY_BYTES: usize = 8 * 1024;
const ZERO_CONFIG_PAIRING_MAX_SESSIONS: usize = 16;
const DEFAULT_PEER_UNAUTHENTICATED_REQUESTS_PER_WINDOW: u32 = 120;
const DEFAULT_PEER_AUTH_FAILURES_PER_WINDOW: u32 = 10;
const DEFAULT_PEER_LIMIT_WINDOW_MS: u64 = 60_000;
const DEFAULT_PEER_LIMIT_TRACKED_PEERS: usize = 4_096;
const MAX_PEER_LIMIT_WINDOW_MS: u64 = 60 * 60 * 1000;
const PEER_LIMITED_PATHS: [&str; 9] = [
    "/api/v2/info",
    "/api/v2/pairing/claim",
    "/api/v2/pairing/code/claim",
    REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH,
    REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH,
    "/api/v2/ws-ticket",
    "/api/v2/pairing/lan",
    "/api/v2/pairing/lan/request",
    "/api/v2/pairing/lan/status",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteGatewayDeploymentMode {
    /// Loopback-only listener. This is the desktop default and the base for
    /// Tailscale Serve or a user-managed reverse proxy on the same host.
    Loopback,
    /// LAN listener behind a trusted HTTPS proxy or the pinned-certificate
    /// local network Gateway.
    Lan,
    /// Publicly reachable listener owned by a headless runtime such as
    /// `vibex-server`. The listener may bind an unspecified address, must sit
    /// behind trusted TLS (proxy or its own certificate), only accepts the
    /// explicit deployment hosts, and enforces per-peer rate limits on every
    /// unauthenticated endpoint.
    Public,
}

impl RemoteGatewayDeploymentMode {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Loopback => "loopback",
            Self::Lan => "lan",
            Self::Public => "public",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteGatewayTlsPolicy {
    LoopbackHttp,
    TrustedHttpsProxy,
    PinnedCertificate,
    /// The Gateway terminates TLS itself with an operator-provided
    /// certificate chain and private key (`RemoteGatewayTlsIdentity`).
    ServerCertificate,
}

impl RemoteGatewayTlsPolicy {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::LoopbackHttp => "loopback_http",
            Self::TrustedHttpsProxy => "trusted_https_proxy",
            Self::PinnedCertificate => "pinned_certificate",
            Self::ServerCertificate => "server_certificate",
        }
    }

    /// Whether clients must reach this listener over HTTPS/WSS. Only the
    /// explicit loopback development policy accepts plain HTTP origins.
    pub const fn requires_https(self) -> bool {
        !matches!(self, Self::LoopbackHttp)
    }
}

/// Operator-provided PEM material for the `ServerCertificate` TLS policy.
/// `Debug` never prints the key or certificate bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct RemoteGatewayTlsIdentity {
    pub certificate_chain_pem: Vec<u8>,
    pub private_key_pem: Vec<u8>,
}

impl std::fmt::Debug for RemoteGatewayTlsIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteGatewayTlsIdentity")
            .field("certificate_chain_bytes", &self.certificate_chain_pem.len())
            .field("has_private_key", &!self.private_key_pem.is_empty())
            .finish()
    }
}

impl RemoteGatewayTlsIdentity {
    pub const MAX_PEM_BYTES: usize = 256 * 1024;

    pub fn from_pem(
        certificate_chain_pem: impl Into<Vec<u8>>,
        private_key_pem: impl Into<Vec<u8>>,
    ) -> VibexResult<Self> {
        let identity = Self {
            certificate_chain_pem: certificate_chain_pem.into(),
            private_key_pem: private_key_pem.into(),
        };
        identity.validate()?;
        Ok(identity)
    }

    pub fn from_pem_files(
        certificate_chain_path: impl AsRef<std::path::Path>,
        private_key_path: impl AsRef<std::path::Path>,
    ) -> VibexResult<Self> {
        use std::io::Read as _;

        let unreadable = |what: &str, kind: std::io::ErrorKind| {
            VibexError::validation(
                "remote_gateway_tls_identity_unreadable",
                format!("RemoteGateway TLS {what} file could not be read"),
            )
            .with_diagnostic("errorKind", format!("{kind:?}"))
        };
        let read = |path: &std::path::Path, what: &str| -> VibexResult<Vec<u8>> {
            let file = std::fs::File::open(path).map_err(|error| unreadable(what, error.kind()))?;
            let metadata = file
                .metadata()
                .map_err(|error| unreadable(what, error.kind()))?;
            if !metadata.is_file() {
                return Err(unreadable(what, std::io::ErrorKind::InvalidInput));
            }
            let max_read = (Self::MAX_PEM_BYTES as u64).saturating_add(1);
            let initial_cap = usize::try_from(metadata.len().min(max_read)).unwrap_or(0);
            let mut bytes = Vec::with_capacity(initial_cap);
            let mut taken = file.take(max_read);
            let mut buf = [0u8; 8192];
            loop {
                let n = taken
                    .read(&mut buf)
                    .map_err(|error| unreadable(what, error.kind()))?;
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            Ok(bytes)
        };
        Self::from_pem(
            read(certificate_chain_path.as_ref(), "certificate")?,
            read(private_key_path.as_ref(), "private key")?,
        )
    }

    /// Structural validation only. The full parse happens when the listener
    /// starts, because rustls parsing is asynchronous in `axum-server`.
    pub fn validate(&self) -> VibexResult<()> {
        let looks_like_pem = |bytes: &[u8], marker: &str| {
            !bytes.is_empty()
                && bytes.len() <= Self::MAX_PEM_BYTES
                && std::str::from_utf8(bytes).is_ok_and(|text| text.contains(marker))
        };
        if !looks_like_pem(&self.certificate_chain_pem, "-----BEGIN CERTIFICATE-----")
            || !looks_like_pem(&self.private_key_pem, "-----BEGIN ")
            || !std::str::from_utf8(&self.private_key_pem)
                .is_ok_and(|text| text.contains("PRIVATE KEY-----"))
        {
            return Err(VibexError::validation(
                "remote_gateway_tls_identity_invalid",
                "RemoteGateway TLS identity requires a PEM certificate chain and PEM private key",
            ));
        }
        Ok(())
    }
}

/// Per-peer limits for the unauthenticated surface of a listener. The peer is
/// the connecting socket address, or the rightmost `X-Forwarded-For` hop when
/// the configuration trusts its reverse proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteGatewayPeerLimits {
    /// Requests per window to `/api/v2/info`, pairing, and ticket endpoints.
    pub unauthenticated_requests_per_window: u32,
    /// Failed authentication or pairing attempts per window before the peer is
    /// rejected with `remote_rate_limited` for the rest of the window.
    pub auth_failures_per_window: u32,
    pub window_ms: u64,
    /// Upper bound on tracked peers; the oldest window is evicted first.
    pub max_tracked_peers: usize,
}

impl Default for RemoteGatewayPeerLimits {
    fn default() -> Self {
        Self {
            unauthenticated_requests_per_window: DEFAULT_PEER_UNAUTHENTICATED_REQUESTS_PER_WINDOW,
            auth_failures_per_window: DEFAULT_PEER_AUTH_FAILURES_PER_WINDOW,
            window_ms: DEFAULT_PEER_LIMIT_WINDOW_MS,
            max_tracked_peers: DEFAULT_PEER_LIMIT_TRACKED_PEERS,
        }
    }
}

impl RemoteGatewayPeerLimits {
    pub fn validate(&self) -> VibexResult<()> {
        if self.unauthenticated_requests_per_window == 0
            || self.auth_failures_per_window == 0
            || self.window_ms == 0
            || self.window_ms > MAX_PEER_LIMIT_WINDOW_MS
            || self.max_tracked_peers == 0
        {
            return Err(VibexError::validation(
                "remote_gateway_peer_limits_invalid",
                "RemoteGateway peer limits must be positive and bounded",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct RemoteGatewayPairingRoutes {
    pub direct_candidates: Vec<RemotePairingCandidate>,
    pub relay_candidate: Option<RemotePairingCandidate>,
}

impl std::fmt::Debug for RemoteGatewayPairingRoutes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteGatewayPairingRoutes")
            .field("direct_candidate_count", &self.direct_candidates.len())
            .field("has_relay_candidate", &self.relay_candidate.is_some())
            .finish()
    }
}

impl RemoteGatewayPairingRoutes {
    fn validated(&self) -> VibexResult<Self> {
        if self.direct_candidates.len() > 8 {
            return Err(VibexError::validation(
                "remote_pairing_candidates_too_many",
                "RemoteGateway has too many advertised Direct candidates",
            ));
        }
        let direct_candidates = self
            .direct_candidates
            .iter()
            .cloned()
            .map(super::pairing_v2::validate_pairing_candidate)
            .collect::<VibexResult<Vec<_>>>()?;
        if direct_candidates.iter().any(|candidate| {
            !matches!(
                candidate.transport,
                RemotePairingTransport::Direct | RemotePairingTransport::Tailnet
            )
        }) {
            return Err(VibexError::validation(
                "remote_pairing_direct_candidate_invalid",
                "RemoteGateway Direct routes must use Direct or Tailnet transport",
            ));
        }
        let relay_candidate = self
            .relay_candidate
            .clone()
            .map(super::pairing_v2::validate_pairing_candidate)
            .transpose()?;
        if relay_candidate
            .as_ref()
            .is_some_and(|candidate| candidate.transport != RemotePairingTransport::SelfHostedRelay)
        {
            return Err(VibexError::validation(
                "remote_pairing_relay_candidate_invalid",
                "RemoteGateway Relay route must use self-hosted Relay transport",
            ));
        }
        Ok(Self {
            direct_candidates,
            relay_candidate,
        })
    }

    fn is_empty(&self) -> bool {
        self.direct_candidates.is_empty() && self.relay_candidate.is_none()
    }
}

fn create_pairing_offer_with_routes(
    connection: &vibex_db::DbConnection,
    identity: &RemoteIdentity,
    request: RemoteCreatePairingOfferRequest,
    routes: &Arc<Mutex<RemoteGatewayPairingRoutes>>,
) -> VibexResult<RemoteCreatePairingOfferResponse> {
    create_pairing_offer_with_routes_and_certificate(connection, identity, request, routes, None)
}

fn create_pairing_offer_with_routes_and_certificate(
    connection: &vibex_db::DbConnection,
    identity: &RemoteIdentity,
    mut request: RemoteCreatePairingOfferRequest,
    routes: &Arc<Mutex<RemoteGatewayPairingRoutes>>,
    pinned_tls_certificate_der: Option<String>,
) -> VibexResult<RemoteCreatePairingOfferResponse> {
    let routes = routes
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if routes.is_empty() {
        return Err(VibexError::capability(
            "remote_pairing_routes_unavailable",
            "RemoteGateway has no server-owned Direct or self-hosted Relay pairing route",
        ));
    }
    request.direct_candidates = routes.direct_candidates;
    request.relay_candidate = routes.relay_candidate;
    RemoteTrustService::create_pairing_offer_with_pinned_certificate(
        connection,
        identity,
        request,
        pinned_tls_certificate_der,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteGatewayConfig {
    pub service: RemoteServiceConfig,
    pub deployment_mode: RemoteGatewayDeploymentMode,
    pub tls_policy: RemoteGatewayTlsPolicy,
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub pairing_routes: RemoteGatewayPairingRoutes,
    pub max_connections: usize,
    pub max_in_flight_rpcs_per_connection: usize,
    pub outbound_queue_capacity: usize,
    pub ws_ticket_ttl_ms: u32,
    /// How long a connection may stay silent before the gateway sends a
    /// server-initiated liveness ping (Direct WS `Ping` or Relay `Control::Ping`).
    pub ws_keepalive_interval_ms: u64,
    /// Maximum time a connection may remain completely silent before the
    /// gateway evicts it as a dead/half-open link and marks the device offline.
    pub ws_idle_timeout_ms: u64,
    /// Required when `tls_policy` is `ServerCertificate`; ignored otherwise.
    pub tls_identity: Option<RemoteGatewayTlsIdentity>,
    /// Trust `X-Forwarded-For` from the immediate hop. Only enable behind a
    /// reverse proxy that overwrites the header; otherwise peers could evade
    /// rate limits by spoofing it.
    pub trust_forwarded_headers: bool,
    pub peer_limits: RemoteGatewayPeerLimits,
    /// What a paired client should call this runtime. The wire contract is
    /// identical either way; the kind only tells the operator whether the peer
    /// is a desktop they can also sit in front of or a headless server.
    pub server_kind: vibex_core::RemoteServerKind,
    /// Whether a live phone screen stream may cross the Relay.
    ///
    /// On by default: a reader who paired a phone to watch it expects the panel
    /// to work over whatever route is available. It can be turned off because a
    /// live stream is the one feature whose cost scales with time — a still is
    /// a few tens of kilobytes, a watched panel is that every frame — and a
    /// metered or shared Relay is exactly where someone would want to say no.
    /// Direct connections are unaffected: this governs the Relay leg only.
    pub relay_live_preview_enabled: bool,
}

impl Default for RemoteGatewayConfig {
    fn default() -> Self {
        Self {
            service: RemoteServiceConfig::loopback_disabled(),
            deployment_mode: RemoteGatewayDeploymentMode::Loopback,
            tls_policy: RemoteGatewayTlsPolicy::LoopbackHttp,
            tls_identity: None,
            trust_forwarded_headers: false,
            peer_limits: RemoteGatewayPeerLimits::default(),
            server_kind: vibex_core::RemoteServerKind::Unknown,
            allowed_hosts: vec![
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "::1".to_string(),
            ],
            allowed_origins: vec![
                "http://localhost".to_string(),
                "http://127.0.0.1".to_string(),
                "http://[::1]".to_string(),
                "https://localhost".to_string(),
                "https://127.0.0.1".to_string(),
                "https://[::1]".to_string(),
            ],
            pairing_routes: RemoteGatewayPairingRoutes::default(),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_in_flight_rpcs_per_connection: DEFAULT_MAX_IN_FLIGHT_RPCS_PER_CONNECTION,
            outbound_queue_capacity: DEFAULT_OUTBOUND_QUEUE_CAPACITY,
            ws_ticket_ttl_ms: DEFAULT_WS_TICKET_TTL_MS,
            ws_keepalive_interval_ms: DEFAULT_WS_KEEPALIVE_INTERVAL_MS,
            ws_idle_timeout_ms: DEFAULT_WS_IDLE_TIMEOUT_MS,
            relay_live_preview_enabled: true,
        }
    }
}

impl RemoteGatewayConfig {
    pub fn loopback_enabled(bind_addr: impl Into<String>) -> Self {
        let mut config = Self::default();
        config.service.enabled = true;
        config.service.bind_addr = bind_addr.into();
        if let Ok(address) = config.service.bind_addr.parse::<SocketAddr>() {
            let host = match address.ip() {
                IpAddr::V4(address) => address.to_string(),
                IpAddr::V6(address) => format!("[{address}]"),
            };
            if address.port() != 0 {
                config
                    .allowed_origins
                    .push(format!("http://{host}:{}", address.port()));
                config
                    .allowed_origins
                    .push(format!("https://{host}:{}", address.port()));
            }
        }
        config
    }

    pub fn validate(&self) -> VibexResult<SocketAddr> {
        let bind_addr = self.service.bind_addr.parse::<SocketAddr>().map_err(|_| {
            VibexError::validation(
                "remote_gateway_bind_addr_invalid",
                "RemoteGateway bind address must be an IP socket address",
            )
        })?;
        if self.max_connections == 0
            || self.max_in_flight_rpcs_per_connection == 0
            || self.outbound_queue_capacity == 0
            || self.allowed_hosts.is_empty()
            || self
                .allowed_hosts
                .iter()
                .any(|host| normalize_host(host).is_none())
        {
            return Err(VibexError::validation(
                "remote_gateway_config_invalid",
                "RemoteGateway limits and Host allowlist must be valid",
            ));
        }
        if self.ws_ticket_ttl_ms == 0 || self.ws_ticket_ttl_ms > MAX_WS_TICKET_TTL_MS {
            return Err(VibexError::validation(
                "remote_gateway_ticket_ttl_invalid",
                "RemoteGateway WS ticket TTL is invalid",
            ));
        }
        if self.ws_keepalive_interval_ms == 0
            || self.ws_idle_timeout_ms < self.ws_keepalive_interval_ms
        {
            return Err(VibexError::validation(
                "remote_gateway_keepalive_invalid",
                "RemoteGateway WS keepalive interval and idle timeout are invalid",
            ));
        }
        if self.deployment_mode == RemoteGatewayDeploymentMode::Loopback
            && !bind_addr.ip().is_loopback()
        {
            return Err(VibexError::validation(
                "remote_gateway_lan_requires_opt_in",
                "RemoteGateway requires explicit LAN mode before binding a non-loopback address",
            ));
        }
        if self.deployment_mode == RemoteGatewayDeploymentMode::Lan
            && !matches!(
                self.tls_policy,
                RemoteGatewayTlsPolicy::TrustedHttpsProxy
                    | RemoteGatewayTlsPolicy::PinnedCertificate
                    | RemoteGatewayTlsPolicy::ServerCertificate
            )
        {
            return Err(VibexError::validation(
                "remote_gateway_lan_tls_required",
                "LAN RemoteGateway requires a trusted HTTPS/WSS proxy or a pinned local certificate",
            ));
        }
        if self.deployment_mode == RemoteGatewayDeploymentMode::Public
            && !matches!(
                self.tls_policy,
                RemoteGatewayTlsPolicy::TrustedHttpsProxy
                    | RemoteGatewayTlsPolicy::ServerCertificate
            )
        {
            return Err(VibexError::validation(
                "remote_gateway_public_tls_required",
                "public RemoteGateway requires a trusted HTTPS/WSS proxy or its own server certificate",
            ));
        }
        if self.tls_policy == RemoteGatewayTlsPolicy::ServerCertificate {
            match &self.tls_identity {
                Some(identity) => identity.validate()?,
                None => {
                    return Err(VibexError::validation(
                        "remote_gateway_tls_identity_missing",
                        "the server certificate TLS policy requires a certificate chain and private key",
                    ));
                }
            }
        }
        if self.trust_forwarded_headers
            && self.tls_policy != RemoteGatewayTlsPolicy::TrustedHttpsProxy
        {
            return Err(VibexError::validation(
                "remote_gateway_forwarded_headers_require_proxy",
                "forwarded client headers are only trusted behind a trusted HTTPS proxy",
            ));
        }
        if matches!(
            self.deployment_mode,
            RemoteGatewayDeploymentMode::Lan | RemoteGatewayDeploymentMode::Public
        ) && self.tls_policy != RemoteGatewayTlsPolicy::PinnedCertificate
            && self
                .allowed_hosts
                .iter()
                .filter_map(|host| normalize_host(host))
                .any(|host| host == "localhost" || is_loopback_host(&host))
        {
            return Err(VibexError::validation(
                "remote_gateway_lan_host_allowlist_invalid",
                "LAN RemoteGateway Host allowlist must contain only explicit deployment hosts",
            ));
        }
        self.peer_limits.validate()?;
        for origin in &self.allowed_origins {
            validate_origin_value(origin)?;
        }
        let pairing_routes = self.pairing_routes.validated()?;
        if !pairing_routes.direct_candidates.is_empty() && !self.service.enabled {
            return Err(VibexError::validation(
                "remote_pairing_direct_gateway_disabled",
                "advertised Direct pairing routes require the RemoteGateway listener",
            ));
        }
        Ok(bind_addr)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteGatewayStatus {
    pub running: bool,
    pub bound_addr: Option<SocketAddr>,
    pub session_epoch: u64,
    pub active_connections: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub struct LocalLanGatewayInfo {
    pub bound_addr: SocketAddr,
    pub tls_certificate_base64: String,
}

impl std::fmt::Debug for LocalLanGatewayInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalLanGatewayInfo")
            .field("bound_addr", &self.bound_addr)
            .field(
                "has_tls_certificate",
                &!self.tls_certificate_base64.is_empty(),
            )
            .finish()
    }
}

#[derive(Clone)]
pub struct RemoteGateway {
    inner: Arc<RemoteGatewayInner>,
}

struct RemoteGatewayInner {
    config: RemoteGatewayConfig,
    config_state: RwLock<RemoteGatewayConfig>,
    /// The live Relay preview switch as the connection handlers see it.
    ///
    /// `GatewayState` snapshots the config when a connection is established, so
    /// a switch stored only there would take effect on the next connection
    /// instead of the next frame. A reader who turns the stream off expects it
    /// to stop, so the flag is shared and read per frame.
    relay_live_preview: Arc<std::sync::atomic::AtomicBool>,
    /// Server-declared live-preview policy probed from the active Relay's
    /// `/api/info` (`features.phoneLivePreview`). Kept separate from the local
    /// user preference (`relay_live_preview`) so switching back to Direct or to
    /// a self-hosted Relay restores the user's setting without overwriting it.
    relay_server_live_preview: Arc<std::sync::atomic::AtomicBool>,
    config_guard: Mutex<()>,
    dispatcher: RemoteDispatcher,
    #[cfg_attr(not(test), allow(dead_code))]
    db_path: PathBuf,
    db_pool: DbConnectionPool,
    identity_store: RemoteIdentityStore,
    lifecycle: Mutex<GatewayLifecycle>,
    lifecycle_guard: tokio::sync::Mutex<()>,
    tickets: Arc<Mutex<HashMap<String, WsTicketRecord>>>,
    registry: ConnectionRegistry,
    idempotency: Arc<Mutex<HashMap<IdempotencyCacheKey, CachedRpcResponse>>>,
    domain_events: GatewayDomainEvents,
    sidebar_invalidation: Mutex<SidebarInvalidationState>,
    pairing_routes: Arc<Mutex<RemoteGatewayPairingRoutes>>,
    lan_pairing: Arc<LanPairingCoordinator>,
    zero_config_lan_pairing: Arc<LanPairingCoordinator>,
    zero_config_lan_sessions: Arc<Mutex<HashMap<RelaySessionId, ZeroConfigLanSession>>>,
    lan_pairing_requests: Arc<Semaphore>,
    peer_limiter: Arc<PeerRateLimiter>,
    session_epoch: AtomicU64,
    /// The dispatcher's catalogue revision log; see [`crate::catalog`].
    catalog: Arc<RemoteCatalogLog>,
}

#[derive(Default)]
struct SidebarInvalidationState {
    last_emitted: Option<Instant>,
    trailing_scheduled: bool,
}

#[derive(Clone)]
struct GatewayDomainEvents {
    sender: broadcast::Sender<RemoteEventV2>,
    sequences: Arc<Mutex<HashMap<(u64, String), u64>>>,
}

impl Default for GatewayDomainEvents {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(DOMAIN_EVENT_QUEUE_CAPACITY);
        Self {
            sender,
            sequences: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl GatewayDomainEvents {
    fn subscribe(&self) -> broadcast::Receiver<RemoteEventV2> {
        self.sender.subscribe()
    }

    fn publish(
        &self,
        channel: &str,
        generation: u64,
        correlation_id: Option<CorrelationId>,
    ) -> VibexResult<()> {
        self.publish_with_payload(channel, generation, correlation_id, None)
    }

    /// Publishes one domain event, optionally carrying a typed payload.
    ///
    /// A payload is how an identity change reaches connected clients with the
    /// new value in hand: the event is the wake-up, and the payload is the
    /// fact, so a client never has to guess or reconnect to learn a rename.
    fn publish_with_payload(
        &self,
        channel: &str,
        generation: u64,
        correlation_id: Option<CorrelationId>,
        payload: Option<serde_json::Value>,
    ) -> VibexResult<()> {
        let sequence = {
            let mut sequences = self
                .sequences
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if sequences
                .keys()
                .any(|(entry_gen, _)| *entry_gen < generation)
            {
                sequences.retain(|(entry_gen, _), _| *entry_gen >= generation);
            }
            let key = (generation, channel.to_string());
            if !sequences.contains_key(&key) {
                while sequences.len() >= MAX_DOMAIN_EVENT_SEQUENCE_KEYS {
                    let Some(evict_key) = sequences
                        .iter()
                        .min_by(|((gen_a, chan_a), seq_a), ((gen_b, chan_b), seq_b)| {
                            (*gen_a, *seq_a, chan_a.as_str()).cmp(&(
                                *gen_b,
                                *seq_b,
                                chan_b.as_str(),
                            ))
                        })
                        .map(|(entry_key, _)| entry_key.clone())
                    else {
                        break;
                    };
                    sequences.remove(&evict_key);
                }
            }
            let sequence = sequences.entry(key).or_insert(0);
            *sequence = sequence.saturating_add(1).max(1);
            *sequence
        };
        let _ = self.sender.send(RemoteEventV2 {
            event_id: EventId::new(),
            channel: channel.to_string(),
            generation,
            sequence,
            correlation_id,
            payload,
            emitted_at_ms: unix_timestamp_ms(),
        });
        Ok(())
    }
}

/// Publishes the `sidebar` event for the catalogue changes recorded so far,
/// coalesced to a leading edge and one trailing edge per window.
///
/// The payload is drained from the log when the event is sent, so a trailing
/// event names everything recorded during its window, at the revision current
/// when it leaves.
fn emit_sidebar_event(inner: &Arc<RemoteGatewayInner>) {
    let now = Instant::now();
    {
        let mut state = inner
            .sidebar_invalidation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(last) = state.last_emitted {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < SIDEBAR_INVALIDATION_COALESCE_WINDOW {
                if state.trailing_scheduled {
                    return;
                }
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    state.trailing_scheduled = true;
                    let delay = SIDEBAR_INVALIDATION_COALESCE_WINDOW.saturating_sub(elapsed);
                    let inner = Arc::downgrade(inner);
                    drop(state);
                    handle.spawn(async move {
                        tokio::time::sleep(delay).await;
                        let Some(inner) = inner.upgrade() else {
                            return;
                        };
                        {
                            let mut state = inner
                                .sidebar_invalidation
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            state.trailing_scheduled = false;
                            state.last_emitted = Some(Instant::now());
                        }
                        publish_sidebar_event_now(&inner);
                    });
                    return;
                }
            }
        }
        // Leading edge (or no Tokio runtime active): emit immediately.
        state.last_emitted = Some(now);
    }
    publish_sidebar_event_now(inner);
}

fn publish_sidebar_event_now(inner: &RemoteGatewayInner) {
    let payload = serde_json::to_value(inner.catalog.take_event_payload()).ok();
    let _ = inner.domain_events.publish_with_payload(
        "sidebar",
        inner.session_epoch.load(Ordering::Acquire),
        None,
        payload,
    );
}

#[derive(Default)]
struct GatewayLifecycle {
    bound_addr: Option<SocketAddr>,
    shutdown: Option<oneshot::Sender<()>>,
    tls_handle: Option<AxumServerHandle<SocketAddr>>,
    task: Option<JoinHandle<()>>,
    zero_config_bound_addr: Option<SocketAddr>,
    zero_config_shutdown: Option<oneshot::Sender<()>>,
    zero_config_task: Option<JoinHandle<()>>,
    local_lan_info: Option<LocalLanGatewayInfo>,
    local_lan_handle: Option<AxumServerHandle<SocketAddr>>,
    local_lan_task: Option<JoinHandle<()>>,
}

impl RemoteGateway {
    pub fn new(
        config: RemoteGatewayConfig,
        dispatcher: RemoteDispatcher,
        db_path: impl Into<PathBuf>,
        identity_path: impl Into<PathBuf>,
    ) -> Self {
        let db_path = db_path.into();
        let db_pool = DbConnectionPool::new(&db_path);
        Self::with_pool(config, dispatcher, db_pool, identity_path)
    }

    pub fn with_pool(
        config: RemoteGatewayConfig,
        dispatcher: RemoteDispatcher,
        db_pool: DbConnectionPool,
        identity_path: impl Into<PathBuf>,
    ) -> Self {
        let db_path = db_pool.db_path().to_path_buf();
        let initial_config = config.clone();
        let pairing_routes = config.pairing_routes.clone();
        let catalog = dispatcher.catalog_log();
        let gateway = Self {
            inner: Arc::new(RemoteGatewayInner {
                config,
                relay_live_preview: Arc::new(std::sync::atomic::AtomicBool::new(
                    initial_config.relay_live_preview_enabled,
                )),
                relay_server_live_preview: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                config_state: RwLock::new(initial_config),
                config_guard: Mutex::new(()),
                dispatcher,
                db_path,
                db_pool,
                identity_store: RemoteIdentityStore::new(identity_path),
                lifecycle: Mutex::new(GatewayLifecycle::default()),
                lifecycle_guard: tokio::sync::Mutex::new(()),
                tickets: Arc::new(Mutex::new(HashMap::new())),
                registry: ConnectionRegistry::default(),
                idempotency: Arc::new(Mutex::new(HashMap::new())),
                domain_events: GatewayDomainEvents::default(),
                sidebar_invalidation: Mutex::new(SidebarInvalidationState::default()),
                pairing_routes: Arc::new(Mutex::new(pairing_routes)),
                lan_pairing: Arc::new(LanPairingCoordinator::default()),
                zero_config_lan_pairing: Arc::new(LanPairingCoordinator::default()),
                zero_config_lan_sessions: Arc::new(Mutex::new(HashMap::new())),
                lan_pairing_requests: Arc::new(Semaphore::new(LAN_PAIRING_MAX_CONCURRENT_REQUESTS)),
                peer_limiter: Arc::new(PeerRateLimiter::default()),
                session_epoch: AtomicU64::new(0),
                catalog: catalog.clone(),
            }),
        };
        // Every catalogue change, whoever records it (this gateway for session
        // and sidebar changes, the dispatcher for workspace mutations), reaches
        // connected clients as one coalesced `sidebar` event.
        let inner = Arc::downgrade(&gateway.inner);
        catalog.set_listener(Some(Arc::new(move || {
            if let Some(inner) = inner.upgrade() {
                emit_sidebar_event(&inner);
            }
        })));
        gateway
    }

    pub fn config(&self) -> &RemoteGatewayConfig {
        &self.inner.config
    }

    /// Returns the configuration used by the current listener epoch.  The
    /// original `config()` accessor remains for compatibility with callers
    /// that only need the construction-time defaults.
    pub fn current_config(&self) -> RemoteGatewayConfig {
        self.inner
            .config_state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn publish_provider_invalidation(&self) -> VibexResult<()> {
        self.inner.domain_events.publish(
            "provider",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
        )
    }

    pub fn publish_device_invalidation(&self) -> VibexResult<()> {
        self.inner.domain_events.publish(
            "device",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
        )
    }

    /// Broadcasts an authoritative plugin change notification over the
    /// `provider` domain channel so every paired Desktop, Mobile, and TUI
    /// client immediately syncs plugin slots, permission revocations, themes,
    /// or live settings.
    pub fn publish_plugin_invalidation(
        &self,
        event: &vibex_core::RemotePluginChangedEvent,
    ) -> VibexResult<()> {
        let payload = serde_json::to_value(event).map_err(|error| {
            VibexError::process(
                "remote_plugin_event_encode_failed",
                format!("failed to encode plugin change event: {error}"),
            )
        })?;
        self.inner.domain_events.publish_with_payload(
            "provider",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
            Some(payload),
        )
    }

    /// Tells connected clients a session's runtime selection changed outside
    /// a request they made, such as an Agent switching its own mode, so they
    /// refetch the runtime and its selection.
    pub fn publish_runtime_invalidation(&self) -> VibexResult<()> {
        self.inner.domain_events.publish(
            "runtime",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
        )
    }

    /// Publishes an updated Agent subscription quota snapshot to connected
    /// remote clients so they reflect fresh quotas without polling.
    pub fn publish_agent_quota_updated(
        &self,
        quota: &vibex_core::AgentSubscriptionQuota,
    ) -> VibexResult<()> {
        let payload = serde_json::to_value(quota).map_err(|error| {
            VibexError::process(
                "remote_agent_quota_encode_failed",
                format!("failed to encode Agent quota event: {error}"),
            )
        })?;
        self.inner.domain_events.publish_with_payload(
            "agent_quota",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
            Some(payload),
        )
    }

    /// Publishes a deduplicated Agent quota threshold notice (90%, 100%, or
    /// window reset) to connected remote clients.
    pub fn publish_agent_quota_limit_notice(
        &self,
        notice: &vibex_core::AgentQuotaLimitNotice,
    ) -> VibexResult<()> {
        let payload = serde_json::to_value(notice).map_err(|error| {
            VibexError::process(
                "remote_agent_quota_notice_encode_failed",
                format!("failed to encode Agent quota limit notice: {error}"),
            )
        })?;
        self.inner.domain_events.publish_with_payload(
            "agent_quota_notice",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
            Some(payload),
        )
    }

    /// Publishes a live [`vibex_core::BotEvent`] to connected remote clients
    /// that negotiated [`REMOTE_CAPABILITY_BOT_EVENTS_V1`] and subscribed to
    /// the `"bot"` topic.
    pub fn publish_bot_event(&self, event: &vibex_core::BotEvent) -> VibexResult<()> {
        let payload = serde_json::to_value(event).map_err(|error| {
            VibexError::process(
                "remote_bot_event_encode_failed",
                format!("failed to encode BotEvent for remote delivery: {error}"),
            )
        })?;
        self.inner.domain_events.publish_with_payload(
            "bot",
            self.inner.session_epoch.load(Ordering::Acquire),
            None,
            Some(payload),
        )
    }

    /// The Desktop shell owns sidebar ordering and placement. Connected clients
    /// refetch that projection after this notification rather than treating the
    /// event itself as a second source of sidebar state.
    ///
    /// It bumps the catalogue revision as a sidebar-projection change; session
    /// rows have their own [`Self::publish_session_catalog_changes`].
    pub fn publish_sidebar_invalidation(&self) -> VibexResult<()> {
        self.inner.catalog.record([CatalogChangeKind::Sidebar]);
        Ok(())
    }

    /// Records that these root-catalogue sessions changed or were deleted, and
    /// publishes the coalesced `sidebar` event that names them.
    ///
    /// `changed` may name a session that is not (or no longer) in the root
    /// catalogue, such as a delegated child or an archived session: a delta
    /// read reports it as removed, and a client that never held it ignores it.
    pub fn publish_session_catalog_changes(
        &self,
        changed: impl IntoIterator<Item = VibexSessionId>,
        removed: impl IntoIterator<Item = VibexSessionId>,
    ) -> VibexResult<()> {
        self.inner.catalog.record(
            changed
                .into_iter()
                .map(CatalogChangeKind::SessionUpserted)
                .chain(removed.into_iter().map(CatalogChangeKind::SessionRemoved)),
        );
        Ok(())
    }

    /// Records that the project or workspace list changed outside the remote
    /// workbench (a deletion or rename made on the host).
    pub fn publish_workspaces_changed(&self) -> VibexResult<()> {
        self.inner.catalog.record([CatalogChangeKind::Workspaces]);
        Ok(())
    }

    /// Records that catalogue changes were lost (a lagged session broadcast).
    /// Every client behind this point reads the whole catalogue next.
    pub fn publish_catalog_reset(&self) -> VibexResult<()> {
        self.inner.catalog.record([CatalogChangeKind::Reset]);
        Ok(())
    }

    /// Replace the validated Gateway configuration while the listener is
    /// stopped.  A running epoch owns an immutable router snapshot; callers
    /// must stop/restart explicitly when they need a new listener config.
    pub async fn apply_config_while_stopped(
        &self,
        mut config: RemoteGatewayConfig,
    ) -> VibexResult<()> {
        let _guard = self.inner.lifecycle_guard.lock().await;
        if self.status().running {
            return Err(VibexError::conflict(
                "remote_gateway_config_running",
                "RemoteGateway configuration can only change while stopped",
            ));
        }
        config.pairing_routes = config.pairing_routes.validated()?;
        config.validate()?;
        self.cancel_lan_pairing_if_direct_unavailable(&config.pairing_routes)?;
        let _config_guard = self
            .inner
            .config_guard
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut routes = self
            .inner
            .pairing_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut state = self
            .inner
            .config_state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *routes = config.pairing_routes.clone();
        *state = config;
        Ok(())
    }

    /// Atomically replace server-owned pairing routes without changing the
    /// inbound listener.  This is used by Relay-only mode, where the Gateway
    /// remains disabled but the trust service still needs a route candidate.
    pub fn set_pairing_routes(&self, routes: RemoteGatewayPairingRoutes) -> VibexResult<()> {
        let routes = routes.validated()?;
        self.cancel_lan_pairing_if_direct_unavailable(&routes)?;
        let _config_guard = self
            .inner
            .config_guard
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut next_config = self.current_config();
        next_config.pairing_routes = routes.clone();
        next_config.validate()?;
        let mut current = self
            .inner
            .pairing_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = self
            .inner
            .config_state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = routes;
        *config = next_config;
        Ok(())
    }

    /// Turns the Relay live-preview switch on or off without restarting the
    /// listener.
    ///
    /// The switch governs frames already in flight, so it has to be readable by
    /// the connection handler rather than baked into a config snapshot taken at
    /// handshake time: a reader who turns it off expects the next frame to be
    /// refused, not the next connection.
    pub fn set_relay_live_preview(&self, enabled: bool) -> VibexResult<()> {
        let mut state = self
            .inner
            .config_state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.relay_live_preview_enabled == enabled {
            return Ok(());
        }
        state.relay_live_preview_enabled = enabled;
        self.inner
            .relay_live_preview
            .store(enabled, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// Applies the active Relay server's live-preview capability reported by
    /// `/api/info` (`features.phoneLivePreview`).
    ///
    /// Stored separately from the local user preference so switching back to
    /// Direct or to a self-hosted Relay restores the user's choice untouched.
    pub fn set_relay_server_live_preview(&self, allowed: bool) {
        self.inner
            .relay_server_live_preview
            .store(allowed, std::sync::atomic::Ordering::Release);
    }

    /// Returns whether the currently configured Relay server permits live phone
    /// preview streams (`true` when no Relay restriction is active).
    pub fn relay_server_live_preview_allowed(&self) -> bool {
        self.inner
            .relay_server_live_preview
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn identity(&self) -> VibexResult<RemoteIdentity> {
        self.inner.identity_store.load_or_create()
    }

    pub fn pairing_routes_available(&self) -> bool {
        !self
            .inner
            .pairing_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    }

    /// Pairing routes the gateway was constructed with.
    ///
    /// Connectivity reconciliation restores these when no operator-configured
    /// publication method is enabled, so deployment-provided candidates (for
    /// example the `VIBEX_PUBLIC_HOST` direct candidate) survive startup
    /// instead of being replaced by an empty default.
    pub fn configured_pairing_routes(&self) -> RemoteGatewayPairingRoutes {
        self.inner.config.pairing_routes.clone()
    }

    pub fn create_pairing_offer(
        &self,
        request: RemoteCreatePairingOfferRequest,
    ) -> VibexResult<RemoteCreatePairingOfferResponse> {
        let connection = self.inner.db_pool.open_migrated()?;
        let identity = self.identity()?;
        create_pairing_offer_with_routes(
            &connection,
            &identity,
            request,
            &self.inner.pairing_routes,
        )
    }

    pub fn start_lan_pairing_window(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
        direct_origin: &str,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        let direct_origin = normalize_https_origin(direct_origin)?;
        let response = self.create_pairing_offer(RemoteCreatePairingOfferRequest {
            permission_level,
            ttl_ms: Some(ttl_ms),
            direct_candidates: Vec::new(),
            relay_candidate: None,
        })?;
        let offer_id = response.offer.summary.offer_id.clone();
        // A LAN advertisement carries the name the phone shows for this
        // runtime, so it publishes the same renamed name the handshake does.
        let config = self.current_config();
        let display_name = {
            let connection = self.inner.db_pool.open_migrated()?;
            gateway_server_display_name_for(&config, &connection)
        };
        match self.inner.lan_pairing.start(
            response.offer,
            &direct_origin,
            &display_name,
            unix_timestamp_ms(),
        ) {
            Ok(snapshot) => Ok(snapshot),
            Err(error) => {
                let _ = self.cancel_pairing_offer(RemoteCancelPairingOfferRequest { offer_id });
                Err(error)
            }
        }
    }

    /// Starts the pinned-certificate HTTPS/WSS Gateway used by paired devices
    /// on the local network. The certificate is deterministically bound to the
    /// Desktop identity and is accepted by mobile only after encrypted pairing.
    pub async fn start_local_lan_gateway(&self, port: u16) -> VibexResult<LocalLanGatewayInfo> {
        self.start_local_gateway(Ipv4Addr::UNSPECIFIED, port).await
    }

    /// Starts the same pinned-certificate Gateway on the loopback address, for
    /// clients running on this machine.
    ///
    /// It is one listener with one certificate and one policy — only the bind
    /// address differs — so a same-machine client authenticates exactly like a
    /// paired phone and the runtime never needs a second, plaintext surface to
    /// serve `vibex tui`. A local-network binding already covers loopback, and
    /// asking for this scope while one is up is a no-op.
    pub async fn start_local_client_gateway(&self, port: u16) -> VibexResult<LocalLanGatewayInfo> {
        self.start_local_gateway(Ipv4Addr::LOCALHOST, port).await
    }

    async fn start_local_gateway(
        &self,
        bind_addr: Ipv4Addr,
        port: u16,
    ) -> VibexResult<LocalLanGatewayInfo> {
        let _lifecycle_guard = self.inner.lifecycle_guard.lock().await;
        if let Some(info) = self.local_lan_gateway_info() {
            if info.bound_addr.ip() == bind_addr {
                return Ok(info);
            }
            // The listener is up for the other audience. Swapping the bind is a
            // restart, and it belongs here rather than at the call site: a
            // wildcard bind left in place after local-network pairing is
            // switched off is exactly the exposure the narrower scope exists to
            // drop.
            self.stop_local_lan_gateway_locked().await;
        }

        let identity = self.identity()?;
        let tls_identity = derive_local_lan_tls_identity(&identity)?;
        let listener = std::net::TcpListener::bind((bind_addr, port)).map_err(|error| {
            VibexError::process(
                "remote_local_lan_listener_bind_failed",
                "local Gateway could not bind its HTTPS listener",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        listener.set_nonblocking(true).map_err(|error| {
            VibexError::process(
                "remote_local_lan_listener_config_failed",
                "local LAN Gateway listener could not be configured",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let bound_addr = listener.local_addr().map_err(|error| {
            VibexError::process(
                "remote_local_lan_listener_addr_failed",
                "local LAN Gateway listener address is unavailable",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let route_origin = format!(
            "https://{REMOTE_LOCAL_LAN_TLS_HOSTNAME}:{}",
            bound_addr.port()
        );
        let mut config = self.current_config();
        config.service.enabled = true;
        config.service.bind_addr = bound_addr.to_string();
        config.deployment_mode = RemoteGatewayDeploymentMode::Lan;
        config.tls_policy = RemoteGatewayTlsPolicy::PinnedCertificate;
        config.allowed_hosts = vec![REMOTE_LOCAL_LAN_TLS_HOSTNAME.to_string()];
        config.allowed_origins = vec![route_origin];
        let router = self.router_with_config(config)?;
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let tls_config = RustlsConfig::from_der(
            vec![tls_identity.certificate_der],
            tls_identity.private_key_der,
        )
        .await
        .map_err(|_| {
            VibexError::process(
                "remote_local_lan_tls_config_failed",
                "local LAN Gateway TLS configuration could not be initialized",
            )
        })?;
        let handle = AxumServerHandle::new();
        let task_handle = handle.clone();
        let server = axum_server::from_tcp_rustls(listener, tls_config).map_err(|error| {
            VibexError::process(
                "remote_local_lan_listener_config_failed",
                "local LAN Gateway HTTPS server could not be initialized",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let task = tokio::spawn(async move {
            let _ = server
                .handle(task_handle)
                .serve(router.into_make_service())
                .await;
        });
        let info = LocalLanGatewayInfo {
            bound_addr,
            tls_certificate_base64: tls_identity.certificate_base64,
        };
        let mut lifecycle = self
            .inner
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        lifecycle.local_lan_info = Some(info.clone());
        lifecycle.local_lan_handle = Some(handle);
        lifecycle.local_lan_task = Some(task);
        Ok(info)
    }

    /// Base64url DER of the certificate this Gateway terminates TLS with when
    /// its policy is [`RemoteGatewayTlsPolicy::PinnedCertificate`].
    ///
    /// The value is what an operator-facing pairing link carries, and it is
    /// derived from the runtime identity, so it stays stable across restarts
    /// and for the lifetime of the home directory.
    pub fn pinned_tls_certificate_base64(&self) -> VibexResult<Option<String>> {
        if self.current_config().tls_policy != RemoteGatewayTlsPolicy::PinnedCertificate {
            return Ok(None);
        }
        let identity = self.identity()?;
        Ok(Some(crate::pinned_tls_certificate_base64(&identity)?))
    }

    pub fn local_lan_gateway_info(&self) -> Option<LocalLanGatewayInfo> {
        let lifecycle = self
            .inner
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        lifecycle
            .local_lan_task
            .as_ref()
            .is_some_and(|task| !task.is_finished())
            .then(|| lifecycle.local_lan_info.clone())
            .flatten()
    }

    pub async fn stop_local_lan_gateway(&self) {
        let _lifecycle_guard = self.inner.lifecycle_guard.lock().await;
        self.stop_local_lan_gateway_locked().await;
    }

    async fn stop_local_lan_gateway_locked(&self) {
        let (handle, task) = {
            let mut lifecycle = self
                .inner
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            lifecycle.local_lan_info = None;
            (
                lifecycle.local_lan_handle.take(),
                lifecycle.local_lan_task.take(),
            )
        };
        if let Some(handle) = handle {
            handle.graceful_shutdown(Some(Duration::from_secs(3)));
        }
        if let Some(mut task) = task
            && tokio::time::timeout(Duration::from_secs(4), &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }

    /// Starts the isolated zero-configuration LAN bootstrap listener. The
    /// listener exposes only encrypted pairing endpoints and provisions the
    /// already-running pinned-TLS local LAN Gateway as the long-term route.
    pub async fn start_zero_config_lan_pairing(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        let _lifecycle_guard = self.inner.lifecycle_guard.lock().await;
        if self.local_lan_gateway_info().is_none() {
            return Err(VibexError::capability(
                "remote_local_lan_gateway_unavailable",
                "zero-config pairing requires the local LAN Gateway",
            ));
        }
        {
            let mut lifecycle = self
                .inner
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if lifecycle
                .zero_config_task
                .as_ref()
                .is_some_and(|task| !task.is_finished())
            {
                return Err(VibexError::conflict(
                    "remote_zero_config_pairing_active",
                    "zero-config LAN pairing is already active",
                ));
            }
            lifecycle.zero_config_task = None;
            lifecycle.zero_config_shutdown = None;
            lifecycle.zero_config_bound_addr = None;
        }

        let listener = tokio::net::TcpListener::bind("0.0.0.0:0")
            .await
            .map_err(|error| {
                VibexError::process(
                    "remote_zero_config_pairing_listener_bind_failed",
                    "zero-config LAN pairing listener could not bind",
                )
                .with_diagnostic("errorKind", format!("{:?}", error.kind()))
            })?;
        let bound_addr = listener.local_addr().map_err(|error| {
            VibexError::process(
                "remote_zero_config_pairing_listener_addr_failed",
                "zero-config LAN pairing listener address is unavailable",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let router = self.zero_config_router()?;
        let offer = match self.create_zero_config_pairing_offer(permission_level, ttl_ms) {
            Ok(offer) => offer,
            Err(error) => return Err(error),
        };
        let offer_id = offer.offer.summary.offer_id.clone();
        let config = self.current_config();
        let display_name = {
            let connection = self.inner.db_pool.open_migrated()?;
            gateway_server_display_name_for(&config, &connection)
        };
        let snapshot = match self.inner.zero_config_lan_pairing.start_zero_config(
            offer.offer,
            bound_addr.port(),
            &display_name,
            unix_timestamp_ms(),
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let _ = self.cancel_pairing_offer(RemoteCancelPairingOfferRequest { offer_id });
                return Err(error);
            }
        };
        let pairing = self.inner.zero_config_lan_pairing.clone();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let terminal = async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    if pairing.snapshot(unix_timestamp_ms()).is_err() {
                        break;
                    }
                }
            };
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    tokio::select! {
                        _ = shutdown_rx => {}
                        _ = terminal => {}
                    }
                })
                .await;
        });
        {
            let mut lifecycle = self
                .inner
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            lifecycle.zero_config_bound_addr = Some(bound_addr);
            lifecycle.zero_config_shutdown = Some(shutdown_tx);
            lifecycle.zero_config_task = Some(task);
        }
        Ok(snapshot)
    }

    fn create_zero_config_pairing_offer(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<RemoteCreatePairingOfferResponse> {
        let connection = self.inner.db_pool.open_migrated()?;
        let identity = self.identity()?;
        let request = RemoteCreatePairingOfferRequest {
            permission_level,
            ttl_ms: Some(ttl_ms),
            direct_candidates: Vec::new(),
            relay_candidate: None,
        };
        let mut routes = self
            .inner
            .pairing_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let local = self.local_lan_gateway_info().ok_or_else(|| {
            VibexError::capability(
                "remote_local_lan_gateway_unavailable",
                "zero-config pairing requires the local LAN Gateway",
            )
        })?;
        let local_url = format!(
            "https://{REMOTE_LOCAL_LAN_TLS_HOSTNAME}:{}",
            local.bound_addr.port()
        );
        routes
            .direct_candidates
            .retain(|candidate| candidate.url != local_url);
        routes.direct_candidates.insert(
            0,
            RemotePairingCandidate {
                transport: RemotePairingTransport::Direct,
                url: local_url,
                relay_room_id: None,
                relay_pc_peer_id: None,
                relay_pc_public_key: None,
            },
        );
        routes.direct_candidates.truncate(8);
        let routes = Arc::new(Mutex::new(routes));
        create_pairing_offer_with_routes(&connection, &identity, request, &routes)
    }

    /// Creates a pairing offer for reciprocal LAN Bot Link pairing that
    /// prepends this gateway's reachable local-network HTTPS listener (with its
    /// pinned TLS certificate) ahead of any configured Relay fallback.
    pub fn create_reciprocal_lan_pairing_offer(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
        lan_origin: &str,
    ) -> VibexResult<RemoteCreatePairingOfferResponse> {
        let local = self.local_lan_gateway_info().ok_or_else(|| {
            VibexError::capability(
                "remote_local_lan_gateway_unavailable",
                "reciprocal LAN pairing requires the local LAN Gateway",
            )
        })?;
        let parsed = url::Url::parse(lan_origin.trim()).map_err(|_| {
            VibexError::validation(
                "remote_lan_origin_invalid",
                "reciprocal LAN pairing origin is invalid",
            )
        })?;
        let loopback_ok = !local.bound_addr.ip().is_loopback()
            || matches!(parsed.host(), Some(url::Host::Ipv4(v4)) if v4.is_loopback());
        if parsed.scheme() != "https"
            || parsed.port() != Some(local.bound_addr.port())
            || !vibex_core::url_host_is_local_network(&parsed)
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || parsed.path() != "/"
            || !loopback_ok
        {
            return Err(VibexError::validation(
                "remote_lan_origin_invalid",
                "reciprocal LAN pairing origin must match this gateway's local HTTPS listener",
            ));
        }
        let normalized_origin = parsed.origin().ascii_serialization();
        let connection = self.inner.db_pool.open_migrated()?;
        let identity = self.identity()?;
        let request = RemoteCreatePairingOfferRequest {
            permission_level,
            ttl_ms: Some(ttl_ms),
            direct_candidates: Vec::new(),
            relay_candidate: None,
        };
        let mut routes = self
            .inner
            .pairing_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        routes.direct_candidates.retain(|candidate| {
            candidate.url.trim_end_matches('/') != normalized_origin.trim_end_matches('/')
        });
        routes.direct_candidates.insert(
            0,
            RemotePairingCandidate {
                transport: RemotePairingTransport::Direct,
                url: normalized_origin,
                relay_room_id: None,
                relay_pc_peer_id: None,
                relay_pc_public_key: None,
            },
        );
        routes.direct_candidates.truncate(8);
        let routes = Arc::new(Mutex::new(routes));
        create_pairing_offer_with_routes_and_certificate(
            &connection,
            &identity,
            request,
            &routes,
            Some(local.tls_certificate_base64),
        )
    }

    pub fn zero_config_lan_pairing_window_status(
        &self,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .zero_config_lan_pairing
            .snapshot(unix_timestamp_ms())
    }

    pub fn approve_zero_config_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .zero_config_lan_pairing
            .approve(request_id, unix_timestamp_ms())
    }

    pub fn reject_zero_config_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .zero_config_lan_pairing
            .reject(request_id, unix_timestamp_ms())
    }

    pub async fn cancel_zero_config_lan_pairing(&self) -> VibexResult<()> {
        let _lifecycle_guard = self.inner.lifecycle_guard.lock().await;
        let offer_id = self.inner.zero_config_lan_pairing.active_offer_id();
        if let Some(offer_id) = offer_id.clone() {
            let cancellation = self.cancel_pairing_offer(RemoteCancelPairingOfferRequest {
                offer_id: offer_id.clone(),
            });
            let _ = self.inner.zero_config_lan_pairing.clear_offer(&offer_id);
            if let Err(error) = cancellation
                && !matches!(
                    error.code.as_str(),
                    "remote_pairing_offer_already_claimed"
                        | "remote_pairing_offer_canceled"
                        | "remote_pairing_offer_expired"
                        | "remote_pairing_offer_unknown"
                )
            {
                self.stop_zero_config_listener().await;
                return Err(error);
            }
        }
        self.stop_zero_config_listener().await;
        Ok(())
    }

    pub fn zero_config_lan_pairing_listener_addr(&self) -> Option<SocketAddr> {
        self.inner
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .zero_config_bound_addr
    }

    async fn stop_zero_config_listener(&self) {
        let (shutdown, task) = {
            let mut lifecycle = self
                .inner
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            lifecycle.zero_config_bound_addr = None;
            (
                lifecycle.zero_config_shutdown.take(),
                lifecycle.zero_config_task.take(),
            )
        };
        if let Some(shutdown) = shutdown {
            let _ = shutdown.send(());
        }
        if let Some(mut task) = task
            && tokio::time::timeout(Duration::from_secs(3), &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
        self.inner
            .zero_config_lan_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    pub fn lan_pairing_window_status(&self) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner.lan_pairing.snapshot(unix_timestamp_ms())
    }

    pub fn approve_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .lan_pairing
            .approve(request_id, unix_timestamp_ms())
    }

    pub fn reject_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .lan_pairing
            .reject(request_id, unix_timestamp_ms())
    }

    pub fn cancel_lan_pairing_window(&self) -> VibexResult<()> {
        let Some(offer_id) = self.inner.lan_pairing.active_offer_id() else {
            return Ok(());
        };
        let cancellation = self.cancel_pairing_offer(RemoteCancelPairingOfferRequest {
            offer_id: offer_id.clone(),
        });
        let _ = self.inner.lan_pairing.clear_offer(&offer_id);
        match cancellation {
            Ok(_) => Ok(()),
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "remote_pairing_offer_already_claimed"
                        | "remote_pairing_offer_canceled"
                        | "remote_pairing_offer_expired"
                        | "remote_pairing_offer_unknown"
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn cancel_lan_pairing_if_direct_unavailable(
        &self,
        routes: &RemoteGatewayPairingRoutes,
    ) -> VibexResult<()> {
        let Some(origin) = self
            .inner
            .lan_pairing
            .active_direct_origin(unix_timestamp_ms())
        else {
            return Ok(());
        };
        let still_available = routes.direct_candidates.iter().any(|candidate| {
            candidate.transport == RemotePairingTransport::Direct
                && normalize_https_origin(&candidate.url)
                    .is_ok_and(|candidate_origin| candidate_origin == origin)
        });
        if still_available {
            Ok(())
        } else {
            self.cancel_lan_pairing_window()
        }
    }

    pub fn pairing_offer_status(
        &self,
        offer_id: &RequestId,
    ) -> VibexResult<RemotePairingOfferSummary> {
        let connection = self.inner.db_pool.open_migrated()?;
        RemotePairingOfferRepository::get(&connection, offer_id)?
            .map(|record| record.summary)
            .ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "remote_pairing_offer_unknown",
                    "pairing offer is unknown",
                )
            })
    }

    pub fn cancel_pairing_offer(
        &self,
        request: RemoteCancelPairingOfferRequest,
    ) -> VibexResult<RemotePairingOfferSummary> {
        let connection = self.inner.db_pool.open_migrated()?;
        let offer_id = request.offer_id.clone();
        let summary = RemoteTrustService::cancel_pairing_offer(&connection, request)?;
        let _ = self.inner.lan_pairing.clear_offer(&offer_id);
        Ok(summary)
    }

    pub fn relay_transport_private_key(&self) -> VibexResult<[u8; 32]> {
        self.identity()?.relay_transport_private_key()
    }

    /// Claims a short-lived pairing offer on behalf of the Relay pairing-only
    /// path. The request is received only after the Relay session has been
    /// decrypted by the PC; the Relay server never sees the challenge or grant.
    pub fn relay_claim_pairing_offer(
        &self,
        request: RemoteClaimPairingOfferRequest,
    ) -> VibexResult<RemoteClaimPairingOfferResponse> {
        let connection = self.inner.db_pool.open_migrated()?;
        let offer_id = request.offer_id.clone();
        let response = RemoteTrustService::claim_pairing_offer(&connection, request)?;
        let _ = self.inner.lan_pairing.clear_offer(&offer_id);
        Ok(response)
    }

    pub fn relay_handshake_context(
        &self,
        device_id: &DeviceId,
        device_identity_public_key: &str,
        transport_endpoint: &str,
    ) -> VibexResult<RelayRemoteHandshakeContext> {
        let identity = self.identity()?;
        let connection = self.inner.db_pool.open_migrated()?;
        let device =
            vibex_db::RemoteDeviceRepository::get(&connection, device_id)?.ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "remote_device_unknown",
                    "remote device is unknown",
                )
            })?;
        if device.detail.status == vibex_core::RemoteDeviceStatus::Revoked {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_device_revoked",
                "remote device is revoked",
            ));
        }
        if device.detail.public_key.as_deref() != Some(device_identity_public_key) {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_device_identity_mismatch",
                "relay device identity does not match the paired device",
            ));
        }
        let session_epoch = self.ensure_session_epoch();
        let proof_challenge = secure_secret("relay-proof");
        let permission_context_hash = relay_permission_context_hash(
            device_id,
            device.detail.grant_revision,
            device.detail.permission_level,
            session_epoch,
        )?;
        Ok(RelayRemoteHandshakeContext {
            device_id: device_id.clone(),
            device_identity_public_key: device_identity_public_key.to_string(),
            desktop_identity_public_key: identity.public_key_base64(),
            proof_challenge,
            session_epoch,
            permission_context_hash,
            transport_endpoint: transport_endpoint.trim().to_string(),
        })
    }

    pub fn relay_server_info(
        &self,
        context: &RelayRemoteHandshakeContext,
        hello: &RemoteHello,
    ) -> VibexResult<RemoteServerInfoV2> {
        if hello.device_id != context.device_id
            || hello.device_identity_public_key != context.device_identity_public_key
            || context.session_epoch != self.ensure_session_epoch()
            || hello.transport_endpoint.as_deref() != Some(context.transport_endpoint.as_str())
            || hello.permission_context_hash.as_deref()
                != Some(context.permission_context_hash.as_str())
        {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_relay_handshake_context_mismatch",
                "relay Remote v2 handshake context did not match the client hello",
            ));
        }
        let identity = self.identity()?;
        if identity.public_key_base64() != context.desktop_identity_public_key {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_server_identity_mismatch",
                "relay Remote v2 desktop identity changed",
            ));
        }
        let connection = self.inner.db_pool.open_migrated()?;
        let device = vibex_db::RemoteDeviceRepository::get(&connection, &context.device_id)?
            .ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "remote_device_unknown",
                    "remote device is unknown",
                )
            })?;
        if device.detail.status == vibex_core::RemoteDeviceStatus::Revoked {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_device_revoked",
                "remote device is revoked",
            ));
        }
        let permission_hash = relay_permission_context_hash(
            &context.device_id,
            device.detail.grant_revision,
            device.detail.permission_level,
            context.session_epoch,
        )?;
        if permission_hash != context.permission_context_hash {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_permission_context_changed",
                "remote device permissions changed during Relay handshake",
            ));
        }
        let state = GatewayState {
            config: Arc::new(self.current_config()),
            dispatcher: self.inner.dispatcher.clone(),
            db_pool: self.inner.db_pool.clone(),
            identity,
            tickets: self.inner.tickets.clone(),
            registry: self.inner.registry.clone(),
            idempotency: self.inner.idempotency.clone(),
            domain_events: self.inner.domain_events.clone(),
            pairing_routes: self.inner.pairing_routes.clone(),
            lan_pairing: self.inner.lan_pairing.clone(),
            zero_config_lan_pairing: self.inner.zero_config_lan_pairing.clone(),
            zero_config_lan_sessions: self.inner.zero_config_lan_sessions.clone(),
            lan_pairing_requests: self.inner.lan_pairing_requests.clone(),
            peer_limiter: self.inner.peer_limiter.clone(),
            local_lan_info: self.local_lan_gateway_info(),
            session_epoch: context.session_epoch,
            relay_live_preview: Arc::clone(&self.inner.relay_live_preview),
            relay_server_live_preview: Arc::clone(&self.inner.relay_server_live_preview),
        };
        let auth = RemoteAuthContext {
            device_id: device.detail.device_id,
            display_name: device.detail.display_name,
            permission_level: device.detail.permission_level,
            device_role: device.device_role,
            authenticated_at_ms: unix_timestamp_ms(),
        };
        let ticket = WsTicketRecord {
            proof: RemoteAuthProof {
                device_id: auth.device_id.clone(),
                auth_token: String::new(),
            },
            auth: auth.clone(),
            expires_at_ms: i64::MAX,
            proof_challenge: context.proof_challenge.clone(),
            relay_authenticated: true,
            connection_auth: None,
        };
        let session_crypto = verify_hello_device_identity(&state, hello, &ticket)?;
        let selected_protocol = RemoteProtocolVersionRange::v2()
            .negotiate(hello.protocol_range)
            .ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "remote_protocol_incompatible",
                    "client and server protocol ranges are incompatible",
                )
            })?;
        Ok(RemoteServerInfoV2 {
            server_id: state.identity.server_id().to_string(),
            server_identity_public_key: state.identity.public_key_base64(),
            desktop_version: state.config.service.server_version.clone(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            selected_protocol,
            server_ephemeral_public_key: session_crypto.server_ephemeral_public_key,
            session_key_confirmation: session_crypto.session_key_confirmation,
            capabilities: relay_gateway_capabilities(),
            enabled_features: gateway_features(&state),
            device_permissions: remote_permissions_for_handshake(
                auth.permission_level,
                auth.device_role,
                &hello.capabilities,
            ),
            server_kind: state.config.server_kind,
            server_display_name: gateway_server_display_name(&state, &connection),
            device_display_name: auth.display_name.clone(),
            session_epoch: context.session_epoch,
            connection_id: RequestId::new(),
            server_time_ms: unix_timestamp_ms(),
        })
    }

    pub async fn relay_process_json(
        &self,
        context: &RelayRemoteHandshakeContext,
        message: RemoteJsonMessageV2,
        subscriptions: &Arc<Mutex<GatewaySubscriptions>>,
        authenticated_proof: Option<&RemoteAuthProof>,
        session_outbound: Option<&mpsc::Sender<RelayRemoteOutbound>>,
        attachment_tasks: &mut RelayAttachmentTasks,
    ) -> VibexResult<Vec<RemoteJsonMessageV2>> {
        let (state, ticket) = self.relay_active_state(context)?;
        state
            .registry
            .touch_relay_connection(&context.device_id, &context.proof_challenge);
        match message {
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)) => {
                let proof = hello.relay_auth.as_ref().ok_or_else(|| {
                    VibexError::new(
                        ErrorCategory::Permission,
                        "remote_relay_auth_required",
                        "relay Remote v2 hello requires an E2EE device grant",
                    )
                })?;
                if proof.device_id != context.device_id {
                    return Err(VibexError::new(
                        ErrorCategory::Permission,
                        "remote_relay_auth_mismatch",
                        "relay Remote v2 grant belongs to another device",
                    ));
                }
                let connection = self.inner.db_pool.open_migrated()?;
                let auth = RemoteTrustService::authenticate(&connection, proof.clone())?;
                // The hello's role and identity proof are verified before it
                // may change anything: a hello that fails them leaves the
                // connection with no capabilities, and the error evicts the
                // Relay session.
                let server_info = self.relay_server_info(context, &hello)?;
                subscriptions
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .apply_hello_capabilities(&hello.capabilities);
                state.registry.update_relay_device_capabilities(
                    &context.device_id,
                    &context.proof_challenge,
                    remote_device_capabilities_for_role(
                        auth.device_role,
                        hello.capabilities.clone(),
                    ),
                );
                Ok(vec![RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::ServerInfo(server_info),
                )])
            }
            RemoteJsonMessageV2::RpcRequest(mut request) => {
                let proof = self.relay_authenticated_proof(context, authenticated_proof)?;
                // See the Direct socket: the session's proof answers for a
                // request that left its own out (`connection_auth_v1`).
                request.fill_auth(proof);
                if let Some(outbound) = session_outbound {
                    let connection_auth =
                        attachment_tasks.connection_auth(&self.inner.db_pool, proof)?;
                    let outbound = if request.is_priority() {
                        outbound.clone()
                    } else {
                        attachment_tasks.bulk_or(outbound)
                    };
                    let rpcs =
                        attachment_tasks.rpcs(state.config.max_in_flight_rpcs_per_connection);
                    let permit = match rpcs.acquire(&request) {
                        Ok(permit) => permit,
                        Err(response) => {
                            return Ok(vec![RemoteJsonMessageV2::RpcResponse(response)]);
                        }
                    };
                    let state = state.clone();
                    let proof = proof.clone();
                    let device_role = ticket.auth.device_role;
                    let compressible = rpc_response_compressible(&request);
                    let chunked = subscriptions
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .chunked_responses;
                    rpcs.spawn(async move {
                        let response = Box::pin(run_rpc_isolated(
                            state,
                            proof,
                            device_role,
                            request,
                            Some(connection_auth),
                        ))
                        .await;
                        // The slot covers execution only: a session whose
                        // outbound queue is full must not keep refusing new
                        // RPCs while finished responses wait for room. The
                        // pending permit stays until the response (every
                        // chunk of it) is queued, which bounds how many can
                        // wait.
                        let _pending = permit.finish_execution();
                        for message in rpc_response_messages(response, chunked) {
                            let frame = RelayRemoteOutbound::Json {
                                message,
                                compressible,
                            };
                            if outbound.send(frame).await.is_err() {
                                break;
                            }
                        }
                    });
                    Ok(Vec::new())
                } else {
                    Ok(vec![RemoteJsonMessageV2::RpcResponse(
                        Box::pin(run_rpc_isolated(
                            state.clone(),
                            proof.clone(),
                            ticket.auth.device_role,
                            request,
                            None,
                        ))
                        .await,
                    )])
                }
            }
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Ping(ping)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                Ok(vec![RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Pong(RemotePing {
                        nonce: ping.nonce,
                        sent_at_ms: unix_timestamp_ms(),
                    }),
                )])
            }
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(_)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                Ok(Vec::new())
            }
            // The desktop's Relay writer consumes `flow_ack_v1` before the
            // frame reaches the gateway; one that gets here has nothing to do.
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::FlowAck(_)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                Ok(Vec::new())
            }
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(request)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                // A replay needs the answer on the session's outbound queue,
                // the one the pump feeds, so it can be released strictly
                // after it. The legacy bridge has no such queue: it resyncs.
                let (accepted, replay) = subscribe_with_replay(
                    &state,
                    subscriptions,
                    request,
                    &ticket.auth,
                    session_outbound.is_some(),
                )
                .await;
                let answer =
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribed(accepted));
                match (replay, session_outbound) {
                    (Some(replay), Some(outbound)) => {
                        let queued = outbound.send(RelayRemoteOutbound::reply(answer)).await;
                        replay.release();
                        queued.map_err(|_| gateway_state_error())?;
                        Ok(Vec::new())
                    }
                    _ => Ok(vec![answer]),
                }
            }
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Attach(request)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                let action = match request.kind {
                    RemoteAttachmentKind::AgentTimeline => RemoteActionClass::ReadAgentSession,
                    RemoteAttachmentKind::Terminal
                    | RemoteAttachmentKind::FileTransfer
                    | RemoteAttachmentKind::Git => RemoteActionClass::ReadProject,
                    RemoteAttachmentKind::Browser | RemoteAttachmentKind::Computer => {
                        RemoteActionClass::ReadProject
                    }
                    RemoteAttachmentKind::Phone => RemoteActionClass::ReadDeviceManagement,
                    RemoteAttachmentKind::Provider => RemoteActionClass::ReadProviderSettings,
                    RemoteAttachmentKind::Unknown => {
                        return Ok(vec![RemoteJsonMessageV2::Control(
                            RemoteControlMessageV2::ResyncRequired(RemoteResyncRequired {
                                domain: request.attachment_id,
                                generation: context.session_epoch,
                                reason: "attachment kind is not supported".to_string(),
                                authoritative_operation: "info".to_string(),
                            }),
                        )]);
                    }
                };
                authorize_live_action(&state, &ticket, action)?;
                attachment_tasks.detach(&request.attachment_id);
                let mut accepted = RemoteAttachmentAcceptedV2 {
                    attachment_id: request.attachment_id.clone(),
                    generation: context.session_epoch,
                    next_sequence: request.after_sequence.max(1),
                    snapshot_required: request.generation != context.session_epoch,
                };
                match request.kind {
                    RemoteAttachmentKind::Terminal => {
                        if let Some(outbound) = session_outbound
                            && let Some(manager) = terminal_manager(&state.dispatcher)
                            && let Ok(terminal_id) = TerminalId::parse(request.resource_id.clone())
                        {
                            let task = spawn_relay_terminal_stream(
                                manager,
                                terminal_id,
                                request.resource_id,
                                request.after_sequence,
                                context.session_epoch,
                                attachment_tasks.bulk_or(outbound),
                            );
                            attachment_tasks.insert(request.attachment_id.clone(), task)?;
                        } else {
                            accepted.snapshot_required = true;
                        }
                    }
                    RemoteAttachmentKind::FileTransfer => {
                        let (workspace_id, bytes) = prepare_file_download(
                            &state,
                            request.scope_id.as_deref(),
                            &request.resource_id,
                        )?;
                        if let Some(outbound) = session_outbound {
                            let task = spawn_relay_file_download_stream(
                                bytes,
                                workspace_id,
                                request.attachment_id.clone(),
                                context.session_epoch,
                                request.after_sequence,
                                attachment_tasks.bulk_or(outbound),
                            );
                            attachment_tasks.insert(request.attachment_id.clone(), task)?;
                        } else {
                            accepted.snapshot_required = true;
                        }
                    }
                    RemoteAttachmentKind::Browser => {
                        if let Some(outbound) = session_outbound
                            && let Some(source) = state.dispatcher.browser_source().cloned()
                            && let Ok(tab_id) =
                                vibex_core::BrowserTabId::parse(request.resource_id.clone())
                        {
                            let quality =
                                parse_browser_capture_quality(request.scope_id.as_deref());
                            match source.subscribe_frames(tab_id, quality).await {
                                Ok(rx) => {
                                    accepted.snapshot_required = false;
                                    let task = spawn_relay_browser_frame_stream(
                                        rx,
                                        request.resource_id,
                                        context.session_epoch,
                                        attachment_tasks.bulk_or(outbound),
                                    );
                                    attachment_tasks.insert(request.attachment_id.clone(), task)?;
                                }
                                Err(_) => {
                                    accepted.snapshot_required = true;
                                }
                            }
                        } else {
                            accepted.snapshot_required = true;
                        }
                    }
                    RemoteAttachmentKind::Phone => {
                        if let Some(outbound) = session_outbound
                            && let Some(source) = state.dispatcher.phone_source().cloned()
                            && !request.resource_id.trim().is_empty()
                        {
                            match source.subscribe_frames(request.resource_id.clone()).await {
                                Ok(rx) => {
                                    accepted.snapshot_required = false;
                                    let task = spawn_relay_phone_frame_stream(
                                        rx,
                                        request.resource_id,
                                        context.session_epoch,
                                        attachment_tasks.bulk_or(outbound),
                                    );
                                    attachment_tasks.insert(request.attachment_id.clone(), task)?;
                                }
                                Err(_) => {
                                    accepted.snapshot_required = true;
                                }
                            }
                        } else {
                            accepted.snapshot_required = true;
                        }
                    }
                    RemoteAttachmentKind::Computer => {
                        if let Some(outbound) = session_outbound
                            && let Some(source) = state.dispatcher.computer_source().cloned()
                        {
                            let session_id =
                                parse_computer_attachment_session(&request.resource_id);
                            match source.subscribe_frames(session_id).await {
                                Ok(rx) => {
                                    accepted.snapshot_required = false;
                                    let task = spawn_relay_computer_frame_stream(
                                        rx,
                                        request.resource_id,
                                        context.session_epoch,
                                        attachment_tasks.bulk_or(outbound),
                                    );
                                    attachment_tasks.insert(request.attachment_id.clone(), task)?;
                                }
                                Err(_) => {
                                    accepted.snapshot_required = true;
                                }
                            }
                        } else {
                            accepted.snapshot_required = true;
                        }
                    }
                    RemoteAttachmentKind::AgentTimeline
                    | RemoteAttachmentKind::Git
                    | RemoteAttachmentKind::Provider
                    | RemoteAttachmentKind::Unknown => {}
                }
                Ok(vec![RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Attached(accepted),
                )])
            }
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Detach(request)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                attachment_tasks.detach(&request.attachment_id);
                Ok(vec![RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Detached(request),
                )])
            }
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(_)) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                Ok(Vec::new())
            }
            RemoteJsonMessageV2::DeviceRpcResponse(response) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                state
                    .registry
                    .complete_device_rpc(&context.device_id, response);
                Ok(Vec::new())
            }
            RemoteJsonMessageV2::DeviceEvent(event) => {
                self.relay_authenticated_proof(context, authenticated_proof)?;
                if !ticket.auth.device_role.is_client() {
                    return Err(device_role_frame_forbidden("device events"));
                }
                state.registry.record_relay_device_event(
                    &context.device_id,
                    &context.proof_challenge,
                    event,
                );
                Ok(Vec::new())
            }
            RemoteJsonMessageV2::Control(_)
            | RemoteJsonMessageV2::RpcResponse(_)
            | RemoteJsonMessageV2::RpcResponseChunk(_)
            | RemoteJsonMessageV2::Event(_)
            | RemoteJsonMessageV2::EventBatch(_)
            | RemoteJsonMessageV2::DeviceRpcRequest(_)
            | RemoteJsonMessageV2::Unknown => Err(VibexError::validation(
                "remote_relay_frame_direction_invalid",
                "relay client sent a server-only or unknown Remote v2 frame",
            )),
        }
    }

    fn relay_authenticated_proof<'a>(
        &self,
        context: &RelayRemoteHandshakeContext,
        authenticated_proof: Option<&'a RemoteAuthProof>,
    ) -> VibexResult<&'a RemoteAuthProof> {
        let proof = authenticated_proof.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                "remote_relay_auth_required",
                "relay Remote v2 frame requires an authenticated inner session",
            )
        })?;
        if proof.device_id != context.device_id {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                "remote_relay_auth_mismatch",
                "relay Remote v2 grant belongs to another device",
            ));
        }
        let connection = self.inner.db_pool.open_migrated()?;
        RemoteTrustService::verify_active_proof(&connection, proof)?;
        Ok(proof)
    }

    pub async fn relay_process_binary(
        &self,
        context: &RelayRemoteHandshakeContext,
        encoded: &[u8],
        sequences: &mut HashMap<(String, u64), u64>,
        authenticated_proof: Option<&RemoteAuthProof>,
    ) -> VibexResult<Vec<RelayRemoteOutbound>> {
        let (state, ticket) = self.relay_active_state(context)?;
        state
            .registry
            .touch_relay_connection(&context.device_id, &context.proof_challenge);
        self.relay_authenticated_proof(context, authenticated_proof)?;
        let (outbound, mut receiver) = mpsc::channel(8);
        handle_active_binary(&state, &ticket, encoded, &outbound, sequences).await?;
        drop(outbound);
        let mut messages = Vec::new();
        while let Some(frame) = receiver.recv().await {
            if let Some(message) = relay_outbound_frame(frame) {
                messages.push(message);
            }
        }
        Ok(messages)
    }

    /// Opens the Relay outbound pump for one paired device.
    ///
    /// The returned [`GatewayEventTasks`] must outlive the session: it owns the
    /// agent event pumps that feed this device and unregisters the synthetic
    /// Relay connection when dropped. The desktop stores it on the session so
    /// that dropping a session (a device reconnecting, or the Relay link being
    /// torn down) stops the pumps and removes the stale connection immediately
    /// instead of leaving it behind in `ConnectionRegistry`.
    pub fn relay_outbound(
        &self,
        context: &RelayRemoteHandshakeContext,
        subscriptions: Arc<Mutex<GatewaySubscriptions>>,
    ) -> VibexResult<(
        mpsc::Sender<RelayRemoteOutbound>,
        mpsc::Receiver<RelayRemoteOutbound>,
        Arc<GatewayEventTasks>,
    )> {
        let (state, ticket) = self.relay_active_state(context)?;
        let (outbound, receiver) = mpsc::channel(state.config.outbound_queue_capacity);
        let (frames, mut frame_receiver) = mpsc::channel(state.config.outbound_queue_capacity);
        let connection_id = RequestId::new();
        let mut disconnect = state.registry.register_relay_with_outbound(
            connection_id.clone(),
            context.device_id.clone(),
            ticket.auth.device_role,
            frames.clone(),
            Vec::new(),
            state.config.max_connections,
            context.proof_challenge.clone(),
        )?;
        let mut event_tasks =
            spawn_gateway_events(&state, frames.clone(), subscriptions, &ticket.auth);
        event_tasks.set_relay_cleanup(state.registry.clone(), connection_id.clone());
        let gateway = self.clone();
        let context = context.clone();
        let registry = state.registry.clone();
        let keepalive_interval = Duration::from_millis(state.config.ws_keepalive_interval_ms);
        let idle_timeout = Duration::from_millis(state.config.ws_idle_timeout_ms);
        let sender = outbound.clone();
        // The caller owns the tasks; this loop only borrows them, so dropping
        // the caller's handle stops the pumps and unregisters the connection
        // even while the loop is still running. A strong clone here would keep
        // them alive exactly in the case that matters: a session the desktop
        // already dropped while the forwarding loop kept draining its channel.
        let shared_tasks = Arc::new(event_tasks);
        let loop_tasks = Arc::downgrade(&shared_tasks);
        tokio::spawn(async move {
            let mut validation = tokio::time::interval(Duration::from_millis(500));
            let keepalive_step = (keepalive_interval / 2).max(Duration::from_millis(5));
            let mut keepalive = tokio::time::interval_at(
                tokio::time::Instant::now() + keepalive_step,
                keepalive_step,
            );
            keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut last_ping_sent: Option<tokio::time::Instant> = None;
            loop {
                let message = tokio::select! {
                    _ = outbound.closed() => break,
                    changed = disconnect.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let reason = disconnect
                            .borrow()
                            .clone()
                            .unwrap_or_else(|| relay_close_reason(
                                "remote_relay_session_closed",
                                "Relay Remote v2 session closed",
                            ));
                        Some(RelayRemoteOutbound::reply(RemoteJsonMessageV2::Control(
                            RemoteControlMessageV2::Close(reason),
                        )))
                    }
                    _ = validation.tick() => match gateway.relay_active_state(&context) {
                        Ok(_) => None,
                        Err(error) => Some(RelayRemoteOutbound::reply(
                            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(
                                relay_close_reason(&error.code, &error.message),
                            )),
                        )),
                    },
                    _ = keepalive.tick() => match registry.connection_idle(&connection_id) {
                        Some(idle) if idle >= idle_timeout => Some(RelayRemoteOutbound::reply(
                            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(
                                relay_close_reason(
                                    "remote_relay_idle_timeout",
                                    "Relay peer stopped responding to keepalive probes",
                                ),
                            )),
                        )),
                        Some(idle)
                            if idle >= keepalive_interval
                                && last_ping_sent
                                    .is_none_or(|sent| sent.elapsed() >= keepalive_interval) =>
                        {
                            last_ping_sent = Some(tokio::time::Instant::now());
                            let now_ms = unix_timestamp_ms();
                            Some(RelayRemoteOutbound::reply(RemoteJsonMessageV2::Control(
                                RemoteControlMessageV2::Ping(RemotePing {
                                    nonce: now_ms.max(0) as u64,
                                    sent_at_ms: now_ms,
                                }),
                            )))
                        }
                        _ => None,
                    },
                    frame = frame_receiver.recv() => match frame {
                        Some(frame) => relay_outbound_frame(frame),
                        None => break,
                    },
                };
                if let Some(message) = message {
                    let closes = matches!(
                        message.json_message(),
                        Some(RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(
                            _
                        )))
                    );
                    if outbound.send(message).await.is_err() || closes {
                        break;
                    }
                }
            }
            if let Some(tasks) = loop_tasks.upgrade() {
                tasks.abort();
            }
            registry.unregister(&connection_id);
        });
        Ok((sender, receiver, shared_tasks))
    }

    fn with_device_reader<R>(
        &self,
        f: impl FnOnce(&DbConnection) -> VibexResult<R>,
    ) -> VibexResult<R> {
        let conn = self.inner.db_pool.open_migrated()?;
        f(&conn)
    }

    fn relay_active_state(
        &self,
        context: &RelayRemoteHandshakeContext,
    ) -> VibexResult<(GatewayState, WsTicketRecord)> {
        if context.session_epoch != self.ensure_session_epoch() {
            return Err(VibexError::conflict(
                "remote_relay_session_epoch_stale",
                "relay Remote v2 session belongs to an old desktop epoch",
            ));
        }
        let device = self
            .with_device_reader(|connection| {
                vibex_db::RemoteDeviceRepository::get(connection, &context.device_id)
            })?
            .ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "remote_device_unknown",
                    "remote device is unknown",
                )
            })?;
        if device.detail.status == vibex_core::RemoteDeviceStatus::Revoked
            || device.detail.public_key.as_deref()
                != Some(context.device_identity_public_key.as_str())
        {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                "remote_device_revoked",
                "remote device identity is no longer authorized",
            ));
        }
        let permission_hash = relay_permission_context_hash(
            &context.device_id,
            device.detail.grant_revision,
            device.detail.permission_level,
            context.session_epoch,
        )?;
        if permission_hash != context.permission_context_hash {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                "remote_permission_context_changed",
                "remote device permissions changed; establish a new Relay session",
            ));
        }
        let identity = self.identity()?;
        let auth = RemoteAuthContext {
            device_id: device.detail.device_id,
            display_name: device.detail.display_name,
            permission_level: device.detail.permission_level,
            device_role: device.device_role,
            authenticated_at_ms: unix_timestamp_ms(),
        };
        Ok((
            GatewayState {
                config: Arc::new(self.current_config()),
                dispatcher: self.inner.dispatcher.clone(),
                db_pool: self.inner.db_pool.clone(),
                identity,
                tickets: self.inner.tickets.clone(),
                registry: self.inner.registry.clone(),
                idempotency: self.inner.idempotency.clone(),
                domain_events: self.inner.domain_events.clone(),
                pairing_routes: self.inner.pairing_routes.clone(),
                lan_pairing: self.inner.lan_pairing.clone(),
                zero_config_lan_pairing: self.inner.zero_config_lan_pairing.clone(),
                zero_config_lan_sessions: self.inner.zero_config_lan_sessions.clone(),
                lan_pairing_requests: self.inner.lan_pairing_requests.clone(),
                peer_limiter: self.inner.peer_limiter.clone(),
                local_lan_info: self.local_lan_gateway_info(),
                session_epoch: context.session_epoch,
                relay_live_preview: Arc::clone(&self.inner.relay_live_preview),
                relay_server_live_preview: Arc::clone(&self.inner.relay_server_live_preview),
            },
            WsTicketRecord {
                proof: RemoteAuthProof {
                    device_id: auth.device_id.clone(),
                    auth_token: String::new(),
                },
                auth,
                expires_at_ms: i64::MAX,
                proof_challenge: context.proof_challenge.clone(),
                relay_authenticated: true,
                connection_auth: None,
            },
        ))
    }

    pub fn status(&self) -> RemoteGatewayStatus {
        let lifecycle = self
            .inner
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        RemoteGatewayStatus {
            running: lifecycle.task.is_some(),
            bound_addr: lifecycle.bound_addr,
            session_epoch: self.inner.session_epoch.load(Ordering::Acquire),
            active_connections: self.inner.registry.active_count(),
        }
    }

    pub fn router(&self) -> VibexResult<Router> {
        let config = self.current_config();
        self.router_with_config(config)
    }

    fn router_with_config(&self, config: RemoteGatewayConfig) -> VibexResult<Router> {
        config.validate()?;
        let identity = self.identity()?;
        let epoch = self.ensure_session_epoch();
        Ok(build_gateway_router(GatewayState {
            config: Arc::new(config),
            dispatcher: self.inner.dispatcher.clone(),
            db_pool: self.inner.db_pool.clone(),
            identity,
            tickets: self.inner.tickets.clone(),
            registry: self.inner.registry.clone(),
            idempotency: self.inner.idempotency.clone(),
            domain_events: self.inner.domain_events.clone(),
            pairing_routes: self.inner.pairing_routes.clone(),
            lan_pairing: self.inner.lan_pairing.clone(),
            zero_config_lan_pairing: self.inner.zero_config_lan_pairing.clone(),
            zero_config_lan_sessions: self.inner.zero_config_lan_sessions.clone(),
            lan_pairing_requests: self.inner.lan_pairing_requests.clone(),
            peer_limiter: self.inner.peer_limiter.clone(),
            local_lan_info: self.local_lan_gateway_info(),
            session_epoch: epoch,
            relay_live_preview: Arc::clone(&self.inner.relay_live_preview),
            relay_server_live_preview: Arc::clone(&self.inner.relay_server_live_preview),
        }))
    }

    fn zero_config_router(&self) -> VibexResult<Router> {
        let identity = self.identity()?;
        let epoch = self.ensure_session_epoch();
        Ok(build_zero_config_router(GatewayState {
            config: Arc::new(self.current_config()),
            dispatcher: self.inner.dispatcher.clone(),
            db_pool: self.inner.db_pool.clone(),
            identity,
            tickets: self.inner.tickets.clone(),
            registry: self.inner.registry.clone(),
            idempotency: self.inner.idempotency.clone(),
            domain_events: self.inner.domain_events.clone(),
            pairing_routes: self.inner.pairing_routes.clone(),
            lan_pairing: self.inner.lan_pairing.clone(),
            zero_config_lan_pairing: self.inner.zero_config_lan_pairing.clone(),
            zero_config_lan_sessions: self.inner.zero_config_lan_sessions.clone(),
            lan_pairing_requests: self.inner.lan_pairing_requests.clone(),
            peer_limiter: self.inner.peer_limiter.clone(),
            local_lan_info: self.local_lan_gateway_info(),
            session_epoch: epoch,
            relay_live_preview: Arc::clone(&self.inner.relay_live_preview),
            relay_server_live_preview: Arc::clone(&self.inner.relay_server_live_preview),
        }))
    }

    pub async fn start(&self) -> VibexResult<Option<SocketAddr>> {
        let _guard = self.inner.lifecycle_guard.lock().await;
        if let Some(address) = self.status().bound_addr {
            return Ok(Some(address));
        }
        let config = self.current_config();
        if !config.service.enabled {
            return Ok(None);
        }
        let bind_addr = config.validate()?;
        self.bump_session_epoch();
        let tls_policy = config.tls_policy;
        let tls_identity = config.tls_identity.clone();
        let router = self.router_with_config(config)?;
        let listener = tokio::net::TcpListener::bind(bind_addr)
            .await
            .map_err(|error| {
                VibexError::process(
                    "remote_gateway_bind_failed",
                    "RemoteGateway listener could not bind",
                )
                .with_diagnostic("errorKind", format!("{:?}", error.kind()))
            })?;
        let bound_addr = listener.local_addr().map_err(|error| {
            VibexError::process(
                "remote_gateway_local_addr_failed",
                "RemoteGateway listener address is unavailable",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        // `server_certificate` uses the operator's PEM chain; `pinned_certificate`
        // derives a deterministic self-signed certificate from the runtime
        // identity, which is what lets a local/LAN deployment run without any
        // CA. Every other policy keeps the plaintext listener: `loopback_http`
        // is loopback-only by validation, and `trusted_https_proxy` is
        // terminated by the operator's own proxy in front of it.
        let tls_config = match tls_policy {
            RemoteGatewayTlsPolicy::ServerCertificate => {
                let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
                let identity = tls_identity.ok_or_else(|| {
                    VibexError::validation(
                        "remote_gateway_tls_identity_missing",
                        "the server certificate TLS policy requires a certificate chain and private key",
                    )
                })?;
                Some(
                    RustlsConfig::from_pem(
                        identity.certificate_chain_pem,
                        identity.private_key_pem,
                    )
                    .await
                    .map_err(|_| {
                        VibexError::validation(
                            "remote_gateway_tls_identity_invalid",
                            "RemoteGateway TLS certificate chain or private key could not be parsed",
                        )
                    })?,
                )
            }
            RemoteGatewayTlsPolicy::PinnedCertificate => {
                let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
                let identity = self.identity()?;
                let derived = derive_local_lan_tls_identity(&identity)?;
                Some(
                    RustlsConfig::from_der(vec![derived.certificate_der], derived.private_key_der)
                        .await
                        .map_err(|_| {
                            VibexError::validation(
                                "remote_gateway_tls_identity_invalid",
                                "the derived pinned TLS certificate could not be parsed",
                            )
                        })?,
                )
            }
            RemoteGatewayTlsPolicy::LoopbackHttp | RemoteGatewayTlsPolicy::TrustedHttpsProxy => {
                None
            }
        };
        let (shutdown, tls_handle, task) = if let Some(tls_config) = tls_config {
            let std_listener = listener.into_std().map_err(|error| {
                VibexError::process(
                    "remote_gateway_listener_config_failed",
                    "RemoteGateway TLS listener could not be configured",
                )
                .with_diagnostic("errorKind", format!("{:?}", error.kind()))
            })?;
            let server =
                axum_server::from_tcp_rustls(std_listener, tls_config).map_err(|error| {
                    VibexError::process(
                        "remote_gateway_listener_config_failed",
                        "RemoteGateway TLS server could not be initialized",
                    )
                    .with_diagnostic("errorKind", format!("{:?}", error.kind()))
                })?;
            let handle = AxumServerHandle::new();
            let task_handle = handle.clone();
            let task = tokio::spawn(async move {
                if let Err(error) = server.handle(task_handle).serve(service).await {
                    eprintln!(
                        "vibex-remote: TLS listener stopped error_kind={:?}",
                        error.kind()
                    );
                }
            });
            (None, Some(handle), task)
        } else {
            let (shutdown_tx, shutdown_rx) = oneshot::channel();
            let task = tokio::spawn(async move {
                let _ = axum::serve(listener, service)
                    .with_graceful_shutdown(async move {
                        let _ = shutdown_rx.await;
                    })
                    .await;
            });
            (Some(shutdown_tx), None, task)
        };
        let mut lifecycle = self
            .inner
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        lifecycle.bound_addr = Some(bound_addr);
        lifecycle.shutdown = shutdown;
        lifecycle.tls_handle = tls_handle;
        lifecycle.task = Some(task);
        Ok(Some(bound_addr))
    }

    pub async fn stop(&self) -> VibexResult<()> {
        self.cancel_lan_pairing_window()?;
        self.cancel_zero_config_lan_pairing().await?;
        let _guard = self.inner.lifecycle_guard.lock().await;
        self.stop_local_lan_gateway_locked().await;
        self.inner.registry.disconnect_all(RemoteCloseReason {
            code: RemoteCloseCode::ServerShutdown,
            message: "RemoteGateway is shutting down".to_string(),
            retry: RemoteRetryClass::Reconnect,
        });
        let (shutdown, tls_handle, task) = {
            let mut lifecycle = self
                .inner
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            lifecycle.bound_addr = None;
            (
                lifecycle.shutdown.take(),
                lifecycle.tls_handle.take(),
                lifecycle.task.take(),
            )
        };
        if let Some(shutdown) = shutdown {
            let _ = shutdown.send(());
        }
        if let Some(handle) = tls_handle {
            handle.graceful_shutdown(Some(Duration::from_secs(3)));
        }
        if let Some(mut task) = task
            && tokio::time::timeout(Duration::from_secs(4), &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
        Ok(())
    }

    pub async fn restart(&self) -> VibexResult<Option<SocketAddr>> {
        self.stop().await?;
        self.start().await
    }

    pub fn disconnect_device(&self, device_id: &DeviceId) {
        self.inner.registry.disconnect_device(
            device_id,
            RemoteCloseReason {
                code: RemoteCloseCode::DeviceRevoked,
                message: "Remote device was revoked".to_string(),
                retry: RemoteRetryClass::Never,
            },
        );
    }

    /// Device ids that hold a live connection right now.
    ///
    /// Presence lives in the connection registry rather than the trust store,
    /// so a device list can show what is connected without writing anything to
    /// the database.
    pub fn connected_device_ids(&self) -> Vec<DeviceId> {
        self.inner.registry.connected_device_ids()
    }

    /// Connected devices together with their advertised capabilities and latest
    /// phone-control readiness / control-state snapshots.
    pub fn connected_device_capabilities(&self) -> Vec<ConnectedDeviceCapabilitySnapshot> {
        self.inner.registry.connected_device_capabilities()
    }

    /// Subscribes to unsolicited device-originated events (such as phone
    /// readiness changes, manual takeover/stop, or disconnect notices).
    pub fn subscribe_device_events(&self) -> broadcast::Receiver<InboundDeviceEvent> {
        self.inner.registry.subscribe_device_events()
    }

    /// Subscribes to live phone screen frames from every paired device.
    ///
    /// The receiver is lossy: a consumer that stops reading sees the oldest
    /// queued frame dropped so the device is never blocked by a panel that was
    /// closed without telling it. Callers filter by `device_id` and
    /// `stream_id`; a stream that was never started sends nothing.
    pub fn subscribe_phone_frames(&self) -> broadcast::Receiver<InboundPhoneFrame> {
        self.inner.registry.subscribe_phone_frames()
    }

    /// Sends a server-initiated Remote v2 device RPC to a connected paired
    /// device (over either Direct WebSocket or Relay) and awaits its response
    /// plus any attached `PhoneScreenFrame` binary payload.
    pub async fn call_device_rpc(
        &self,
        device_id: &DeviceId,
        request: RemoteDeviceRpcRequestV2,
    ) -> VibexResult<DeviceRpcCallOutcome> {
        let relay_live_preview = RelayLivePreviewPolicy {
            local_allowed: self.inner.relay_live_preview.load(Ordering::Acquire),
            server_allowed: self.inner.relay_server_live_preview.load(Ordering::Acquire),
        };
        self.inner
            .registry
            .call_device_rpc(device_id, request, relay_live_preview)
            .await
    }

    fn ensure_session_epoch(&self) -> u64 {
        let current = self.inner.session_epoch.load(Ordering::Acquire);
        if current != 0 {
            return current;
        }
        self.bump_session_epoch()
    }

    fn bump_session_epoch(&self) -> u64 {
        let now = u64::try_from(unix_timestamp_ms()).unwrap_or(1).max(1);
        let mut current = self.inner.session_epoch.load(Ordering::Acquire);
        loop {
            let next = now.max(current.saturating_add(1));
            match self.inner.session_epoch.compare_exchange(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return next,
                Err(observed) => current = observed,
            }
        }
    }
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum RelayRemoteOutbound {
    /// A JSON frame. `compressible`: it carries no credential, so the
    /// desktop may deflate it inside its encryption (`plaintext_deflate_v1`).
    /// The same rule as a Direct socket's `frame_deflate_v1`: events, control
    /// answers other than `ServerInfo`, and the answers to read-only RPCs
    /// outside device management ([`rpc_response_compressible`]). Everything
    /// else, every secret-bearing answer included, is sealed uncompressed.
    Json {
        message: RemoteJsonMessageV2,
        compressible: bool,
    },
    Binary(Vec<u8>),
}

impl RelayRemoteOutbound {
    /// A JSON frame that is never compressed.
    pub fn json(message: RemoteJsonMessageV2) -> Self {
        Self::Json {
            message,
            compressible: false,
        }
    }

    /// A JSON frame that carries no credential.
    pub fn compressible(message: RemoteJsonMessageV2) -> Self {
        Self::Json {
            message,
            compressible: true,
        }
    }

    /// A frame the gateway sends on its own or as a control answer (what
    /// `relay_process_json` returns): compressible when it is an event or a
    /// control answer other than `ServerInfo`. An RPC answer returned there
    /// (a refusal, or the legacy bridge's answer) is never compressed.
    pub fn reply(message: RemoteJsonMessageV2) -> Self {
        let compressible = json_message_compressible(&message);
        Self::Json {
            message,
            compressible,
        }
    }

    /// The JSON message, for a JSON frame.
    pub fn json_message(&self) -> Option<&RemoteJsonMessageV2> {
        match self {
            Self::Json { message, .. } => Some(message),
            Self::Binary(_) => None,
        }
    }

    /// Whether this frame may be compressed: a JSON frame marked so. Binary
    /// frames (terminal output, file chunks) carry no credential either.
    pub fn is_compressible(&self) -> bool {
        match self {
            Self::Json { compressible, .. } => *compressible,
            Self::Binary(_) => true,
        }
    }
}

/// A Relay session's frame for one frame the gateway queued for it, keeping
/// its compressibility. `None` for a WebSocket ping, which the Relay session
/// replaces with its own keepalive, or a frame that no longer parses.
fn relay_outbound_frame(frame: OutboundFrame) -> Option<RelayRemoteOutbound> {
    match frame {
        OutboundFrame::Text(text) => serde_json::from_str(&text)
            .ok()
            .map(RelayRemoteOutbound::json),
        OutboundFrame::Compressible(text) => serde_json::from_str(&text)
            .ok()
            .map(RelayRemoteOutbound::compressible),
        OutboundFrame::Event(body) => event_message(&body).map(RelayRemoteOutbound::compressible),
        OutboundFrame::Binary(bytes) => Some(RelayRemoteOutbound::Binary(bytes)),
        OutboundFrame::Ping(_) => None,
        OutboundFrame::Close(reason) => Some(RelayRemoteOutbound::reply(
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)),
        )),
    }
}

/// Per-session state the desktop keeps for one Relay peer: live attachment
/// streams and the RPCs in flight. Dropping it (the session ended or was
/// replaced) aborts all of them.
#[derive(Default)]
pub struct RelayAttachmentTasks {
    tasks: HashMap<String, JoinHandle<()>>,
    rpcs: Option<ConnectionRpcs>,
    /// The session's authentication, established at its first RPC and
    /// answering for every RPC after it; see `connection_auth`.
    connection_auth: Option<ConnectionAuth>,
    /// Where bulk traffic goes when the desktop's Relay writer keeps it apart
    /// from everything else; see [`RelayAttachmentTasks::set_bulk_outbound`].
    bulk_outbound: Option<mpsc::Sender<RelayRemoteOutbound>>,
}

impl std::fmt::Debug for RelayAttachmentTasks {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RelayAttachmentTasks")
            .field("active_tasks", &self.tasks.len())
            .field(
                "in_flight_rpcs",
                &self.rpcs.as_ref().map_or(0, ConnectionRpcs::in_flight),
            )
            .finish()
    }
}

impl RelayAttachmentTasks {
    /// Sends this session's bulk traffic on `sender` instead of the session
    /// outbound: the responses to RPCs that are not
    /// [`RemoteRpcRequestV2::is_priority`], and binary attachment streams
    /// (terminal output, file downloads). Interactive responses, events,
    /// keepalives and `Close` stay on the session outbound.
    ///
    /// A Relay writer that paces a slow device can then stop reading bulk
    /// traffic when too much of it waits, and the producers block on this
    /// channel (a background RPC keeps its pending slot until its response
    /// is queued), while the session outbound is always read: nothing urgent
    /// ever waits behind a backlog of bulk frames.
    pub fn set_bulk_outbound(&mut self, sender: mpsc::Sender<RelayRemoteOutbound>) {
        self.bulk_outbound = Some(sender);
    }

    /// The channel for bulk traffic: the one set by
    /// [`Self::set_bulk_outbound`], else the session outbound.
    fn bulk_or(
        &self,
        session_outbound: &mpsc::Sender<RelayRemoteOutbound>,
    ) -> mpsc::Sender<RelayRemoteOutbound> {
        self.bulk_outbound
            .clone()
            .unwrap_or_else(|| session_outbound.clone())
    }

    /// The session's connection context for `proof`, established from the
    /// store the first time. A context that was rejected stays rejected: it
    /// answers every later RPC with its error until the session is replaced,
    /// rather than being re-established over a grant that changed under it.
    fn connection_auth(
        &mut self,
        db_pool: &DbConnectionPool,
        proof: &RemoteAuthProof,
    ) -> VibexResult<ConnectionAuth> {
        if let Some(existing) = &self.connection_auth
            && existing.matches(proof)
        {
            return Ok(existing.clone());
        }
        let connection = db_pool.open_migrated()?;
        let established = ConnectionAuth::establish_with_pool(&connection, db_pool.clone(), proof)?;
        if let Some(previous) = self.connection_auth.replace(established.clone()) {
            flush_connection_auth_in_background(previous);
        }
        Ok(established)
    }

    fn rpcs(&mut self, max_in_flight: usize) -> &mut ConnectionRpcs {
        self.rpcs
            .get_or_insert_with(|| ConnectionRpcs::new(max_in_flight))
    }

    fn insert(&mut self, attachment_id: String, task: JoinHandle<()>) -> VibexResult<()> {
        self.tasks.retain(|_, task| !task.is_finished());
        if self.tasks.len() >= MAX_RELAY_ATTACHMENT_TASKS {
            task.abort();
            return Err(VibexError::capability(
                "remote_attachment_limit",
                "remote attachment task limit was reached",
            ));
        }
        if let Some(previous) = self.tasks.insert(attachment_id, task) {
            previous.abort();
        }
        Ok(())
    }

    fn detach(&mut self, attachment_id: &str) {
        if let Some(task) = self.tasks.remove(attachment_id) {
            task.abort();
        }
    }
}

impl Drop for RelayAttachmentTasks {
    fn drop(&mut self) {
        for (_, task) in self.tasks.drain() {
            task.abort();
        }
        if let Some(connection_auth) = self.connection_auth.take() {
            flush_connection_auth_in_background(connection_auth);
        }
    }
}

/// Writes a closing connection's pending read audits and last activity off
/// the async workers when a runtime is available, inline otherwise.
fn flush_connection_auth_in_background(connection_auth: ConnectionAuth) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn_blocking(move || {
                let _ = connection_auth.flush();
            });
        }
        Err(_) => {
            let _ = connection_auth.flush();
        }
    }
}

fn relay_close_reason(code: &str, message: &str) -> RemoteCloseReason {
    let revoked = matches!(
        code,
        "remote_device_revoked"
            | "remote_device_unknown"
            | "remote_device_identity_mismatch"
            | "remote_permission_context_changed"
    );
    RemoteCloseReason {
        code: if revoked {
            RemoteCloseCode::DeviceRevoked
        } else {
            RemoteCloseCode::PolicyViolation
        },
        message: message.to_string(),
        retry: if revoked {
            RemoteRetryClass::Never
        } else {
            RemoteRetryClass::Reconnect
        },
    }
}

impl Drop for RemoteGatewayInner {
    fn drop(&mut self) {
        if let Ok(lifecycle) = self.lifecycle.get_mut()
            && let Some(task) = lifecycle.task.take()
        {
            task.abort();
        }
        if let Ok(lifecycle) = self.lifecycle.get_mut()
            && let Some(task) = lifecycle.zero_config_task.take()
        {
            task.abort();
        }
        if let Ok(lifecycle) = self.lifecycle.get_mut()
            && let Some(task) = lifecycle.local_lan_task.take()
        {
            task.abort();
        }
    }
}

#[derive(Clone)]
struct GatewayState {
    config: Arc<RemoteGatewayConfig>,
    dispatcher: RemoteDispatcher,
    db_pool: DbConnectionPool,
    identity: RemoteIdentity,
    tickets: Arc<Mutex<HashMap<String, WsTicketRecord>>>,
    registry: ConnectionRegistry,
    idempotency: Arc<Mutex<HashMap<IdempotencyCacheKey, CachedRpcResponse>>>,
    domain_events: GatewayDomainEvents,
    pairing_routes: Arc<Mutex<RemoteGatewayPairingRoutes>>,
    lan_pairing: Arc<LanPairingCoordinator>,
    zero_config_lan_pairing: Arc<LanPairingCoordinator>,
    zero_config_lan_sessions: Arc<Mutex<HashMap<RelaySessionId, ZeroConfigLanSession>>>,
    lan_pairing_requests: Arc<Semaphore>,
    peer_limiter: Arc<PeerRateLimiter>,
    local_lan_info: Option<LocalLanGatewayInfo>,
    session_epoch: u64,
    /// Shared with the gateway so the Relay preview switch applies to frames
    /// already in flight, not only to the next connection.
    relay_live_preview: Arc<std::sync::atomic::AtomicBool>,
    /// Shared with the gateway so Relay server policy from `/api/info` applies
    /// immediately to both outgoing `stream_start` RPCs and incoming frames.
    relay_server_live_preview: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, Clone, Copy)]
struct RelayLivePreviewPolicy {
    local_allowed: bool,
    server_allowed: bool,
}

const RELAY_LIVE_PREVIEW_MAX_FPS: u64 = 2;
const RELAY_LIVE_PREVIEW_MAX_WIDTH: u64 = 360;
const RELAY_LIVE_PREVIEW_MAX_JPEG_QUALITY: u64 = 45;

/// Steps down live-preview stream parameters when crossing the Relay so a slow
/// PC downlink cannot saturate the Relay queue and starve control RPCs.
fn clamp_relay_stream_start_params(params: &mut Option<JsonValue>) {
    let mut map = match params.take() {
        Some(JsonValue::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    let fps = map
        .get("fps")
        .and_then(JsonValue::as_u64)
        .map(|v| v.clamp(1, RELAY_LIVE_PREVIEW_MAX_FPS))
        .unwrap_or(RELAY_LIVE_PREVIEW_MAX_FPS);
    let max_width = map
        .get("max_width")
        .and_then(JsonValue::as_u64)
        .map(|v| v.clamp(240, RELAY_LIVE_PREVIEW_MAX_WIDTH))
        .unwrap_or(RELAY_LIVE_PREVIEW_MAX_WIDTH);
    let jpeg_quality = map
        .get("jpeg_quality")
        .and_then(JsonValue::as_u64)
        .map(|v| v.clamp(30, RELAY_LIVE_PREVIEW_MAX_JPEG_QUALITY))
        .unwrap_or(RELAY_LIVE_PREVIEW_MAX_JPEG_QUALITY);
    map.insert("fps".to_string(), JsonValue::from(fps));
    map.insert("max_width".to_string(), JsonValue::from(max_width));
    map.insert("jpeg_quality".to_string(), JsonValue::from(jpeg_quality));
    *params = Some(JsonValue::Object(map));
}

/// Rate-limit identity of the current request, inserted by the security
/// perimeter so authentication handlers can record failures for the peer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PeerKey(String);

#[derive(Debug, Default)]
struct PeerWindow {
    window_started_at_ms: i64,
    requests: u32,
    auth_failures: u32,
    last_seen_at_ms: i64,
}

/// Fixed-window per-peer limiter shared by every listener epoch of a Gateway.
/// It is intentionally simple: one window per peer, bounded map, no
/// allocation on the authenticated RPC path.
#[derive(Debug, Default)]
struct PeerRateLimiter {
    windows: Mutex<HashMap<String, PeerWindow>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeerLimitDecision {
    Allowed,
    Limited { retry_after_ms: u64 },
}

impl PeerRateLimiter {
    fn with_window<T>(
        &self,
        peer: &str,
        limits: &RemoteGatewayPeerLimits,
        now_ms: i64,
        apply: impl FnOnce(&mut PeerWindow) -> T,
    ) -> T {
        let mut windows = self
            .windows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let window_ms = i64::try_from(limits.window_ms).unwrap_or(i64::MAX);
        if !windows.contains_key(peer) && windows.len() >= limits.max_tracked_peers {
            // Evict expired windows first, then the least recently seen peer.
            windows
                .retain(|_, window| now_ms.saturating_sub(window.window_started_at_ms) < window_ms);
            if windows.len() >= limits.max_tracked_peers
                && let Some(oldest) = windows
                    .iter()
                    .min_by_key(|(_, window)| window.last_seen_at_ms)
                    .map(|(key, _)| key.clone())
            {
                windows.remove(&oldest);
            }
        }
        let window = windows.entry(peer.to_string()).or_default();
        if now_ms.saturating_sub(window.window_started_at_ms) >= window_ms {
            *window = PeerWindow {
                window_started_at_ms: now_ms,
                ..PeerWindow::default()
            };
        }
        window.last_seen_at_ms = now_ms;
        apply(window)
    }

    fn retry_after(window: &PeerWindow, limits: &RemoteGatewayPeerLimits, now_ms: i64) -> u64 {
        let elapsed =
            u64::try_from(now_ms.saturating_sub(window.window_started_at_ms)).unwrap_or_default();
        limits.window_ms.saturating_sub(elapsed).max(1)
    }

    /// Counts one unauthenticated request and rejects the peer once it exceeds
    /// its request budget or has already exhausted its authentication budget.
    fn check_unauthenticated_request(
        &self,
        peer: &str,
        limits: &RemoteGatewayPeerLimits,
        now_ms: i64,
    ) -> PeerLimitDecision {
        self.with_window(peer, limits, now_ms, |window| {
            if window.auth_failures >= limits.auth_failures_per_window {
                return PeerLimitDecision::Limited {
                    retry_after_ms: Self::retry_after(window, limits, now_ms),
                };
            }
            window.requests = window.requests.saturating_add(1);
            if window.requests > limits.unauthenticated_requests_per_window {
                PeerLimitDecision::Limited {
                    retry_after_ms: Self::retry_after(window, limits, now_ms),
                }
            } else {
                PeerLimitDecision::Allowed
            }
        })
    }

    /// Whether the peer may still attempt authentication in this window.
    fn check_auth_attempt(
        &self,
        peer: &str,
        limits: &RemoteGatewayPeerLimits,
        now_ms: i64,
    ) -> PeerLimitDecision {
        self.with_window(peer, limits, now_ms, |window| {
            if window.auth_failures >= limits.auth_failures_per_window {
                PeerLimitDecision::Limited {
                    retry_after_ms: Self::retry_after(window, limits, now_ms),
                }
            } else {
                PeerLimitDecision::Allowed
            }
        })
    }

    fn record_auth_failure(&self, peer: &str, limits: &RemoteGatewayPeerLimits, now_ms: i64) {
        self.with_window(peer, limits, now_ms, |window| {
            window.auth_failures = window.auth_failures.saturating_add(1);
        });
    }

    #[cfg(test)]
    fn tracked_peers(&self) -> usize {
        self.windows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

fn parse_forwarded_entry(value: &str) -> Option<IpAddr> {
    let value = value.trim();
    if value.is_empty() || value.len() > 64 {
        return None;
    }
    if let Ok(ip) = value.parse::<IpAddr>() {
        return Some(ip);
    }
    // `host:port` is not what the header is specified to carry, but a proxy
    // that emits it should not silently disable the limit for that request.
    value.parse::<SocketAddr>().ok().map(|addr| addr.ip())
}

fn peer_key_for_request(config: &RemoteGatewayConfig, request: &Request<Body>) -> PeerKey {
    // Only the immediate reverse proxy's entry is trustworthy, which is the
    // rightmost hop whether the proxy appends or replaces the header.
    if config.trust_forwarded_headers
        && let Some(forwarded) = request
            .headers()
            .get_all("x-forwarded-for")
            .iter()
            .next_back()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.rsplit(',').next())
            .and_then(parse_forwarded_entry)
    {
        return PeerKey(forwarded.to_string());
    }
    request
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|info| PeerKey(info.0.ip().to_string()))
        .unwrap_or_else(|| PeerKey("unknown".to_string()))
}

fn rate_limited_response(retry_after_ms: u64) -> Response {
    let error = RemoteProtocolError {
        error: VibexError::new(
            ErrorCategory::Remote,
            "remote_rate_limited",
            "RemoteGateway rejected the request because the peer exceeded its rate limit",
        ),
        retryable: true,
        retry_after_ms: Some(u32::try_from(retry_after_ms).unwrap_or(u32::MAX)),
    };
    let mut response = (StatusCode::TOO_MANY_REQUESTS, Json(error)).into_response();
    if let Ok(value) = HeaderValue::from_str(&retry_after_ms.div_ceil(1000).max(1).to_string()) {
        response.headers_mut().insert(RETRY_AFTER, value);
    }
    response
}

#[derive(Clone)]
struct WsTicketRecord {
    proof: RemoteAuthProof,
    auth: RemoteAuthContext,
    expires_at_ms: i64,
    proof_challenge: String,
    relay_authenticated: bool,
    /// Set once a Direct socket has completed its hello. Live frames and
    /// RPCs on the socket are then checked against it instead of
    /// authenticating again; see `connection_auth`.
    connection_auth: Option<ConnectionAuth>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct IdempotencyCacheKey {
    device_id: DeviceId,
    key: String,
}

#[derive(Clone)]
struct CachedRpcResponse {
    response: RemoteRpcResponseV2,
    created_at_ms: i64,
    grant_revision: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConnectedDeviceCapabilitySnapshot {
    pub device_id: DeviceId,
    pub capabilities: Vec<String>,
    pub readiness: Option<JsonValue>,
    pub control_state: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceRpcCallOutcome {
    pub response: RemoteDeviceRpcResponseV2,
    pub frame: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundDeviceEvent {
    pub device_id: DeviceId,
    pub event: RemoteDeviceEventV2,
}

struct PendingDeviceRpc {
    device_id: DeviceId,
    connection_id: RequestId,
    tx: oneshot::Sender<VibexResult<DeviceRpcCallOutcome>>,
    attached_frame: Option<Vec<u8>>,
}

#[derive(Clone)]
struct ConnectionRegistry {
    connections: Arc<Mutex<HashMap<RequestId, ActiveConnection>>>,
    pending_device_rpcs: Arc<Mutex<HashMap<String, PendingDeviceRpc>>>,
    next_registration_seq: Arc<AtomicU64>,
    device_events: broadcast::Sender<InboundDeviceEvent>,
    /// Live phone screen frames, fanned out to whoever is watching.
    ///
    /// A watched stream is lossy on purpose: when a consumer falls behind, the
    /// newest picture is the only one worth having, so the oldest queued frame
    /// is dropped rather than the sender being blocked. Nothing here is part of
    /// the transcript; a dropped frame costs one stale picture, not a fact.
    phone_frames: broadcast::Sender<InboundPhoneFrame>,
}

/// One live phone screen frame as it arrives from a paired device.
#[derive(Debug, Clone, PartialEq)]
pub struct InboundPhoneFrame {
    pub device_id: DeviceId,
    /// The device-side stream this frame belongs to.
    pub stream_id: String,
    pub sequence: u64,
    pub jpeg: Vec<u8>,
    /// The frame's own metadata, when the device sent any as JSON.
    pub meta: Option<JsonValue>,
    pub received_at_ms: i64,
}

impl Default for ConnectionRegistry {
    fn default() -> Self {
        let (device_events, _) = broadcast::channel(128);
        // Deep enough to absorb a slow repaint at 8 fps, shallow enough that a
        // consumer that stopped reading holds only a fraction of a second of
        // stale pictures.
        let (phone_frames, _) = broadcast::channel(8);
        Self {
            connections: Arc::new(Mutex::new(HashMap::new())),
            pending_device_rpcs: Arc::new(Mutex::new(HashMap::new())),
            next_registration_seq: Arc::new(AtomicU64::new(1)),
            device_events,
            phone_frames,
        }
    }
}

struct ActiveConnection {
    device_id: DeviceId,
    /// The stored role of the device this connection speaks for. It decides
    /// which reverse device RPC namespaces may route here and whether phone
    /// events from the connection are honoured.
    device_role: RemoteDeviceRole,
    disconnect: watch::Sender<Option<RemoteCloseReason>>,
    outbound: mpsc::Sender<OutboundFrame>,
    capabilities: Vec<String>,
    readiness: Option<JsonValue>,
    control_state: Option<String>,
    relay: bool,
    relay_session_key: Option<String>,
    registered_seq: u64,
    updated_at_ms: i64,
    last_activity: tokio::time::Instant,
}

impl ConnectionRegistry {
    #[cfg_attr(not(test), allow(dead_code))]
    fn register(
        &self,
        connection_id: RequestId,
        device_id: DeviceId,
        max_connections: usize,
    ) -> VibexResult<watch::Receiver<Option<RemoteCloseReason>>> {
        let (outbound, _rx) = mpsc::channel(1);
        self.register_with_outbound(
            connection_id,
            device_id,
            RemoteDeviceRole::Client,
            outbound,
            Vec::new(),
            max_connections,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_with_outbound(
        &self,
        connection_id: RequestId,
        device_id: DeviceId,
        device_role: RemoteDeviceRole,
        outbound: mpsc::Sender<OutboundFrame>,
        capabilities: Vec<String>,
        max_connections: usize,
        relay: bool,
    ) -> VibexResult<watch::Receiver<Option<RemoteCloseReason>>> {
        self.register_connection(
            connection_id,
            device_id,
            device_role,
            outbound,
            capabilities,
            max_connections,
            relay,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_relay_with_outbound(
        &self,
        connection_id: RequestId,
        device_id: DeviceId,
        device_role: RemoteDeviceRole,
        outbound: mpsc::Sender<OutboundFrame>,
        capabilities: Vec<String>,
        max_connections: usize,
        relay_session_key: String,
    ) -> VibexResult<watch::Receiver<Option<RemoteCloseReason>>> {
        self.register_connection(
            connection_id,
            device_id,
            device_role,
            outbound,
            capabilities,
            max_connections,
            true,
            Some(relay_session_key),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_connection(
        &self,
        connection_id: RequestId,
        device_id: DeviceId,
        device_role: RemoteDeviceRole,
        outbound: mpsc::Sender<OutboundFrame>,
        capabilities: Vec<String>,
        max_connections: usize,
        relay: bool,
        relay_session_key: Option<String>,
    ) -> VibexResult<watch::Receiver<Option<RemoteCloseReason>>> {
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if connections.len() >= max_connections {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_gateway_connection_limit",
                "RemoteGateway connection limit was reached",
            ));
        }
        let (disconnect, receiver) = watch::channel(None);
        let registered_seq = self.next_registration_seq.fetch_add(1, Ordering::Relaxed);
        connections.insert(
            connection_id,
            ActiveConnection {
                device_id,
                device_role,
                disconnect,
                outbound,
                capabilities,
                readiness: None,
                control_state: None,
                relay,
                relay_session_key,
                registered_seq,
                updated_at_ms: unix_timestamp_ms(),
                last_activity: tokio::time::Instant::now(),
            },
        );
        Ok(receiver)
    }

    fn touch_connection(&self, connection_id: &RequestId) {
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(connection) = connections.get_mut(connection_id) {
            connection.last_activity = tokio::time::Instant::now();
        }
    }

    fn touch_relay_connection(&self, device_id: &DeviceId, relay_session_key: &str) {
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = tokio::time::Instant::now();
        for connection in connections.values_mut() {
            if connection.relay
                && &connection.device_id == device_id
                && connection.relay_session_key.as_deref() == Some(relay_session_key)
            {
                connection.last_activity = now;
            }
        }
    }

    fn connection_idle(&self, connection_id: &RequestId) -> Option<Duration> {
        self.connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(connection_id)
            .map(|connection| connection.last_activity.elapsed())
    }

    fn update_relay_device_capabilities(
        &self,
        device_id: &DeviceId,
        relay_session_key: &str,
        capabilities: Vec<String>,
    ) {
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = unix_timestamp_ms();
        for connection in connections.values_mut() {
            if connection.relay
                && &connection.device_id == device_id
                && connection.relay_session_key.as_deref() == Some(relay_session_key)
            {
                connection.capabilities = capabilities.clone();
                connection.updated_at_ms = now;
            }
        }
    }

    fn unregister(&self, connection_id: &RequestId) {
        let removed = {
            let mut connections = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            connections.remove(connection_id).map(|conn| {
                let still_connected = connections
                    .values()
                    .any(|other| other.device_id == conn.device_id);
                (conn.device_id, still_connected)
            })
        };

        let Some((device_id, still_connected)) = removed else {
            return;
        };

        let failed = {
            let mut pending = self
                .pending_device_rpcs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let keys: Vec<String> = pending
                .iter()
                .filter(|(_, item)| {
                    &item.connection_id == connection_id
                        || (!still_connected && item.device_id == device_id)
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|key| pending.remove(&key))
                .collect::<Vec<_>>()
        };
        for item in failed {
            let _ = item.tx.send(Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_device_disconnected",
                "paired device disconnected while a device RPC was in flight",
            )));
        }

        if !still_connected {
            let _ = self.device_events.send(InboundDeviceEvent {
                device_id,
                event: RemoteDeviceEventV2::new("phone.device_disconnected", None),
            });
        }
    }

    fn record_device_event(&self, device_id: &DeviceId, event: RemoteDeviceEventV2) {
        self.record_device_event_scoped(device_id, None, event);
    }

    fn record_relay_device_event(
        &self,
        device_id: &DeviceId,
        relay_session_key: &str,
        event: RemoteDeviceEventV2,
    ) {
        self.record_device_event_scoped(device_id, Some(relay_session_key), event);
    }

    fn record_device_event_scoped(
        &self,
        device_id: &DeviceId,
        relay_session_key: Option<&str>,
        event: RemoteDeviceEventV2,
    ) {
        // Device events are the phone's channel. A device paired with any
        // other role neither changes what its connections advertise nor
        // reaches the runtime's phone tooling through one.
        let mut from_non_client = false;
        {
            let mut connections = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = unix_timestamp_ms();
            for connection in connections.values_mut() {
                if &connection.device_id != device_id {
                    continue;
                }
                if let Some(session_key) = relay_session_key
                    && (!connection.relay
                        || connection.relay_session_key.as_deref() != Some(session_key))
                {
                    continue;
                }
                if !connection.device_role.is_client() {
                    from_non_client = true;
                    continue;
                }
                connection.updated_at_ms = now;
                match event.kind.as_str() {
                    "phone.readiness_changed" => {
                        if let Some(payload) = &event.payload {
                            connection.readiness = Some(payload.clone());
                            if let Some(ready) = payload.get("ready").and_then(JsonValue::as_bool) {
                                let has_cap = connection
                                    .capabilities
                                    .iter()
                                    .any(|cap| cap == REMOTE_CAPABILITY_ANDROID_VSCREEN_V1);
                                if ready && !has_cap {
                                    connection
                                        .capabilities
                                        .push(REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string());
                                } else if !ready && has_cap {
                                    connection
                                        .capabilities
                                        .retain(|cap| cap != REMOTE_CAPABILITY_ANDROID_VSCREEN_V1);
                                }
                            }
                            if let Some(state) = payload
                                .get("control_state")
                                .or_else(|| payload.get("controlState"))
                                .and_then(JsonValue::as_str)
                            {
                                connection.control_state = Some(state.to_string());
                            }
                        }
                    }
                    "phone.control_state_changed" => {
                        if let Some(state) = event
                            .payload
                            .as_ref()
                            .and_then(|p| p.get("control_state").or_else(|| p.get("controlState")))
                            .and_then(JsonValue::as_str)
                        {
                            connection.control_state = Some(state.to_string());
                        }
                    }
                    "phone.display_closed" => {
                        connection.control_state = Some("idle".to_string());
                    }
                    _ => {}
                }
            }
        }
        if from_non_client {
            return;
        }
        let _ = self.device_events.send(InboundDeviceEvent {
            device_id: device_id.clone(),
            event,
        });
    }

    fn attach_device_frame(
        &self,
        device_id: &DeviceId,
        request_id: &RequestId,
        payload: Vec<u8>,
    ) -> bool {
        let mut pending = self
            .pending_device_rpcs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = pending.get_mut(request_id.as_str()) else {
            return false;
        };
        if &entry.device_id != device_id {
            return false;
        }
        entry.attached_frame = Some(payload);
        true
    }

    fn complete_device_rpc(&self, device_id: &DeviceId, response: RemoteDeviceRpcResponseV2) {
        let entry = {
            let mut pending = self
                .pending_device_rpcs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let matches_device = pending
                .get(response.request_id.as_str())
                .is_some_and(|item| &item.device_id == device_id);
            if !matches_device {
                return;
            }
            pending.remove(response.request_id.as_str())
        };
        if let Some(entry) = entry {
            let _ = entry.tx.send(Ok(DeviceRpcCallOutcome {
                response,
                frame: entry.attached_frame,
            }));
        }
    }

    async fn call_device_rpc(
        &self,
        device_id: &DeviceId,
        mut request: RemoteDeviceRpcRequestV2,
        relay_live_preview: RelayLivePreviewPolicy,
    ) -> VibexResult<DeviceRpcCallOutcome> {
        let (connection_id, outbound, is_relay) = {
            struct Candidate {
                rank: (u8, tokio::time::Instant, u64),
                connection_id: RequestId,
                outbound: mpsc::Sender<OutboundFrame>,
                is_relay: bool,
            }

            // A device may hold several connections (Direct and Relay, or a
            // reconnect overlapping its old socket), and not all of them need
            // advertise the same capabilities. The method's namespace names the
            // capability that can answer it; a connection carrying it wins,
            // then Direct over Relay, then the most recently active.
            //
            // Before any of that, the namespace names the one role that may
            // answer it: `device.exec.*` goes to compute workers only, and
            // everything else (the phone's namespace included) to clients
            // only, whatever a connection advertises.
            let requirement = remote_device_rpc_capability_requirement(&request.method);
            let target_role = remote_device_rpc_target_role(&request.method);
            let connections = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut best: Option<Candidate> = None;
            let mut device_connected = false;
            for (conn_id, conn) in connections.iter() {
                if &conn.device_id != device_id || conn.outbound.is_closed() {
                    continue;
                }
                device_connected = true;
                if conn.device_role != target_role {
                    continue;
                }
                let has_capability = requirement.is_some_and(|requirement| {
                    conn.capabilities
                        .iter()
                        .any(|cap| cap == requirement.capability)
                });
                if requirement.is_some_and(|requirement| requirement.required) && !has_capability {
                    continue;
                }
                let tier = match (conn.relay, has_capability) {
                    (false, true) => 3,
                    (true, true) => 2,
                    (false, false) => 1,
                    (true, false) => 0,
                };
                let rank = (tier, conn.last_activity, conn.registered_seq);
                if best.as_ref().is_none_or(|current| rank > current.rank) {
                    best = Some(Candidate {
                        rank,
                        connection_id: conn_id.clone(),
                        outbound: conn.outbound.clone(),
                        is_relay: conn.relay,
                    });
                }
            }
            best.map(|candidate| {
                (
                    candidate.connection_id,
                    candidate.outbound,
                    candidate.is_relay,
                )
            })
            .ok_or_else(|| match requirement {
                Some(requirement) if device_connected => VibexError::capability(
                    "remote_device_capability_unavailable",
                    format!(
                        "paired device '{}' does not offer {}",
                        device_id, requirement.capability
                    ),
                ),
                None if device_connected => VibexError::capability(
                    "remote_device_capability_unavailable",
                    format!(
                        "paired device '{}' does not serve {}",
                        device_id, request.method
                    ),
                ),
                _ => VibexError::new(
                    ErrorCategory::Remote,
                    "remote_device_offline",
                    format!("paired device '{}' is not currently connected", device_id),
                ),
            })?
        };

        if request.method == "device.phone.stream_start" && is_relay {
            if !relay_live_preview.server_allowed {
                return Err(VibexError::capability(
                    "remote_relay_server_live_preview_disabled",
                    "live phone preview is disabled by the Relay server",
                ));
            }
            if !relay_live_preview.local_allowed {
                return Err(VibexError::capability(
                    "remote_relay_live_preview_disabled",
                    "live phone preview is disabled over the Relay on this runtime",
                ));
            }
            clamp_relay_stream_start_params(&mut request.params);
        }

        let request_key = request.request_id.as_str().to_string();
        let timeout_ms = request.timeout_ms.clamp(1_000, 120_000);
        let serialized = serde_json::to_string(&RemoteJsonMessageV2::DeviceRpcRequest(request))
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "remote_device_rpc_encode_failed",
                    format!("failed to encode device RPC request: {err}"),
                )
            })?;

        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self
                .pending_device_rpcs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pending.insert(
                request_key.clone(),
                PendingDeviceRpc {
                    device_id: device_id.clone(),
                    connection_id,
                    tx,
                    attached_frame: None,
                },
            );
        }

        if outbound
            .send(OutboundFrame::Text(serialized))
            .await
            .is_err()
        {
            self.pending_device_rpcs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&request_key);
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_device_send_failed",
                "failed to deliver device RPC to paired device connection",
            ));
        }

        match tokio::time::timeout(Duration::from_millis(u64::from(timeout_ms)), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_device_rpc_aborted",
                "paired device RPC channel closed before completing",
            )),
            Err(_) => {
                self.pending_device_rpcs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&request_key);
                Err(VibexError::new(
                    ErrorCategory::Remote,
                    "remote_device_rpc_timeout",
                    format!("paired device RPC timed out after {timeout_ms}ms"),
                ))
            }
        }
    }

    fn device_has_capability(&self, device_id: &DeviceId, capability: &str) -> bool {
        let connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        connections.values().any(|conn| {
            &conn.device_id == device_id && conn.capabilities.iter().any(|cap| cap == capability)
        })
    }

    fn subscribe_device_events(&self) -> broadcast::Receiver<InboundDeviceEvent> {
        self.device_events.subscribe()
    }

    fn subscribe_phone_frames(&self) -> broadcast::Receiver<InboundPhoneFrame> {
        self.phone_frames.subscribe()
    }

    fn connected_device_capabilities(&self) -> Vec<ConnectedDeviceCapabilitySnapshot> {
        let connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut by_device: HashMap<DeviceId, ConnectedDeviceCapabilitySnapshot> = HashMap::new();
        for conn in connections.values() {
            let entry = by_device.entry(conn.device_id.clone()).or_insert_with(|| {
                ConnectedDeviceCapabilitySnapshot {
                    device_id: conn.device_id.clone(),
                    capabilities: Vec::new(),
                    readiness: None,
                    control_state: None,
                    updated_at_ms: conn.updated_at_ms,
                }
            });
            for cap in &conn.capabilities {
                if !entry.capabilities.iter().any(|existing| existing == cap) {
                    entry.capabilities.push(cap.clone());
                }
            }
            if conn.updated_at_ms >= entry.updated_at_ms {
                entry.updated_at_ms = conn.updated_at_ms;
                if conn.readiness.is_some() {
                    entry.readiness = conn.readiness.clone();
                }
                if conn.control_state.is_some() {
                    entry.control_state = conn.control_state.clone();
                }
            }
        }
        let mut list: Vec<_> = by_device.into_values().collect();
        list.sort_by(|left, right| left.device_id.as_str().cmp(right.device_id.as_str()));
        list
    }

    fn disconnect_device(&self, device_id: &DeviceId, reason: RemoteCloseReason) {
        let connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for connection in connections.values() {
            if &connection.device_id == device_id {
                let _ = connection.disconnect.send(Some(reason.clone()));
            }
        }
    }

    fn disconnect_all(&self, reason: RemoteCloseReason) {
        let connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for connection in connections.values() {
            let _ = connection.disconnect.send(Some(reason.clone()));
        }
    }

    /// Device ids with at least one live connection, deduplicated and in a
    /// stable order so a device list does not reshuffle between reads.
    fn connected_device_ids(&self) -> Vec<DeviceId> {
        let connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut device_ids = connections
            .values()
            .map(|connection| connection.device_id.clone())
            .collect::<Vec<_>>();
        device_ids.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        device_ids.dedup();
        device_ids
    }

    fn active_count(&self) -> usize {
        self.connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

fn build_gateway_router(state: GatewayState) -> Router {
    let legacy = build_router_with_dispatcher(state.dispatcher.clone());
    let lan_pairing = Router::new()
        .route("/api/v2/pairing/lan", get(lan_pairing_discovery))
        .route("/api/v2/pairing/lan/request", post(lan_pairing_request))
        .route("/api/v2/pairing/lan/status", post(lan_pairing_status))
        .layer(DefaultBodyLimit::max(LAN_PAIRING_MAX_BODY_BYTES))
        .with_state(state.clone());
    let v2 = Router::new()
        .route("/api/v2/info", get(gateway_info))
        .route("/api/v2/pairing/claim", post(claim_pairing_offer))
        .route("/api/v2/pairing/code/claim", post(claim_pairing_code))
        .route(
            REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH,
            post(claim_compute_worker_pairing_code),
        )
        .route(
            REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH,
            post(claim_peer_instance_pairing_code),
        )
        .route("/api/v2/ws-ticket", post(issue_ws_ticket))
        .route("/ws/v2", get(ws_v2))
        .route(
            "/api/v2/media/{token}/{filename}",
            get(gateway_media_stream_get).head(gateway_media_stream_head),
        )
        .route(
            "/api/v2/media/{token}",
            get(gateway_media_stream_bare_get).head(gateway_media_stream_bare_head),
        )
        .with_state(state.clone())
        .merge(lan_pairing);
    v2.merge(legacy).layer(middleware::from_fn_with_state(
        state.clone(),
        security_perimeter,
    ))
}

async fn gateway_media_stream_get(
    State(state): State<GatewayState>,
    axum::extract::Path((token, _filename)): axum::extract::Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    serve_gateway_media_token(&state, &token, Method::GET, &headers).await
}

async fn gateway_media_stream_head(
    State(state): State<GatewayState>,
    axum::extract::Path((token, _filename)): axum::extract::Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    serve_gateway_media_token(&state, &token, Method::HEAD, &headers).await
}

async fn gateway_media_stream_bare_get(
    State(state): State<GatewayState>,
    axum::extract::Path(token): axum::extract::Path<String>,
    headers: HeaderMap,
) -> Response {
    serve_gateway_media_token(&state, &token, Method::GET, &headers).await
}

async fn gateway_media_stream_bare_head(
    State(state): State<GatewayState>,
    axum::extract::Path(token): axum::extract::Path<String>,
    headers: HeaderMap,
) -> Response {
    serve_gateway_media_token(&state, &token, Method::HEAD, &headers).await
}

async fn serve_gateway_media_token(
    state: &GatewayState,
    token: &str,
    method: Method,
    headers: &HeaderMap,
) -> Response {
    let Some(source) = state.dispatcher.media_source() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(target) = source.resolve_stream_target(token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    vibex_media_engine::http_range::build_media_range_response(method, headers, target).await
}

fn build_zero_config_router(state: GatewayState) -> Router {
    Router::new()
        .route(
            ZERO_CONFIG_PAIRING_HELLO_PATH,
            post(zero_config_pairing_hello),
        )
        .route(
            ZERO_CONFIG_PAIRING_REQUEST_PATH,
            post(zero_config_pairing_request),
        )
        .route(
            ZERO_CONFIG_PAIRING_STATUS_PATH,
            post(zero_config_pairing_status),
        )
        .route(
            ZERO_CONFIG_PAIRING_CLAIM_PATH,
            post(zero_config_pairing_claim),
        )
        .layer(DefaultBodyLimit::max(LAN_PAIRING_MAX_BODY_BYTES))
        .with_state(state)
}

async fn zero_config_pairing_hello(
    State(state): State<GatewayState>,
    Json(hello): Json<RemoteZeroConfigLanPairingHello>,
) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    let discovery = match state.zero_config_lan_pairing.discovery(unix_timestamp_ms()) {
        Ok(discovery) => discovery,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let session_result = match state.local_lan_info.as_ref() {
        Some(local) => establish_server_session(
            &state.identity,
            discovery,
            local.bound_addr.port(),
            local.tls_certificate_base64.clone(),
            hello,
            unix_timestamp_ms(),
        ),
        None => Err(VibexError::capability(
            "remote_local_lan_gateway_unavailable",
            "zero-config pairing requires the local LAN Gateway",
        )),
    };
    let (accepted, session) = match session_result {
        Ok(value) => value,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let mut sessions = state
        .zero_config_lan_sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    sessions.retain(|_, session| session.expires_at_ms > unix_timestamp_ms());
    if sessions.len() >= ZERO_CONFIG_PAIRING_MAX_SESSIONS {
        return lan_pairing_busy_response();
    }
    sessions.insert(session.session_id.clone(), session);
    Json(accepted).into_response()
}

async fn zero_config_pairing_request(
    State(state): State<GatewayState>,
    Json(frame): Json<RelayEncryptedFrame>,
) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    let payload = match open_zero_config_frame(&state, &frame) {
        Ok(payload) => payload,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let request = match decode_zero_config_payload::<RemoteLanPairingRequest>(payload) {
        Ok(request) => request,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let accepted = match state
        .zero_config_lan_pairing
        .submit(request, unix_timestamp_ms())
    {
        Ok(accepted) => accepted,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    encrypted_zero_config_response(&state, &frame.session_id, accepted)
}

async fn zero_config_pairing_status(
    State(state): State<GatewayState>,
    Json(frame): Json<RelayEncryptedFrame>,
) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    let payload = match open_zero_config_frame(&state, &frame) {
        Ok(payload) => payload,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let request = match decode_zero_config_payload::<RemoteLanPairingStatusRequest>(payload) {
        Ok(request) => request,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let status = match state
        .zero_config_lan_pairing
        .status(request, unix_timestamp_ms())
    {
        Ok(status) => status,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    encrypted_zero_config_response(&state, &frame.session_id, status)
}

async fn zero_config_pairing_claim(
    State(state): State<GatewayState>,
    Json(frame): Json<RelayEncryptedFrame>,
) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    let payload = match open_zero_config_frame(&state, &frame) {
        Ok(payload) => payload,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let request = match decode_zero_config_payload::<RemoteClaimPairingOfferRequest>(payload) {
        Ok(request) => request,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let connection = match state.db_pool.open_migrated() {
        Ok(connection) => connection,
        Err(error) => return protocol_error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let offer_id = request.offer_id.clone();
    let response = match RemoteTrustService::claim_pairing_offer(&connection, request) {
        Ok(response) => response,
        Err(error) => return protocol_error_response(status_for_error(&error), error),
    };
    let _ = state.zero_config_lan_pairing.clear_offer(&offer_id);
    encrypted_zero_config_response(&state, &frame.session_id, response)
}

fn open_zero_config_frame(
    state: &GatewayState,
    frame: &RelayEncryptedFrame,
) -> VibexResult<JsonValue> {
    let mut sessions = state
        .zero_config_lan_sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let session = sessions.get_mut(&frame.session_id).ok_or_else(|| {
        VibexError::new(
            ErrorCategory::Permission,
            "remote_zero_config_pairing_session_invalid",
            "zero-config LAN pairing session is invalid",
        )
    })?;
    open_zero_config_json(session, frame, unix_timestamp_ms())
}

fn decode_zero_config_payload<T: DeserializeOwned>(payload: JsonValue) -> VibexResult<T> {
    serde_json::from_value(payload).map_err(|_| {
        VibexError::validation(
            "remote_zero_config_pairing_payload_invalid",
            "zero-config LAN pairing payload is invalid",
        )
    })
}

fn encrypted_zero_config_response<T: serde::Serialize>(
    state: &GatewayState,
    session_id: &RelaySessionId,
    value: T,
) -> Response {
    let payload = match serde_json::to_value(value) {
        Ok(payload) => payload,
        Err(_) => {
            return protocol_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                VibexError::process(
                    "remote_zero_config_pairing_response_invalid",
                    "zero-config LAN pairing response is invalid",
                ),
            );
        }
    };
    let mut sessions = state
        .zero_config_lan_sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(session) = sessions.get_mut(session_id) else {
        return protocol_error_response(
            StatusCode::UNAUTHORIZED,
            VibexError::new(
                ErrorCategory::Permission,
                "remote_zero_config_pairing_session_invalid",
                "zero-config LAN pairing session is invalid",
            ),
        );
    };
    match seal_zero_config_json(session, payload) {
        Ok(frame) => Json(frame).into_response(),
        Err(error) => protocol_error_response(status_for_error(&error), error),
    }
}

async fn run_blocking_gateway<F, T>(task: F) -> VibexResult<T>
where
    F: FnOnce() -> VibexResult<T> + Send + 'static,
    T: Send + 'static,
{
    let handle = tokio::runtime::Handle::current();
    if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
        tokio::task::spawn_blocking(task).await.map_err(|error| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_gateway_worker_failed",
                format!("remote gateway blocking worker did not finish: {error}"),
            )
        })?
    } else {
        task()
    }
}

async fn gateway_info(State(state): State<GatewayState>) -> Response {
    // A pairing client probes this before it holds a grant, so the published
    // name has to be readable without authentication. It is a display name and
    // never a secret.
    let db_pool = state.db_pool.clone();
    let fallback_name = state.config.service.service_name.clone();
    let server_display_name = run_blocking_gateway({
        let state = state.clone();
        move || {
            db_pool
                .open_migrated()
                .map(|connection| gateway_server_display_name(&state, &connection))
        }
    })
    .await
    .unwrap_or(fallback_name);
    Json(serde_json::json!({
        "serverId": state.identity.server_id(),
        "serverIdentityPublicKey": state.identity.public_key_base64(),
        "protocolRange": RemoteProtocolVersionRange::v2(),
        "wsPath": "/ws/v2",
        "pairingClaimPath": "/api/v2/pairing/claim",
        "pairingCodeClaimPath": "/api/v2/pairing/code/claim",
        "lanPairingDiscoveryPath": "/api/v2/pairing/lan",
        "lanPairingRequestPath": "/api/v2/pairing/lan/request",
        "lanPairingStatusPath": "/api/v2/pairing/lan/status",
        "wsTicketPath": "/api/v2/ws-ticket",
        "deploymentMode": state.config.deployment_mode.wire_name(),
        "serverKind": state.config.server_kind.wire_name(),
        "serverDisplayName": server_display_name,
        "tlsPolicy": state.config.tls_policy.wire_name(),
        "sessionEpoch": state.session_epoch,
        "enabledFeatures": gateway_features(&state),
    }))
    .into_response()
}

async fn lan_pairing_discovery(State(state): State<GatewayState>) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    match state.lan_pairing.discovery(unix_timestamp_ms()) {
        Ok(summary) => Json::<RemoteLanPairingDiscoverySummary>(summary).into_response(),
        Err(error) => protocol_error_response(status_for_error(&error), error),
    }
}

async fn lan_pairing_request(
    State(state): State<GatewayState>,
    Json(request): Json<RemoteLanPairingRequest>,
) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    match state.lan_pairing.submit(request, unix_timestamp_ms()) {
        Ok(accepted) => Json::<RemoteLanPairingRequestAccepted>(accepted).into_response(),
        Err(error) => protocol_error_response(status_for_error(&error), error),
    }
}

async fn lan_pairing_status(
    State(state): State<GatewayState>,
    Json(request): Json<RemoteLanPairingStatusRequest>,
) -> Response {
    let _permit = match state.lan_pairing_requests.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return lan_pairing_busy_response(),
    };
    match state.lan_pairing.status(request, unix_timestamp_ms()) {
        Ok(status) => Json::<RemoteLanPairingStatusResponse>(status).into_response(),
        Err(error) => protocol_error_response(status_for_error(&error), error),
    }
}

fn lan_pairing_busy_response() -> Response {
    protocol_error_response(
        StatusCode::TOO_MANY_REQUESTS,
        VibexError::conflict(
            "remote_lan_pairing_request_limit",
            "LAN pairing request concurrency limit was reached",
        ),
    )
}

fn peer_from_extensions(request_peer: Option<axum::Extension<PeerKey>>) -> String {
    request_peer
        .map(|axum::Extension(peer)| peer.0)
        .unwrap_or_else(|| "unknown".to_string())
}

async fn claim_pairing_offer(
    State(state): State<GatewayState>,
    peer: Option<axum::Extension<PeerKey>>,
    Json(request): Json<RemoteClaimPairingOfferRequest>,
) -> Response {
    let peer = peer_from_extensions(peer);
    let now_ms = unix_timestamp_ms();
    if let PeerLimitDecision::Limited { retry_after_ms } =
        state
            .peer_limiter
            .check_auth_attempt(&peer, &state.config.peer_limits, now_ms)
    {
        return rate_limited_response(retry_after_ms);
    }
    let connection = match state.db_pool.open_migrated() {
        Ok(connection) => connection,
        Err(error) => return protocol_error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let offer_id = request.offer_id.clone();
    match RemoteTrustService::claim_pairing_offer(&connection, request) {
        Ok(response) => {
            let _ = state.lan_pairing.clear_offer(&offer_id);
            Json(response).into_response()
        }
        Err(error) => {
            state
                .peer_limiter
                .record_auth_failure(&peer, &state.config.peer_limits, now_ms);
            protocol_error_response(status_for_error(&error), error)
        }
    }
}

/// Claim the operator-displayed numeric pairing code.  The code is accepted
/// only in the JSON body so it cannot leak through access logs, browser
/// history, proxies, or URL referrers.  This endpoint deliberately creates a
/// normal device grant; the client must immediately persist the returned
/// credential and never send the one-time code again.
async fn claim_pairing_code(
    State(state): State<GatewayState>,
    peer: Option<axum::Extension<PeerKey>>,
    Json(request): Json<RemoteClaimPairingCodeRequest>,
) -> Response {
    let peer = peer_from_extensions(peer);
    let now_ms = unix_timestamp_ms();
    if let PeerLimitDecision::Limited { retry_after_ms } =
        state
            .peer_limiter
            .check_auth_attempt(&peer, &state.config.peer_limits, now_ms)
    {
        return rate_limited_response(retry_after_ms);
    }
    let connection = match state.db_pool.open_migrated() {
        Ok(connection) => connection,
        Err(error) => return protocol_error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    match RemoteTrustService::claim_pairing_code(&connection, request) {
        Ok(response) => Json::<RemoteClaimPairingCodeResponse>(response).into_response(),
        Err(error) => {
            state
                .peer_limiter
                .record_auth_failure(&peer, &state.config.peer_limits, now_ms);
            protocol_error_response(status_for_error(&error), error)
        }
    }
}

/// Claim a compute-worker pairing code. The worker posts here instead of to
/// `/api/v2/pairing/code/claim`, so which kind of device is claiming is decided
/// by the entry point, not by a field in the body; the role the device gets is
/// the one stored with the code. A client code presented here, or a worker
/// code presented to the client endpoint, fails `remote_pairing_role_mismatch`
/// and stays claimable.
async fn claim_compute_worker_pairing_code(
    State(state): State<GatewayState>,
    peer: Option<axum::Extension<PeerKey>>,
    Json(request): Json<RemoteClaimPairingCodeRequest>,
) -> Response {
    let peer = peer_from_extensions(peer);
    let now_ms = unix_timestamp_ms();
    if let PeerLimitDecision::Limited { retry_after_ms } =
        state
            .peer_limiter
            .check_auth_attempt(&peer, &state.config.peer_limits, now_ms)
    {
        return rate_limited_response(retry_after_ms);
    }
    let connection = match state.db_pool.open_migrated() {
        Ok(connection) => connection,
        Err(error) => return protocol_error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    match RemoteTrustService::claim_compute_worker_pairing_code(&connection, request) {
        Ok(response) => Json::<RemoteClaimPairingCodeResponse>(response).into_response(),
        Err(error) => {
            state
                .peer_limiter
                .record_auth_failure(&peer, &state.config.peer_limits, now_ms);
            protocol_error_response(status_for_error(&error), error)
        }
    }
}

/// Claim a peer-instance pairing code. A peer Vibex runtime posts here instead
/// of to `/api/v2/pairing/code/claim`, so which device role is claiming is
/// decided by the endpoint rather than a client-supplied body field.
async fn claim_peer_instance_pairing_code(
    State(state): State<GatewayState>,
    peer: Option<axum::Extension<PeerKey>>,
    Json(request): Json<RemoteClaimPairingCodeRequest>,
) -> Response {
    let peer = peer_from_extensions(peer);
    let now_ms = unix_timestamp_ms();
    if let PeerLimitDecision::Limited { retry_after_ms } =
        state
            .peer_limiter
            .check_auth_attempt(&peer, &state.config.peer_limits, now_ms)
    {
        return rate_limited_response(retry_after_ms);
    }
    let connection = match state.db_pool.open_migrated() {
        Ok(connection) => connection,
        Err(error) => return protocol_error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    match RemoteTrustService::claim_peer_instance_pairing_code(&connection, request) {
        Ok(response) => Json::<RemoteClaimPairingCodeResponse>(response).into_response(),
        Err(error) => {
            state
                .peer_limiter
                .record_auth_failure(&peer, &state.config.peer_limits, now_ms);
            protocol_error_response(status_for_error(&error), error)
        }
    }
}

async fn issue_ws_ticket(
    State(state): State<GatewayState>,
    peer: Option<axum::Extension<PeerKey>>,
    Json(request): Json<RemoteWsTicketRequest>,
) -> Response {
    let peer = peer_from_extensions(peer);
    let now_ms = unix_timestamp_ms();
    if let PeerLimitDecision::Limited { retry_after_ms } =
        state
            .peer_limiter
            .check_auth_attempt(&peer, &state.config.peer_limits, now_ms)
    {
        return rate_limited_response(retry_after_ms);
    }
    let db_pool = state.db_pool.clone();
    let auth_proof = request.auth.clone();
    let auth = match run_blocking_gateway(move || {
        let connection = db_pool.open_migrated()?;
        Ok(RemoteTrustService::authenticate(&connection, auth_proof))
    })
    .await
    {
        Ok(Ok(auth)) => auth,
        Ok(Err(error)) => {
            state
                .peer_limiter
                .record_auth_failure(&peer, &state.config.peer_limits, now_ms);
            return protocol_error_response(StatusCode::UNAUTHORIZED, error);
        }
        Err(error) => return protocol_error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let ticket = secure_secret("ws");
    let proof_challenge = secure_secret("proof");
    let expires_at_ms = unix_timestamp_ms() + i64::from(state.config.ws_ticket_ttl_ms);
    let mut tickets = state
        .tickets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    tickets.retain(|_, record| record.expires_at_ms > unix_timestamp_ms());
    tickets.insert(
        ticket.clone(),
        WsTicketRecord {
            proof: request.auth,
            auth,
            expires_at_ms,
            proof_challenge: proof_challenge.clone(),
            relay_authenticated: false,
            connection_auth: None,
        },
    );
    Json(RemoteWsTicketResponse {
        subprotocol: format!("{REMOTE_V2_SUBPROTOCOL}, {REMOTE_V2_TICKET_PREFIX}{ticket}"),
        ticket,
        proof_challenge,
        expires_at_ms,
    })
    .into_response()
}

async fn ws_v2(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let protocols = headers
        .get(SEC_WEBSOCKET_PROTOCOL)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(',').map(str::trim).collect::<Vec<_>>())
        .unwrap_or_default();
    if !protocols.contains(&REMOTE_V2_SUBPROTOCOL) {
        return protocol_error_response(
            StatusCode::BAD_REQUEST,
            VibexError::validation(
                "remote_ws_subprotocol_required",
                "RemoteGateway requires the vibex-v2 WebSocket subprotocol",
            ),
        );
    }
    let Some(ticket) = protocols
        .iter()
        .find_map(|protocol| protocol.strip_prefix(REMOTE_V2_TICKET_PREFIX))
    else {
        return protocol_error_response(
            StatusCode::UNAUTHORIZED,
            VibexError::new(
                ErrorCategory::Remote,
                "remote_ws_ticket_required",
                "RemoteGateway requires a one-time WebSocket ticket",
            ),
        );
    };
    let ticket_record = match consume_ws_ticket(&state, ticket).await {
        Ok(record) => record,
        Err(error) => return protocol_error_response(StatusCode::UNAUTHORIZED, error),
    };

    upgrade
        .protocols([REMOTE_V2_SUBPROTOCOL])
        .on_upgrade(move |socket| run_v2_socket(socket, state, ticket_record))
        .into_response()
}

async fn consume_ws_ticket(state: &GatewayState, ticket: &str) -> VibexResult<WsTicketRecord> {
    let record = state
        .tickets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(ticket)
        .ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_ws_ticket_invalid",
                "WebSocket ticket is invalid or already used",
            )
        })?;
    if record.expires_at_ms <= unix_timestamp_ms() {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_ws_ticket_expired",
            "WebSocket ticket has expired",
        ));
    }
    let db_pool = state.db_pool.clone();
    let proof = record.proof.clone();
    let auth = run_blocking_gateway(move || {
        let connection = db_pool.open_migrated()?;
        RemoteTrustService::authenticate(&connection, proof)
    })
    .await?;
    Ok(WsTicketRecord { auth, ..record })
}

#[derive(Debug)]
enum OutboundFrame {
    /// A JSON frame that is never compressed.
    Text(String),
    /// A JSON frame that carries no credential (a control answer, or the
    /// answer to a read-only RPC), which a Direct socket that negotiated
    /// `frame_deflate_v1` may send deflated. Everything else on the outbound
    /// treats it as [`OutboundFrame::Text`].
    Compressible(String),
    /// A live event: the JSON of one [`RemoteEventV2`], the body of its
    /// `event` frame. It carries no credential, so it may be compressed, and
    /// a Direct socket whose client advertised `event_batch_v1` may send it
    /// with the events queued right behind it in one `event_batch` frame.
    Event(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Close(RemoteCloseReason),
}

#[cfg(test)]
impl OutboundFrame {
    /// The JSON text of a [`Self::Text`], [`Self::Compressible`] or
    /// [`Self::Event`] frame.
    fn into_json_text(self) -> Result<String, Self> {
        match self {
            Self::Text(text) | Self::Compressible(text) => Ok(text),
            Self::Event(body) => Ok(event_frame_text(&body)),
            other => Err(other),
        }
    }
}

/// The `event` frame for one event's JSON. `RemoteJsonMessageV2` is
/// adjacently tagged, so this is exactly what serializing
/// `RemoteJsonMessageV2::Event` gives.
fn event_frame_text(body: &str) -> String {
    let mut text = String::with_capacity(body.len() + 26);
    text.push_str(r#"{"kind":"event","body":"#);
    text.push_str(body);
    text.push('}');
    text
}

/// The parsed message of an [`OutboundFrame::Event`] body.
fn event_message(body: &str) -> Option<RemoteJsonMessageV2> {
    serde_json::from_str::<RemoteEventV2>(body)
        .ok()
        .map(RemoteJsonMessageV2::Event)
}

/// Live events a Direct writer gathers into one `event_batch` frame
/// (`event_batch_v1`): consecutive on the outbound queue, at most
/// [`REMOTE_EVENT_BATCH_MAX_EVENTS`] of them and
/// [`REMOTE_EVENT_BATCH_MAX_BYTES`] of JSON.
struct EventBatch {
    bodies: Vec<String>,
    bytes: usize,
}

impl EventBatch {
    fn new(body: String) -> Self {
        Self {
            bytes: body.len(),
            bodies: vec![body],
        }
    }

    /// Adds the next event, or hands it back when it would take the batch
    /// past its byte limit.
    fn push(&mut self, body: String) -> Result<(), String> {
        if self.bytes.saturating_add(body.len()) > REMOTE_EVENT_BATCH_MAX_BYTES {
            return Err(body);
        }
        self.bytes += body.len();
        self.bodies.push(body);
        Ok(())
    }

    fn is_full(&self) -> bool {
        self.bodies.len() >= REMOTE_EVENT_BATCH_MAX_EVENTS
            || self.bytes >= REMOTE_EVENT_BATCH_MAX_BYTES
    }

    /// The frame: a plain `event` frame for a single event, an
    /// `event_batch` frame (the serialized `RemoteEventBatchV2`) otherwise.
    fn into_text(self) -> String {
        if self.bodies.len() == 1 {
            return event_frame_text(&self.bodies[0]);
        }
        let mut text = String::with_capacity(self.bytes + self.bodies.len() + 48);
        text.push_str(r#"{"kind":"event_batch","body":{"events":["#);
        for (index, body) in self.bodies.iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            text.push_str(body);
        }
        text.push_str("]}}");
        text
    }
}

/// Gathers the events queued right behind `first` into one batch: it waits
/// at most [`REMOTE_EVENT_BATCH_WINDOW_MS`] from now for the next one, and
/// stops at the first frame that is not an event, which it returns to be
/// sent right after the batch. Nothing is reordered, and a control frame or
/// an RPC answer that arrives ends the wait at once.
async fn gather_event_batch(
    first: String,
    receiver: &mut mpsc::Receiver<OutboundFrame>,
) -> (EventBatch, Option<OutboundFrame>) {
    let mut batch = EventBatch::new(first);
    let deadline =
        tokio::time::Instant::now() + Duration::from_millis(REMOTE_EVENT_BATCH_WINDOW_MS);
    while !batch.is_full() {
        match tokio::time::timeout_at(deadline, receiver.recv()).await {
            Ok(Some(OutboundFrame::Event(body))) => {
                if let Err(body) = batch.push(body) {
                    return (batch, Some(OutboundFrame::Event(body)));
                }
            }
            Ok(Some(other)) => return (batch, Some(other)),
            Ok(None) | Err(_) => break,
        }
    }
    (batch, None)
}

/// The WebSocket message a Direct socket sends for one JSON frame: deflated
/// into a binary frame when the client negotiated `frame_deflate_v1`, the
/// frame may be compressed, and compression makes it smaller.
fn direct_json_message(text: String, compressible: bool, deflate: bool) -> Message {
    if compressible
        && deflate
        && let Some(frame) =
            vibex_relay::deflate_frame(text.as_bytes(), REMOTE_FRAME_DEFLATE_MIN_BYTES)
    {
        return Message::Binary(frame.into());
    }
    Message::Text(text.into())
}

/// What the Direct writer may do with what the client's hello advertised.
/// Set once the hello is read, before `ServerInfo` (which is never
/// compressed) is queued.
#[derive(Default)]
struct DirectWriterOptions {
    /// `frame_deflate_v1`.
    deflate: AtomicBool,
    /// `event_batch_v1`.
    event_batch: AtomicBool,
}

async fn run_v2_socket(socket: WebSocket, state: GatewayState, ticket: WsTicketRecord) {
    let (mut writer, mut reader) = socket.split();
    let (outbound_tx, mut outbound_rx) =
        mpsc::channel::<OutboundFrame>(state.config.outbound_queue_capacity);
    let options = Arc::new(DirectWriterOptions::default());
    let writer_options = options.clone();
    let writer_task = tokio::spawn(async move {
        // A frame read while gathering a batch, sent right after it.
        let mut next: Option<OutboundFrame> = None;
        loop {
            let frame = match next.take() {
                Some(frame) => frame,
                None => match outbound_rx.recv().await {
                    Some(frame) => frame,
                    None => break,
                },
            };
            let deflate = writer_options.deflate.load(Ordering::Acquire);
            let result = match frame {
                OutboundFrame::Text(text) => writer.send(Message::Text(text.into())).await,
                OutboundFrame::Compressible(text) => {
                    writer.send(direct_json_message(text, true, deflate)).await
                }
                OutboundFrame::Event(body)
                    if writer_options.event_batch.load(Ordering::Acquire) =>
                {
                    let (batch, after) = gather_event_batch(body, &mut outbound_rx).await;
                    next = after;
                    writer
                        .send(direct_json_message(batch.into_text(), true, deflate))
                        .await
                }
                OutboundFrame::Event(body) => {
                    writer
                        .send(direct_json_message(event_frame_text(&body), true, deflate))
                        .await
                }
                OutboundFrame::Binary(bytes) => writer.send(Message::Binary(bytes.into())).await,
                OutboundFrame::Ping(payload) => writer.send(Message::Ping(payload.into())).await,
                OutboundFrame::Close(reason) => {
                    writer
                        .send(Message::Close(Some(CloseFrame {
                            code: websocket_close_code(reason.code),
                            reason: reason.message.into(),
                        })))
                        .await
                }
            };
            if result.is_err() {
                break;
            }
        }
    });

    let hello = match tokio::time::timeout(Duration::from_secs(10), reader.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => decode_hello(text.as_str()),
        _ => Err(VibexError::validation(
            "remote_hello_required",
            "RemoteGateway expected hello as the first WebSocket frame",
        )),
    };
    let hello = match hello {
        Ok(hello) => hello,
        Err(error) => {
            close_with_error(&outbound_tx, error).await;
            finish_writer(outbound_tx, writer_task).await;
            return;
        }
    };
    if hello.device_id != ticket.auth.device_id {
        close_with_reason(
            &outbound_tx,
            RemoteCloseReason {
                code: RemoteCloseCode::AuthenticationRequired,
                message: "hello device identity does not match the WS ticket".to_string(),
                retry: RemoteRetryClass::RefreshAuthentication,
            },
        )
        .await;
        finish_writer(outbound_tx, writer_task).await;
        return;
    }
    let session_crypto = match run_blocking_gateway({
        let state = state.clone();
        let hello = hello.clone();
        let ticket = ticket.clone();
        move || verify_hello_device_identity(&state, &hello, &ticket)
    })
    .await
    {
        Ok(session_crypto) => session_crypto,
        Err(error) => {
            close_with_error(&outbound_tx, error).await;
            finish_writer(outbound_tx, writer_task).await;
            return;
        }
    };
    // The ticket and the hello have proved the device; from here the socket
    // answers for it through one context instead of authenticating per frame.
    let connection_auth = match run_blocking_gateway({
        let db_pool = state.db_pool.clone();
        let proof = ticket.proof.clone();
        move || {
            let connection = db_pool.open_migrated()?;
            ConnectionAuth::establish_with_pool(&connection, db_pool.clone(), &proof)
        }
    })
    .await
    {
        Ok(connection_auth) => connection_auth,
        Err(error) => {
            close_with_error(&outbound_tx, error).await;
            finish_writer(outbound_tx, writer_task).await;
            return;
        }
    };
    let ticket = WsTicketRecord {
        connection_auth: Some(connection_auth.clone()),
        ..ticket
    };
    let mut grant_epoch = connection_auth.epoch_changes();
    let mut grant_rejections = connection_auth.rejections();
    let Some(selected_protocol) = RemoteProtocolVersionRange::v2().negotiate(hello.protocol_range)
    else {
        close_with_reason(
            &outbound_tx,
            RemoteCloseReason {
                code: RemoteCloseCode::UnsupportedVersion,
                message: "client and server protocol ranges are incompatible".to_string(),
                retry: RemoteRetryClass::Never,
            },
        )
        .await;
        finish_writer(outbound_tx, writer_task).await;
        return;
    };

    let connection_id = RequestId::new();
    let mut disconnect = match state.registry.register_with_outbound(
        connection_id.clone(),
        ticket.auth.device_id.clone(),
        ticket.auth.device_role,
        outbound_tx.clone(),
        // Compute capabilities count only from a device paired as a compute
        // worker, and a worker keeps nothing else; whatever else a hello
        // advertises is dropped here.
        remote_device_capabilities_for_role(ticket.auth.device_role, hello.capabilities.clone()),
        state.config.max_connections,
        false,
    ) {
        Ok(receiver) => receiver,
        Err(error) => {
            close_with_error(&outbound_tx, error).await;
            finish_writer(outbound_tx, writer_task).await;
            return;
        }
    };
    let mut connection_subscriptions = GatewaySubscriptions::default();
    connection_subscriptions.apply_hello_capabilities(&hello.capabilities);
    let subscriptions = Arc::new(Mutex::new(connection_subscriptions));
    let advertised = |wanted: &str| {
        hello
            .capabilities
            .iter()
            .any(|capability| capability == wanted)
    };
    options.deflate.store(
        advertised(REMOTE_CAPABILITY_FRAME_DEFLATE_V1),
        Ordering::Release,
    );
    options.event_batch.store(
        advertised(REMOTE_CAPABILITY_EVENT_BATCH_V1),
        Ordering::Release,
    );
    // The runtime's published name is read at handshake time, so a rename made
    // while this socket was connecting is what the client renders.
    let server_display_name = run_blocking_gateway({
        let state = state.clone();
        move || {
            state
                .db_pool
                .open_migrated()
                .map(|connection| gateway_server_display_name(&state, &connection))
        }
    })
    .await
    .unwrap_or_else(|_| state.config.service.service_name.clone());
    let server_info = RemoteServerInfoV2 {
        server_id: state.identity.server_id().to_string(),
        server_identity_public_key: state.identity.public_key_base64(),
        desktop_version: state.config.service.server_version.clone(),
        protocol_range: RemoteProtocolVersionRange::v2(),
        selected_protocol,
        server_ephemeral_public_key: session_crypto.server_ephemeral_public_key,
        session_key_confirmation: session_crypto.session_key_confirmation,
        capabilities: direct_gateway_capabilities(),
        enabled_features: gateway_features(&state),
        device_permissions: remote_permissions_for_handshake(
            ticket.auth.permission_level,
            ticket.auth.device_role,
            &hello.capabilities,
        ),
        server_kind: state.config.server_kind,
        server_display_name,
        device_display_name: ticket.auth.display_name.clone(),
        session_epoch: state.session_epoch,
        connection_id: connection_id.clone(),
        server_time_ms: unix_timestamp_ms(),
    };
    if send_json(
        &outbound_tx,
        RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(server_info)),
    )
    .await
    .is_err()
    {
        state.registry.unregister(&connection_id);
        finish_writer(outbound_tx, writer_task).await;
        return;
    }

    let event_tasks = spawn_gateway_events(
        &state,
        outbound_tx.clone(),
        subscriptions.clone(),
        &ticket.auth,
    );
    let mut attachment_tasks = HashMap::<String, JoinHandle<()>>::new();
    let mut binary_sequences = HashMap::<(String, u64), u64>::new();
    let mut rpcs = ConnectionRpcs::new(state.config.max_in_flight_rpcs_per_connection);

    let keepalive_interval = Duration::from_millis(state.config.ws_keepalive_interval_ms);
    let idle_timeout = Duration::from_millis(state.config.ws_idle_timeout_ms);
    let keepalive_step = (keepalive_interval / 2).max(Duration::from_millis(5));
    let mut keepalive =
        tokio::time::interval_at(tokio::time::Instant::now() + keepalive_step, keepalive_step);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_activity = tokio::time::Instant::now();
    let mut last_ping_sent: Option<tokio::time::Instant> = None;
    let revalidate_after_ms = i64::try_from(state.config.ws_keepalive_interval_ms)
        .unwrap_or(i64::MAX)
        .max(1_000);

    loop {
        tokio::select! {
            changed = disconnect.changed() => {
                let reason = if changed.is_ok() {
                    disconnect.borrow().clone()
                } else {
                    None
                };
                if let Some(reason) = reason {
                    close_with_reason(&outbound_tx, reason).await;
                }
                break;
            }
            changed = grant_rejections.changed() => {
                let reason = changed
                    .ok()
                    .and_then(|()| grant_rejections.borrow_and_update().clone());
                if let Some(reason) = reason {
                    close_with_reason(&outbound_tx, reason).await;
                }
                break;
            }
            changed = grant_epoch.changed() => {
                if changed.is_err() {
                    break;
                }
                // The device's grant was touched in this process. A grant
                // that no longer holds is reported on `grant_rejections`,
                // which closes the socket on the next turn of this loop.
                revalidate_connection_auth(&state, &connection_auth).await;
            }
            _ = keepalive.tick() => {
                // Another process sharing the database (a CLI revoke) cannot
                // bump this process's epoch; an idle socket re-reads its grant
                // at the keepalive cadence instead.
                if connection_auth.validated_age_ms() >= revalidate_after_ms {
                    revalidate_connection_auth(&state, &connection_auth).await;
                }
                let idle = last_activity.elapsed();
                if idle >= idle_timeout {
                    break;
                }
                if idle >= keepalive_interval
                    && last_ping_sent.is_none_or(|sent| sent.elapsed() >= keepalive_interval)
                {
                    last_ping_sent = Some(tokio::time::Instant::now());
                    // Non-blocking send: if the outbound buffer is stalled on a
                    // half-open socket, `last_activity` will expire on the next tick.
                    let _ = outbound_tx.try_send(OutboundFrame::Ping(Vec::new()));
                }
            }
            incoming = reader.next() => {
                let Some(incoming) = incoming else { break; };
                let Ok(incoming) = incoming else { break; };
                match incoming {
                    Message::Text(text) => {
                        last_activity = tokio::time::Instant::now();
                        last_ping_sent = None;
                        state.registry.touch_connection(&connection_id);
                        if !handle_active_text(
                            &state,
                            &ticket,
                            text.as_str(),
                            &outbound_tx,
                            &subscriptions,
                            &mut attachment_tasks,
                            &mut rpcs,
                        ).await {
                            break;
                        }
                    }
                    Message::Binary(bytes) if vibex_relay::is_deflate_frame(&bytes) => {
                        last_activity = tokio::time::Instant::now();
                        last_ping_sent = None;
                        state.registry.touch_connection(&connection_id);
                        // `frame_deflate_v1`: one JSON frame, compressed. One
                        // that is corrupt or inflates past the message limit
                        // ends the connection, like an oversized text frame.
                        let Some(text) = inflate_direct_frame(&bytes) else {
                            close_with_reason(
                                &outbound_tx,
                                RemoteCloseReason {
                                    code: RemoteCloseCode::ProtocolError,
                                    message: "compressed remote frame is invalid".to_string(),
                                    retry: RemoteRetryClass::Never,
                                },
                            )
                            .await;
                            break;
                        };
                        if !handle_active_text(
                            &state,
                            &ticket,
                            &text,
                            &outbound_tx,
                            &subscriptions,
                            &mut attachment_tasks,
                            &mut rpcs,
                        ).await {
                            break;
                        }
                    }
                    Message::Binary(bytes) => {
                        last_activity = tokio::time::Instant::now();
                        last_ping_sent = None;
                        state.registry.touch_connection(&connection_id);
                        if let Err(error) = handle_active_binary(
                            &state,
                            &ticket,
                            bytes.as_ref(),
                            &outbound_tx,
                            &mut binary_sequences,
                        ).await {
                            let response = rpc_error_response(RequestId::new(), None, error);
                            let _ = send_json(
                                &outbound_tx,
                                RemoteJsonMessageV2::RpcResponse(response),
                            ).await;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => {
                        last_activity = tokio::time::Instant::now();
                        last_ping_sent = None;
                        state.registry.touch_connection(&connection_id);
                    }
                }
            }
        }
    }

    event_tasks.abort();
    for (_, task) in attachment_tasks {
        task.abort();
    }
    // Nobody is left to read these responses. Cancelling them frees their
    // slots and stops reads that would otherwise keep running for a client
    // that has gone away.
    rpcs.shutdown().await;
    state.registry.unregister(&connection_id);
    // The reads this socket made are written now rather than at the end of
    // the minute, together with its last activity.
    let _ = run_blocking_gateway(move || connection_auth.flush()).await;
    finish_writer(outbound_tx, writer_task).await;
}

/// The JSON text of a `frame_deflate_v1` frame, or `None` when it is corrupt,
/// inflates past [`REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES`], or is not UTF-8.
fn inflate_direct_frame(bytes: &[u8]) -> Option<String> {
    let inflated =
        vibex_relay::inflate_frame(bytes, REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES).ok()?;
    String::from_utf8(inflated).ok()
}

/// Confirms a socket's grant against the store. A grant that no longer holds
/// rejects the context, which the socket's loop sees on its rejection watch.
async fn revalidate_connection_auth(state: &GatewayState, connection_auth: &ConnectionAuth) {
    let db_pool = state.db_pool.clone();
    let connection_auth = connection_auth.clone();
    let _ = run_blocking_gateway(move || {
        let connection = db_pool.open_migrated()?;
        connection_auth.validate(&connection)
    })
    .await;
}

struct SessionCryptoConfirmation {
    server_ephemeral_public_key: String,
    session_key_confirmation: String,
}

fn verify_hello_device_identity(
    state: &GatewayState,
    hello: &RemoteHello,
    ticket: &WsTicketRecord,
) -> VibexResult<SessionCryptoConfirmation> {
    let connection = state.db_pool.open_migrated()?;
    let device = vibex_db::RemoteDeviceRepository::get(&connection, &ticket.auth.device_id)?
        .ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_device_unknown",
                "remote device is unknown",
            )
        })?;
    if device.detail.status == vibex_core::RemoteDeviceStatus::Revoked {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_device_revoked",
            "remote device is revoked",
        ));
    }
    let Some(public_key) = device.detail.public_key.as_deref() else {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_device_identity_required",
            "protocol v2 requires a device identity public key",
        ));
    };
    if public_key != hello.device_identity_public_key {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_device_identity_mismatch",
            "hello device identity does not match the paired device",
        ));
    }
    // The stored role decides; the hello only has to agree with it. A compute
    // worker must say it is one, and nothing else may claim to be one.
    if !device.device_role.accepts_client_type(hello.client_type) {
        return Err(VibexError::new(
            ErrorCategory::Permission,
            "remote_device_role_mismatch",
            "hello client type does not match the role this device was paired with",
        ));
    }
    let device_public = decode_x25519_public_key(public_key, "remote_device_identity_key_invalid")?;
    let client_ephemeral = decode_x25519_public_key(
        &hello.client_ephemeral_public_key,
        "remote_client_ephemeral_key_invalid",
    )?;
    let transcript = hello_transcript(
        hello,
        &ticket.proof_challenge,
        state.identity.server_id(),
        state.session_epoch,
    )?;
    let identity_shared = state.identity.private_key().diffie_hellman(&device_public);
    if !identity_shared.was_contributory() {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_device_identity_key_invalid",
            "remote device identity public key is invalid",
        ));
    }
    let identity_key = derive_key(
        identity_shared.as_bytes(),
        b"vibex.remote.v2.identity-proof",
        &transcript,
    )?;
    let supplied_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&hello.identity_proof)
        .map_err(|_| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_device_identity_proof_invalid",
                "hello device identity proof is invalid",
            )
        })?;
    if !verify_authentication_tag(&identity_key, &transcript, &supplied_proof) {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_device_identity_proof_invalid",
            "hello device identity proof is invalid",
        ));
    }

    let server_ephemeral = StaticSecret::random_from_rng(OsRng);
    let server_ephemeral_public = PublicKey::from(&server_ephemeral);
    let ephemeral_shared = server_ephemeral.diffie_hellman(&client_ephemeral);
    if !ephemeral_shared.was_contributory() {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_client_ephemeral_key_invalid",
            "remote client ephemeral public key is invalid",
        ));
    }
    let session_key = derive_key(
        ephemeral_shared.as_bytes(),
        b"vibex.remote.v2.session-key",
        &transcript,
    )?;
    let mut confirmation_message = transcript;
    confirmation_message.extend_from_slice(server_ephemeral_public.as_bytes());
    let confirmation = authentication_tag(&session_key, &confirmation_message)?;
    Ok(SessionCryptoConfirmation {
        server_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(server_ephemeral_public.as_bytes()),
        session_key_confirmation: base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(confirmation),
    })
}

fn decode_x25519_public_key(value: &str, code: &'static str) -> VibexResult<PublicKey> {
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| {
            VibexError::new(
                ErrorCategory::Remote,
                code,
                "remote X25519 public key is invalid",
            )
        })?;
    let bytes: [u8; 32] = decoded.try_into().map_err(|_| {
        VibexError::new(
            ErrorCategory::Remote,
            code,
            "remote X25519 public key length is invalid",
        )
    })?;
    Ok(PublicKey::from(bytes))
}

fn hello_transcript(
    hello: &RemoteHello,
    proof_challenge: &str,
    server_id: &str,
    session_epoch: u64,
) -> VibexResult<Vec<u8>> {
    vibex_core::canonical_json_vec(&serde_json::json!({
        "protocol": "vibex.remote.v2",
        "proofChallenge": proof_challenge,
        "serverId": server_id,
        "sessionEpoch": session_epoch,
        "clientId": hello.client_id,
        "clientType": hello.client_type,
        "appVersion": hello.app_version,
        "protocolRange": hello.protocol_range,
        "deviceId": hello.device_id,
        "deviceIdentityPublicKey": hello.device_identity_public_key,
        "clientEphemeralPublicKey": hello.client_ephemeral_public_key,
        "relayMode": hello.relay_auth.is_some(),
        "transportEndpoint": hello.transport_endpoint,
        "permissionContextHash": hello.permission_context_hash,
        "capabilities": hello.capabilities,
        "enabledFeatures": hello.enabled_features,
        "lastSessionEpoch": hello.last_session_epoch,
        "cursors": hello.cursors,
    }))
    .map_err(|_| {
        VibexError::new(
            ErrorCategory::Remote,
            "remote_hello_transcript_invalid",
            "hello transcript could not be encoded",
        )
    })
}

fn derive_key(shared_secret: &[u8], label: &[u8], transcript: &[u8]) -> VibexResult<[u8; 32]> {
    let hkdf = Hkdf::<Sha256>::new(Some(label), shared_secret);
    let mut key = [0u8; 32];
    hkdf.expand(transcript, &mut key).map_err(|_| {
        VibexError::new(
            ErrorCategory::Remote,
            "remote_session_key_derivation_failed",
            "remote session key derivation failed",
        )
    })?;
    Ok(key)
}

fn authentication_tag(key: &[u8], message: &[u8]) -> VibexResult<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| {
        VibexError::new(
            ErrorCategory::Remote,
            "remote_identity_proof_setup_failed",
            "remote identity proof setup failed",
        )
    })?;
    mac.update(message);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn verify_authentication_tag(key: &[u8], message: &[u8], supplied: &[u8]) -> bool {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else {
        return false;
    };
    mac.update(message);
    mac.verify_slice(supplied).is_ok()
}

fn relay_permission_context_hash(
    device_id: &DeviceId,
    grant_revision: u64,
    permission_level: vibex_core::RemoteDevicePermissionLevel,
    session_epoch: u64,
) -> VibexResult<String> {
    use sha2::Digest as _;
    let bytes = vibex_core::canonical_json_vec(&serde_json::json!({
        "deviceId": device_id,
        "grantRevision": grant_revision,
        "permissionLevel": permission_level,
        "sessionEpoch": session_epoch,
    }))
    .map_err(|_| {
        VibexError::new(
            ErrorCategory::Remote,
            "remote_permission_context_invalid",
            "remote permission context could not be encoded",
        )
    })?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes)))
}

fn decode_hello(text: &str) -> VibexResult<RemoteHello> {
    let message = serde_json::from_str::<RemoteJsonMessageV2>(text).map_err(|_| {
        VibexError::validation(
            "remote_hello_invalid",
            "RemoteGateway hello frame is invalid",
        )
    })?;
    match message {
        RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)) => Ok(hello),
        _ => Err(VibexError::validation(
            "remote_hello_required",
            "RemoteGateway expected hello as the first WebSocket frame",
        )),
    }
}

async fn handle_active_text(
    state: &GatewayState,
    ticket: &WsTicketRecord,
    text: &str,
    outbound: &mpsc::Sender<OutboundFrame>,
    subscriptions: &Arc<Mutex<GatewaySubscriptions>>,
    attachment_tasks: &mut HashMap<String, JoinHandle<()>>,
    rpcs: &mut ConnectionRpcs,
) -> bool {
    let message = match serde_json::from_str::<RemoteJsonMessageV2>(text) {
        Ok(message) => message,
        Err(_) => {
            close_with_reason(
                outbound,
                RemoteCloseReason {
                    code: RemoteCloseCode::ProtocolError,
                    message: "remote JSON frame is invalid".to_string(),
                    retry: RemoteRetryClass::Never,
                },
            )
            .await;
            return false;
        }
    };
    match message {
        RemoteJsonMessageV2::Control(control) => {
            handle_control(
                state,
                ticket,
                control,
                outbound,
                subscriptions,
                attachment_tasks,
            )
            .await
        }
        RemoteJsonMessageV2::RpcRequest(mut request) => {
            // The connection authenticated the device; a request that left
            // its own proof out (`connection_auth_v1`) is read as if it had
            // sent this one, which is what it is answered with anyway.
            request.fill_auth(&ticket.proof);
            let permit = match rpcs.acquire(&request) {
                Ok(permit) => permit,
                Err(response) => {
                    let _ = send_rpc_response(outbound, response, false, false).await;
                    return true;
                }
            };
            let state = state.clone();
            let proof = ticket.proof.clone();
            let device_role = ticket.auth.device_role;
            let connection_auth = ticket.connection_auth.clone();
            let outbound = outbound.clone();
            let compressible = rpc_response_compressible(&request);
            let chunked = subscriptions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .chunked_responses;
            rpcs.spawn(async move {
                let response = Box::pin(run_rpc_isolated(
                    state,
                    proof,
                    device_role,
                    request,
                    connection_auth,
                ))
                .await;
                // The slot covers execution only. Waiting for room in a full
                // outbound queue while holding it would let one slow reader
                // turn every new RPC into `remote_rpc_concurrency_limit`. The
                // pending permit stays until the response (every chunk of
                // it) is queued, which bounds how many responses can wait.
                let _pending = permit.finish_execution();
                let _ = send_rpc_response(&outbound, response, compressible, chunked).await;
            });
            true
        }
        RemoteJsonMessageV2::DeviceRpcResponse(response) => {
            state
                .registry
                .complete_device_rpc(&ticket.auth.device_id, response);
            true
        }
        RemoteJsonMessageV2::DeviceEvent(event) => {
            // Device events are phone telemetry; a compute worker has none to
            // report, so one from it is a protocol violation for its role.
            if !ticket.auth.device_role.is_client() {
                close_with_reason(
                    outbound,
                    RemoteCloseReason {
                        code: RemoteCloseCode::PolicyViolation,
                        message: "this device cannot send device events".to_string(),
                        retry: RemoteRetryClass::Never,
                    },
                )
                .await;
                return false;
            }
            state
                .registry
                .record_device_event(&ticket.auth.device_id, event);
            true
        }
        RemoteJsonMessageV2::Unknown => {
            close_with_reason(
                outbound,
                RemoteCloseReason {
                    code: RemoteCloseCode::ProtocolError,
                    message: "remote JSON frame kind is unknown".to_string(),
                    retry: RemoteRetryClass::Never,
                },
            )
            .await;
            false
        }
        RemoteJsonMessageV2::RpcResponse(_)
        | RemoteJsonMessageV2::RpcResponseChunk(_)
        | RemoteJsonMessageV2::Event(_)
        | RemoteJsonMessageV2::EventBatch(_)
        | RemoteJsonMessageV2::DeviceRpcRequest(_) => {
            close_with_reason(
                outbound,
                RemoteCloseReason {
                    code: RemoteCloseCode::PolicyViolation,
                    message: "client cannot send response or server event frames".to_string(),
                    retry: RemoteRetryClass::Never,
                },
            )
            .await;
            false
        }
    }
}

/// The RPCs one connection (a Direct socket or a Relay session) has in flight.
///
/// Each RPC holds one of the connection's slots while it executes and runs as
/// a task the connection owns. When the connection ends every task still
/// running is aborted, so a client that went away leaves no work behind
/// holding slots. A few slots are reserved for priority RPCs (interactive
/// requests and catalogue reads).
///
/// A slot covers execution only, so a finished RPC never blocks new work
/// while its response waits for room in the outbound queue. What bounds those
/// waiting responses is a second, independent budget: every admitted RPC also
/// holds a pending permit from admission until its response has been queued.
/// When a peer stops reading, finished responses use up that budget and new
/// RPCs are refused, so the tasks and buffered responses a connection holds
/// never exceed `PENDING_RPCS_PER_SLOT` times its slot count.
struct ConnectionRpcs {
    slots: Arc<Semaphore>,
    reserved: Arc<Semaphore>,
    pending: Arc<Semaphore>,
    tasks: JoinSet<()>,
}

/// Admission of one RPC: an execution slot and a pending-response permit.
#[derive(Debug)]
struct RpcAdmission {
    slot: tokio::sync::OwnedSemaphorePermit,
    pending: tokio::sync::OwnedSemaphorePermit,
}

impl RpcAdmission {
    /// Frees the execution slot once the response exists and returns the
    /// pending permit, which the caller holds until the response is queued.
    fn finish_execution(self) -> tokio::sync::OwnedSemaphorePermit {
        drop(self.slot);
        self.pending
    }
}

impl ConnectionRpcs {
    fn new(max_in_flight: usize) -> Self {
        let max_in_flight = max_in_flight.max(1);
        // One slot in eight, at most four: a tiny limit stays all general.
        let reserved = (max_in_flight / 8).min(MAX_PRIORITY_RESERVED_RPCS_PER_CONNECTION);
        Self {
            slots: Arc::new(Semaphore::new(max_in_flight - reserved)),
            reserved: Arc::new(Semaphore::new(reserved)),
            pending: Arc::new(Semaphore::new(max_in_flight * PENDING_RPCS_PER_SLOT)),
            tasks: JoinSet::new(),
        }
    }

    #[allow(clippy::result_large_err)]
    fn acquire(&self, request: &RemoteRpcRequestV2) -> Result<RpcAdmission, RemoteRpcResponseV2> {
        // Checked first: while responses are stuck behind a peer that stopped
        // reading, nothing new is admitted, priority or not.
        let pending = acquire_rpc_slot(&self.pending, request)?;
        let slot = acquire_rpc_slot(&self.slots, request).or_else(|refused| {
            if request.is_priority() {
                self.reserved
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| refused)
            } else {
                Err(refused)
            }
        })?;
        Ok(RpcAdmission { slot, pending })
    }

    fn spawn(&mut self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        // Reap finished tasks so the set only holds what is still running.
        while self.tasks.try_join_next().is_some() {}
        self.tasks.spawn(task);
    }

    fn in_flight(&self) -> usize {
        self.tasks.len()
    }

    /// Aborts every RPC still in flight and waits until their tasks are gone.
    async fn shutdown(&mut self) {
        self.tasks.shutdown().await;
    }
}

#[allow(clippy::result_large_err)]
fn acquire_rpc_slot(
    rpc_slots: &Arc<Semaphore>,
    request: &RemoteRpcRequestV2,
) -> Result<tokio::sync::OwnedSemaphorePermit, RemoteRpcResponseV2> {
    rpc_slots.clone().try_acquire_owned().map_err(|_| {
        rpc_error_response(
            request.request_id.clone(),
            request.correlation_id.clone(),
            VibexError::new(
                ErrorCategory::Remote,
                "remote_rpc_concurrency_limit",
                "remote RPC concurrency limit was reached",
            ),
        )
    })
}

async fn handle_control(
    state: &GatewayState,
    ticket: &WsTicketRecord,
    control: RemoteControlMessageV2,
    outbound: &mpsc::Sender<OutboundFrame>,
    subscriptions: &Arc<Mutex<GatewaySubscriptions>>,
    attachment_tasks: &mut HashMap<String, JoinHandle<()>>,
) -> bool {
    match control {
        RemoteControlMessageV2::Ping(ping) => {
            let _ = send_json(
                outbound,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(RemotePing {
                    nonce: ping.nonce,
                    sent_at_ms: unix_timestamp_ms(),
                })),
            )
            .await;
        }
        RemoteControlMessageV2::Pong(_) => {}
        // `flow_ack_v1` paces the Relay writer only; a Direct socket has
        // TCP backpressure and nothing to release.
        RemoteControlMessageV2::FlowAck(_) => {}
        RemoteControlMessageV2::Subscribe(request) => {
            let (accepted, replay) =
                subscribe_with_replay(state, subscriptions, request, &ticket.auth, true).await;
            let _ = send_json(
                outbound,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribed(accepted)),
            )
            .await;
            // The pump writes to this same queue, so the replay can only
            // follow the answer.
            if let Some(replay) = replay {
                replay.release();
            }
        }
        RemoteControlMessageV2::Attach(request) => {
            let action = match request.kind {
                RemoteAttachmentKind::AgentTimeline => Some(RemoteActionClass::ReadAgentSession),
                RemoteAttachmentKind::Terminal
                | RemoteAttachmentKind::FileTransfer
                | RemoteAttachmentKind::Git => Some(RemoteActionClass::ReadProject),
                RemoteAttachmentKind::Browser | RemoteAttachmentKind::Computer => {
                    Some(RemoteActionClass::ReadProject)
                }
                RemoteAttachmentKind::Phone => Some(RemoteActionClass::ReadDeviceManagement),
                RemoteAttachmentKind::Provider => Some(RemoteActionClass::ReadProviderSettings),
                RemoteAttachmentKind::Unknown => None,
            };
            let Some(action) = action else {
                let _ = send_json(
                    outbound,
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::ResyncRequired(
                        RemoteResyncRequired {
                            domain: request.attachment_id,
                            generation: state.session_epoch,
                            reason: "attachment kind is not supported".to_string(),
                            authoritative_operation: "info".to_string(),
                        },
                    )),
                )
                .await;
                return true;
            };
            if let Err(error) = authorize_live_action(state, ticket, action) {
                let response = rpc_error_response(RequestId::new(), None, error);
                let _ = send_json(outbound, RemoteJsonMessageV2::RpcResponse(response)).await;
                return true;
            }
            if let Some(task) = attachment_tasks.remove(&request.attachment_id) {
                task.abort();
            }
            let mut accepted = RemoteAttachmentAcceptedV2 {
                attachment_id: request.attachment_id.clone(),
                generation: state.session_epoch,
                next_sequence: request.after_sequence.max(1),
                snapshot_required: request.generation != state.session_epoch,
            };
            if request.kind == RemoteAttachmentKind::Terminal {
                match terminal_manager(&state.dispatcher) {
                    Some(manager) => {
                        if let Ok(terminal_id) = TerminalId::parse(request.resource_id.clone()) {
                            if let Ok(snapshot) = manager.raw_snapshot_from(
                                &terminal_id,
                                i64::try_from(request.after_sequence.max(1)).unwrap_or(i64::MAX),
                            ) {
                                if request.scope_id.as_deref()
                                    != Some(snapshot.session.workspace_id.as_str())
                                {
                                    let response = rpc_error_response(
                                        RequestId::new(),
                                        None,
                                        VibexError::new(
                                            ErrorCategory::Permission,
                                            "remote_terminal_scope_mismatch",
                                            "terminal attachment does not belong to the requested workspace",
                                        ),
                                    );
                                    let _ = send_json(
                                        outbound,
                                        RemoteJsonMessageV2::RpcResponse(response),
                                    )
                                    .await;
                                    return true;
                                }
                                accepted.next_sequence =
                                    u64::try_from(snapshot.next_sequence).unwrap_or(u64::MAX);
                                let first = snapshot
                                    .chunks
                                    .first()
                                    .and_then(|chunk| u64::try_from(chunk.sequence).ok());
                                accepted.snapshot_required |= request.after_sequence
                                    > accepted.next_sequence
                                    || first.is_some_and(|sequence| {
                                        sequence > request.after_sequence.max(1)
                                    });
                            }
                            let task = spawn_terminal_stream(
                                manager,
                                terminal_id,
                                request.resource_id.clone(),
                                request.after_sequence,
                                state.session_epoch,
                                outbound.clone(),
                            );
                            attachment_tasks.insert(request.attachment_id.clone(), task);
                        } else {
                            accepted.snapshot_required = true;
                        }
                    }
                    None => accepted.snapshot_required = true,
                }
            } else if request.kind == RemoteAttachmentKind::FileTransfer {
                let (workspace_id, bytes) = match prepare_file_download(
                    state,
                    request.scope_id.as_deref(),
                    &request.resource_id,
                ) {
                    Ok(value) => value,
                    Err(error) => {
                        let response = rpc_error_response(RequestId::new(), None, error);
                        let _ =
                            send_json(outbound, RemoteJsonMessageV2::RpcResponse(response)).await;
                        return true;
                    }
                };
                let task = spawn_file_download_stream(
                    bytes,
                    workspace_id,
                    request.attachment_id.clone(),
                    state.session_epoch,
                    request.after_sequence,
                    outbound.clone(),
                );
                attachment_tasks.insert(request.attachment_id.clone(), task);
            } else if request.kind == RemoteAttachmentKind::Browser {
                if let Some(source) = state.dispatcher.browser_source().cloned()
                    && let Ok(tab_id) = vibex_core::BrowserTabId::parse(request.resource_id.clone())
                {
                    let quality = parse_browser_capture_quality(request.scope_id.as_deref());
                    match source.subscribe_frames(tab_id, quality).await {
                        Ok(rx) => {
                            accepted.snapshot_required = false;
                            let task = spawn_browser_frame_stream(
                                rx,
                                request.resource_id.clone(),
                                state.session_epoch,
                                outbound.clone(),
                            );
                            attachment_tasks.insert(request.attachment_id.clone(), task);
                        }
                        Err(_) => {
                            accepted.snapshot_required = true;
                        }
                    }
                } else {
                    accepted.snapshot_required = true;
                }
            } else if request.kind == RemoteAttachmentKind::Phone {
                if let Some(source) = state.dispatcher.phone_source().cloned()
                    && !request.resource_id.trim().is_empty()
                {
                    match source.subscribe_frames(request.resource_id.clone()).await {
                        Ok(rx) => {
                            accepted.snapshot_required = false;
                            let task = spawn_phone_frame_stream(
                                rx,
                                request.resource_id.clone(),
                                state.session_epoch,
                                outbound.clone(),
                            );
                            attachment_tasks.insert(request.attachment_id.clone(), task);
                        }
                        Err(_) => {
                            accepted.snapshot_required = true;
                        }
                    }
                } else {
                    accepted.snapshot_required = true;
                }
            } else if request.kind == RemoteAttachmentKind::Computer {
                if let Some(source) = state.dispatcher.computer_source().cloned() {
                    let session_id = parse_computer_attachment_session(&request.resource_id);
                    match source.subscribe_frames(session_id).await {
                        Ok(rx) => {
                            accepted.snapshot_required = false;
                            let task = spawn_computer_frame_stream(
                                rx,
                                request.resource_id.clone(),
                                state.session_epoch,
                                outbound.clone(),
                            );
                            attachment_tasks.insert(request.attachment_id.clone(), task);
                        }
                        Err(_) => {
                            accepted.snapshot_required = true;
                        }
                    }
                } else {
                    accepted.snapshot_required = true;
                }
            }
            let _ = send_json(
                outbound,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Attached(accepted)),
            )
            .await;
        }
        RemoteControlMessageV2::Detach(request) => {
            if let Some(task) = attachment_tasks.remove(&request.attachment_id) {
                task.abort();
            }
            let _ = send_json(
                outbound,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Detached(request)),
            )
            .await;
        }
        RemoteControlMessageV2::Close(_) => return false,
        RemoteControlMessageV2::Hello(_)
        | RemoteControlMessageV2::ServerInfo(_)
        | RemoteControlMessageV2::Subscribed(_)
        | RemoteControlMessageV2::Attached(_)
        | RemoteControlMessageV2::Detached(_)
        | RemoteControlMessageV2::ResyncRequired(_)
        | RemoteControlMessageV2::FrameAck(_)
        | RemoteControlMessageV2::Unknown => {
            close_with_reason(
                outbound,
                RemoteCloseReason {
                    code: RemoteCloseCode::ProtocolError,
                    message: "control frame is invalid in the active connection state".to_string(),
                    retry: RemoteRetryClass::Never,
                },
            )
            .await;
            return false;
        }
    }
    true
}

fn authorize_live_action(
    state: &GatewayState,
    ticket: &WsTicketRecord,
    action: RemoteActionClass,
) -> VibexResult<RemoteAuthContext> {
    let auth = authenticate_active_ticket(state, ticket)?;
    let connection = state.db_pool.open_migrated()?;
    RemoteTrustService::authorize_action(&connection, &auth, action, None, None)?;
    Ok(auth)
}

fn authenticate_active_ticket(
    state: &GatewayState,
    ticket: &WsTicketRecord,
) -> VibexResult<RemoteAuthContext> {
    let connection = state.db_pool.open_migrated()?;
    if let Some(connection_auth) = &ticket.connection_auth {
        return connection_auth.authenticate(&connection);
    }
    if !ticket.relay_authenticated {
        return RemoteTrustService::authenticate(&connection, ticket.proof.clone());
    }
    let device = vibex_db::RemoteDeviceRepository::get(&connection, &ticket.auth.device_id)?
        .ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_device_unknown",
                "remote device is unknown",
            )
        })?;
    if device.detail.status == vibex_core::RemoteDeviceStatus::Revoked {
        return Err(VibexError::new(
            ErrorCategory::Remote,
            "remote_device_revoked",
            "remote device is revoked",
        ));
    }
    Ok(RemoteAuthContext {
        device_id: device.detail.device_id,
        display_name: device.detail.display_name,
        permission_level: device.detail.permission_level,
        device_role: device.device_role,
        authenticated_at_ms: unix_timestamp_ms(),
    })
}

/// What one connection is subscribed to.
///
/// A subscription is a complete statement, not a delta: the client sends the
/// topics and the session scope it wants now, and a re-subscription replaces
/// the previous one. That is what lets a phone drop the timeline topic when it
/// goes to the background without inventing a second control message.
#[derive(Default)]
pub struct GatewaySubscriptions {
    topics: HashSet<String>,
    /// `None` keeps the historical all-sessions behavior. `Some` is a
    /// connection-scoped allow-list for `agent_session` events.
    timeline_sessions: Option<HashSet<VibexSessionId>>,
    /// The client's hello advertised `sidebar_event_payload_v1`. Every other
    /// connection gets `sidebar` events without a payload, as it always did.
    sidebar_event_payload: bool,
    /// The client's hello advertised `bot_events.v1`. Only clients that opt in
    /// receive `"bot"` domain events carrying serialized `BotEvent` payloads.
    bot_events: bool,
    /// The client's hello advertised `chunked_response_v1`: a long RPC
    /// answer goes to it in chunks.
    chunked_responses: bool,
    /// The client's hello advertised `event_batch_v1`: live events may reach
    /// it several to a frame.
    event_batches: bool,
    /// Hands replayed timeline items to this connection's timeline pump, so
    /// they are numbered in the same `agent_session` sequence as live events.
    /// `None` while no pump runs (no agent sessions, or no read grant).
    timeline_replay: Option<mpsc::UnboundedSender<ReplayBatch>>,
    /// Live events of the sessions a replay is reading, held back by the
    /// pump until the replay batch is released after `Subscribed`.
    replay_hold: Option<ReplayHold>,
    /// Numbers holds, so the pump ends only the hold of the batch it sends.
    next_replay_id: u64,
}

/// A released replay: the hold it ends, and its rows.
type ReplayBatch = (u64, Vec<TimelineLiveEvent>);

/// What the timeline pump holds while a replay is read.
#[derive(Default)]
struct ReplayHold {
    /// The replay whose release ends this hold. A replay that starts while
    /// an earlier one is still on its way to the pump joins its hold and
    /// takes over its id: the hold then ends with the later batch.
    id: u64,
    sessions: HashSet<VibexSessionId>,
    held: Vec<TimelineLiveEvent>,
    /// The live receiver lagged while holding: what was held is not whole,
    /// and the lag resync goes out after the replay, not ahead of
    /// `Subscribed`.
    lagged: bool,
}

/// A replay read and ready to go, released only once the `Subscribed` answer
/// is on the connection's outbound queue.
pub(crate) struct PendingReplay {
    pump: mpsc::UnboundedSender<ReplayBatch>,
    id: u64,
    events: Vec<TimelineLiveEvent>,
}

impl PendingReplay {
    /// Hands the batch (possibly empty) to the pump, which also ends the hold
    /// on the replayed sessions' live events, unless a later replay joined it.
    fn release(self) {
        let _ = self.pump.send((self.id, self.events));
    }
}

impl GatewaySubscriptions {
    /// Applies what a hello says this connection understands.
    pub(crate) fn apply_hello_capabilities(&mut self, capabilities: &[String]) {
        let advertised = |wanted: &str| capabilities.iter().any(|capability| capability == wanted);
        self.sidebar_event_payload = advertised(REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1);
        self.bot_events = advertised(REMOTE_CAPABILITY_BOT_EVENTS_V1);
        self.chunked_responses = advertised(REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1);
        self.event_batches = advertised(REMOTE_CAPABILITY_EVENT_BATCH_V1);
    }

    /// Whether the client reads `event_batch` frames (`event_batch_v1`). The
    /// desktop's Relay writer batches only for such a device.
    pub fn event_batches(&self) -> bool {
        self.event_batches
    }

    /// Whether the client reassembles chunked answers
    /// (`chunked_response_v1`).
    pub fn chunked_responses(&self) -> bool {
        self.chunked_responses
    }

    /// The event as this connection receives it.
    fn shape_event(&self, mut event: RemoteEventV2) -> RemoteEventV2 {
        if event.channel == "sidebar" && !self.sidebar_event_payload {
            event.payload = None;
        }
        event
    }

    fn wants_domain_event(&self, channel: &str) -> bool {
        if channel == "bot" && !self.bot_events {
            return false;
        }
        self.contains(channel)
    }

    fn contains(&self, topic: &str) -> bool {
        self.topics.contains(topic)
    }

    fn wants_timeline_session(&self, session_id: &VibexSessionId) -> bool {
        self.contains("agent_session")
            && self
                .timeline_sessions
                .as_ref()
                .is_none_or(|sessions| sessions.contains(session_id))
    }
}

/// Applies a subscription for an authenticated device. A device whose role
/// holds no action class (a compute worker) is subscribed to nothing: every
/// topic maps to a read it does not have.
fn update_device_subscriptions(
    subscriptions: &Arc<Mutex<GatewaySubscriptions>>,
    mut request: RemoteSubscribeRequestV2,
    auth: &RemoteAuthContext,
) -> RemoteSubscriptionAcceptedV2 {
    if !auth.device_role.grants_business_actions() {
        request.topics.clear();
        request.cursors.clear();
    }
    update_subscriptions(
        subscriptions,
        request,
        auth.device_role,
        auth.permission_level,
    )
}

/// Applies a subscription and answers what its `replay` cursors ask for
/// (`event_replay_v1`).
///
/// Without `replay` this is [`update_device_subscriptions`]: every topic the
/// client held a cursor for is answered with `ResyncRequired`. With it:
/// - `agent_session` is not resynced only when the client named the sessions
///   it holds (`timelines` not empty) and at least one is in scope. Each such
///   session gets the items it gained after its cursor, through the
///   connection's timeline pump, as ordinary live events. A position the
///   server cannot answer whole (see [`replay_agent_timelines`]) gets one
///   `ResyncRequired` with [`vibex_core::REMOTE_REPLAY_OUT_OF_RANGE`]. Without
///   timelines the handoff resync stays: nothing else would tell the client.
/// - `sidebar` is not resynced only when the client's catalogue revision is
///   the current one. Behind it, the handoff resync stays, so a client whose
///   route changed under it (Auto) still learns to read `ListSessionsSince`;
///   outside the change log it is answered with an out-of-range resync.
/// - Other topics keep their resync: they carry no replayable state.
///
/// Ordering: the replayed sessions' live events are held by the pump from
/// before the subscription takes effect until the batch is released, and the
/// batch is released (by the caller, through [`PendingReplay::release`]) only
/// after `Subscribed` is on the same outbound queue. So the client sees the
/// answer, then the replay, then the live events that followed it. The
/// out-of-range answers travel in `Subscribed` itself.
async fn subscribe_with_replay(
    state: &GatewayState,
    subscriptions: &Arc<Mutex<GatewaySubscriptions>>,
    mut request: RemoteSubscribeRequestV2,
    auth: &RemoteAuthContext,
    can_order: bool,
) -> (RemoteSubscriptionAcceptedV2, Option<PendingReplay>) {
    let replay = request.replay.take();
    let wants_timeline = request.topics.iter().any(|topic| topic == "agent_session");
    // Hold the named sessions' live events before the subscription can start
    // forwarding them.
    let pump = replay
        .as_ref()
        .filter(|replay| can_order && wants_timeline && !replay.timelines.is_empty())
        .and_then(|replay| {
            let mut active = subscriptions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let pump = active.timeline_replay.clone()?;
            active.next_replay_id = active.next_replay_id.wrapping_add(1);
            let id = active.next_replay_id;
            // An earlier replay's batch may still be on its way to the pump:
            // its hold is kept (what it holds must still follow that batch)
            // and now ends with this one.
            let hold = active.replay_hold.get_or_insert_with(ReplayHold::default);
            hold.id = id;
            hold.sessions.extend(
                replay
                    .timelines
                    .iter()
                    .map(|cursor| cursor.session_id.clone()),
            );
            Some((pump, id))
        });
    let mut accepted = update_device_subscriptions(subscriptions, request, auth);
    let Some(replay) = replay else {
        return (accepted, None);
    };
    let subscribed = |topic: &str| accepted.topics.iter().any(|accepted| accepted == topic);
    let timeline = subscribed("agent_session");
    let sidebar = subscribed("sidebar");
    let catalog = state.dispatcher.catalog_log();
    let catalog_current = replay.catalog.is_some_and(|cursor| {
        cursor.catalog_epoch == catalog.epoch() && cursor.revision == catalog.revision()
    });
    let catalog_in_range = replay.catalog.is_some_and(|cursor| {
        catalog_current || catalog.answers_delta(cursor.catalog_epoch, cursor.revision)
    });
    let cursors = {
        let subscriptions = subscriptions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        replay
            .timelines
            .iter()
            .filter(|cursor| subscriptions.wants_timeline_session(&cursor.session_id))
            .cloned()
            .collect::<Vec<_>>()
    };
    let replaying = timeline && !cursors.is_empty() && pump.is_some();
    let out_of_range = |domain: &str| RemoteResyncRequired {
        domain: domain.to_string(),
        generation: state.session_epoch,
        reason: vibex_core::REMOTE_REPLAY_OUT_OF_RANGE.to_string(),
        authoritative_operation: domain.to_string(),
    };
    accepted.resync_required.retain(|resync| {
        resync.generation == 0
            || !((replaying && resync.domain == "agent_session")
                || (catalog_current && resync.domain == "sidebar"))
    });
    if sidebar
        && replay.catalog.is_some()
        && !catalog_in_range
        && !accepted
            .resync_required
            .iter()
            .any(|resync| resync.domain == "sidebar")
    {
        accepted.resync_required.push(out_of_range("sidebar"));
    }
    let manager = state.dispatcher.state.agent_manager.clone();
    let pending = match (replaying, manager, pump) {
        (true, Some(manager), Some((pump, id))) => {
            let replay = replay_agent_timelines(&manager, &cursors).await;
            if replay.out_of_range {
                accepted.resync_required.push(out_of_range("agent_session"));
            }
            Some(PendingReplay {
                pump,
                id,
                events: replay.events,
            })
        }
        // Nothing to replay: end any hold right away, so held events flow.
        (_, _, Some((pump, id))) => Some(PendingReplay {
            pump,
            id,
            events: Vec::new(),
        }),
        _ => None,
    };
    (accepted, pending)
}

fn update_subscriptions(
    subscriptions: &Arc<Mutex<GatewaySubscriptions>>,
    request: RemoteSubscribeRequestV2,
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
) -> RemoteSubscriptionAcceptedV2 {
    let supported = gateway_topics();
    let mut accepted = Vec::new();
    let mut resync_required = Vec::new();
    let timeline_sessions = request
        .session_ids
        .map(|sessions| sessions.into_iter().collect::<HashSet<_>>());
    {
        let mut active = subscriptions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.topics.clear();
        active.timeline_sessions = timeline_sessions;
        for topic in request.topics {
            if supported.contains(&topic.as_str()) {
                if !subscription_topic_permitted(device_role, permission_level, &topic) {
                    continue;
                }
                if let Some(cursor) = request.cursors.iter().find(|cursor| cursor.domain == topic)
                    && cursor.generation != 0
                {
                    resync_required.push(RemoteResyncRequired {
                        domain: topic.clone(),
                        generation: cursor.generation,
                        reason: "route handoff requires an authoritative projection refresh"
                            .to_string(),
                        authoritative_operation: topic.clone(),
                    });
                }
                active.topics.insert(topic.clone());
                accepted.push(topic);
            } else {
                resync_required.push(RemoteResyncRequired {
                    domain: topic,
                    generation: 0,
                    reason: "topic is not supported by this server".to_string(),
                    authoritative_operation: "info".to_string(),
                });
            }
        }
    }
    RemoteSubscriptionAcceptedV2 {
        subscription_id: request.subscription_id,
        topics: accepted,
        resync_required,
    }
}

pub struct GatewayEventTasks {
    timeline: JoinHandle<()>,
    notifications: JoinHandle<()>,
    domains: JoinHandle<()>,
    relay_cleanup: Option<(ConnectionRegistry, RequestId)>,
}

impl std::fmt::Debug for GatewayEventTasks {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GatewayEventTasks")
            .field("timeline_finished", &self.timeline.is_finished())
            .field("notifications_finished", &self.notifications.is_finished())
            .field("domains_finished", &self.domains.is_finished())
            .field("has_relay_cleanup", &self.relay_cleanup.is_some())
            .finish()
    }
}

impl GatewayEventTasks {
    fn abort(&self) {
        self.timeline.abort();
        self.notifications.abort();
        self.domains.abort();
    }

    fn set_relay_cleanup(&mut self, registry: ConnectionRegistry, connection_id: RequestId) {
        self.relay_cleanup = Some((registry, connection_id));
    }
}

/// Dropping the owner must stop the event pumps and unregister any synthetic
/// Relay connection bound to them.
///
/// The Relay path hands the tasks' handles to no one: `relay_outbound` spawns
/// the forwarding loop and returns only the channel ends. Without this, a
/// session dropped by the desktop (a device reconnecting, or the whole relay
/// link going away) left both the event pumps and the `ConnectionRegistry`
/// entry alive, allowing reverse device RPCs to route onto a dead session and
/// time out.
impl Drop for GatewayEventTasks {
    fn drop(&mut self) {
        self.abort();
        if let Some((registry, connection_id)) = self.relay_cleanup.take() {
            registry.unregister(&connection_id);
        }
    }
}

/// Starts the agent event pumps that feed one connection.
///
/// A device whose role holds no action class (a compute worker) gets none:
/// it can subscribe to nothing, so a pump would only hold a broadcast
/// receiver open for it and could still push a lag `ResyncRequired`.
fn spawn_gateway_events(
    state: &GatewayState,
    outbound: mpsc::Sender<OutboundFrame>,
    subscriptions: Arc<Mutex<GatewaySubscriptions>>,
    auth: &RemoteAuthContext,
) -> GatewayEventTasks {
    if !auth.device_role.grants_business_actions() {
        return GatewayEventTasks {
            timeline: tokio::spawn(async {}),
            notifications: tokio::spawn(async {}),
            domains: tokio::spawn(async {}),
            relay_cleanup: None,
        };
    }
    let device_role = auth.device_role;
    let permission_level = auth.permission_level;
    let db_pool = state
        .dispatcher
        .state
        .agent_manager
        .as_ref()
        .map(|mgr| mgr.database_pool());
    let colleague_bot_event_origins =
        if crate::peer_requires_colleague_event_isolation_with_pool(db_pool, auth) {
            let fallback_device_origin = format!("peer:device:{}", auth.device_id.as_str());
            let mut origins = Vec::with_capacity(2);
            if let Some(pool) = db_pool {
                origins.push(crate::resolve_verified_peer_origin_from_pool(pool, auth));
            }
            if !origins.iter().any(|o| o == &fallback_device_origin) {
                origins.push(fallback_device_origin);
            }
            Some(origins)
        } else {
            None
        };
    GatewayEventTasks {
        timeline: spawn_timeline_events(
            state,
            outbound.clone(),
            subscriptions.clone(),
            device_role,
            permission_level,
        ),
        notifications: spawn_notification_events(
            state,
            outbound.clone(),
            subscriptions.clone(),
            device_role,
            permission_level,
        ),
        domains: spawn_domain_events(
            state,
            outbound,
            subscriptions,
            device_role,
            permission_level,
            colleague_bot_event_origins,
        ),
        relay_cleanup: None,
    }
}

fn spawn_notification_events(
    state: &GatewayState,
    outbound: mpsc::Sender<OutboundFrame>,
    subscriptions: Arc<Mutex<GatewaySubscriptions>>,
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
) -> JoinHandle<()> {
    if !permission_allows(
        device_role,
        permission_level,
        RemoteActionClass::ReadAgentSession,
    ) {
        return tokio::spawn(async {});
    }
    let Some(agent_manager) = state.dispatcher.state.agent_manager.clone() else {
        return tokio::spawn(async {});
    };
    let mut events = agent_manager.subscribe_notifications();
    let generation = state.session_epoch;
    tokio::spawn(async move {
        let mut sequence = 0_u64;
        loop {
            match events.recv().await {
                Ok(notification) => {
                    let subscribed = subscriptions
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .contains("agent_notification");
                    if !subscribed {
                        continue;
                    }
                    sequence = sequence.saturating_add(1).max(1);
                    let payload = match serde_json::to_value(notification) {
                        Ok(payload) => Some(payload),
                        Err(_) => continue,
                    };
                    let event = RemoteEventV2 {
                        event_id: EventId::new(),
                        channel: "agent_notification".to_string(),
                        generation,
                        sequence,
                        correlation_id: None,
                        payload,
                        emitted_at_ms: unix_timestamp_ms(),
                    };
                    if send_json(&outbound, RemoteJsonMessageV2::Event(event))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn spawn_timeline_events(
    state: &GatewayState,
    outbound: mpsc::Sender<OutboundFrame>,
    subscriptions: Arc<Mutex<GatewaySubscriptions>>,
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
) -> JoinHandle<()> {
    if !permission_allows(
        device_role,
        permission_level,
        RemoteActionClass::ReadAgentSession,
    ) {
        return tokio::spawn(async {});
    }
    let Some(agent_manager) = state.dispatcher.state.agent_manager.clone() else {
        return tokio::spawn(async {});
    };
    let mut events = agent_manager.subscribe();
    let generation = state.session_epoch;
    let (replay_sender, mut replayed) = mpsc::unbounded_channel::<ReplayBatch>();
    subscriptions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .timeline_replay = Some(replay_sender);
    tokio::spawn(async move {
        let mut domain_sequence = 0_u64;
        loop {
            let received = tokio::select! {
                biased;
                Some((id, batch)) = replayed.recv() => {
                    // The replay, then what was held while it was read. A
                    // hold a later replay joined stays until that one's
                    // batch: its rows then follow both.
                    let (held, lagged) = subscriptions
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .replay_hold
                        .take_if(|hold| hold.id == id)
                        .map(|hold| (hold.held, hold.lagged))
                        .unwrap_or_default();
                    let held = held_after_replay(&batch, held);
                    for event in batch.into_iter().chain(held) {
                        let wanted = subscriptions
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .wants_timeline_session(&event.session_id);
                        let Ok(event) = remote_timeline_event(event) else {
                            continue;
                        };
                        if wanted
                            && send_json(
                                &outbound,
                                RemoteJsonMessageV2::Event(timeline_domain_event(
                                    event,
                                    generation,
                                    &mut domain_sequence,
                                )),
                            )
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    if lagged
                        && send_json(&outbound, timeline_lag_resync(generation))
                            .await
                            .is_err()
                    {
                        return;
                    }
                    continue;
                }
                received = events.recv() => received,
            };
            match received {
                Ok(event) => {
                    let wanted = {
                        let mut subscriptions = subscriptions
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Some(hold) = subscriptions.replay_hold.as_mut()
                            && hold.sessions.contains(&event.session_id)
                        {
                            hold.held.push(event.clone());
                            false
                        } else {
                            subscriptions.wants_timeline_session(&event.session_id)
                        }
                    };
                    if !wanted {
                        continue;
                    }
                    let Ok(event) = remote_timeline_event(event) else {
                        continue;
                    };
                    let message = RemoteJsonMessageV2::Event(timeline_domain_event(
                        event,
                        generation,
                        &mut domain_sequence,
                    ));
                    if send_json(&outbound, message).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // While a replay is read, the resync waits for it: it
                    // must not reach the client ahead of `Subscribed`.
                    let holding = subscriptions
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .replay_hold
                        .as_mut()
                        .map(|hold| hold.lagged = true)
                        .is_some();
                    if !holding {
                        let _ = send_json(&outbound, timeline_lag_resync(generation)).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn timeline_lag_resync(generation: u64) -> RemoteJsonMessageV2 {
    RemoteJsonMessageV2::Control(RemoteControlMessageV2::ResyncRequired(
        RemoteResyncRequired {
            domain: "agent_session".to_string(),
            generation,
            reason: "live event queue lagged".to_string(),
            authoritative_operation: "agent_session".to_string(),
        },
    ))
}

/// The live events held during a replay that still need to go after it.
///
/// Only a session's newest row changes in place, so a held row below the
/// newest replayed one is already in the batch. Of the rows left, only the
/// last version of each is kept (it is the newest write), and a newest
/// replayed row the client is about to receive unchanged is not sent twice.
fn held_after_replay(
    batch: &[TimelineLiveEvent],
    held: Vec<TimelineLiveEvent>,
) -> Vec<TimelineLiveEvent> {
    let mut newest = HashMap::<&VibexSessionId, &TimelineLiveEvent>::new();
    for event in batch {
        let entry = newest.entry(&event.session_id).or_insert(event);
        if event.sequence >= entry.sequence {
            *entry = event;
        }
    }
    let mut seen = HashSet::<(VibexSessionId, i64)>::new();
    let mut kept = held
        .into_iter()
        .rev()
        .filter(|event| seen.insert((event.session_id.clone(), event.sequence)))
        .filter(|event| match newest.get(&event.session_id) {
            None => true,
            Some(replayed) => {
                event.sequence > replayed.sequence
                    || (event.sequence == replayed.sequence && event.item != replayed.item)
            }
        })
        .collect::<Vec<_>>();
    kept.reverse();
    kept
}

fn timeline_domain_event(
    event: RemoteLiveEventEnvelope,
    generation: u64,
    domain_sequence: &mut u64,
) -> RemoteEventV2 {
    *domain_sequence = domain_sequence.saturating_add(1).max(1);
    RemoteEventV2 {
        event_id: event.event_id,
        channel: "agent_session".to_string(),
        generation,
        sequence: *domain_sequence,
        correlation_id: event.correlation_id,
        payload: event.payload,
        emitted_at_ms: event.emitted_at_ms,
    }
}

/// Enforces tenant isolation for `PeerBotOnly` / `RestrictedPeer` subscribers
/// on the `"bot"` domain event channel: forwards only `peer_collaboration_updated`
/// frames explicitly addressed to `verified_origin`, dropping all private local
/// Bot events (`needs_you_updated`, `bot_updated`, `memory_changed`, other peers).
fn bot_event_allowed_for_colleague_peer(
    event: &RemoteEventV2,
    verified_origins: &[String],
) -> bool {
    if event.channel != "bot" {
        return true;
    }
    let Some(payload) = event.payload.as_ref() else {
        return false;
    };
    let Some(kind) = payload.get("type").and_then(JsonValue::as_str) else {
        return false;
    };
    if kind != "peer_collaboration_updated" {
        return false;
    }
    payload
        .get("event")
        .and_then(|inner| inner.get("targetOriginInstanceId"))
        .and_then(JsonValue::as_str)
        .is_some_and(|target| verified_origins.iter().any(|origin| target == origin))
}

fn spawn_domain_events(
    state: &GatewayState,
    outbound: mpsc::Sender<OutboundFrame>,
    subscriptions: Arc<Mutex<GatewaySubscriptions>>,
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
    colleague_bot_event_origins: Option<Vec<String>>,
) -> JoinHandle<()> {
    let mut events = state.domain_events.subscribe();
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let event = {
                        let subscriptions = subscriptions
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        subscriptions
                            .wants_domain_event(&event.channel)
                            .then(|| subscriptions.shape_event(event))
                    };
                    if let Some(event) = event
                        && domain_event_permitted(device_role, permission_level, &event.channel)
                        && colleague_bot_event_origins
                            .as_deref()
                            .is_none_or(|origins| {
                                bot_event_allowed_for_colleague_peer(&event, origins)
                            })
                        && send_json(&outbound, RemoteJsonMessageV2::Event(event))
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let active = {
                        let subscriptions = subscriptions
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        [
                            "file", "git", "sidebar", "provider", "device", "bot", "runtime",
                        ]
                        .into_iter()
                        .filter(|topic| {
                            subscriptions.wants_domain_event(topic)
                                && domain_event_permitted(device_role, permission_level, topic)
                        })
                        .collect::<Vec<_>>()
                    };
                    for domain in active {
                        if send_json(
                            &outbound,
                            RemoteJsonMessageV2::Control(RemoteControlMessageV2::ResyncRequired(
                                RemoteResyncRequired {
                                    domain: domain.to_string(),
                                    generation: 0,
                                    reason: "domain event queue lagged".to_string(),
                                    authoritative_operation: domain.to_string(),
                                },
                            )),
                        )
                        .await
                        .is_err()
                        {
                            return;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn permission_allows(
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
    action: RemoteActionClass,
) -> bool {
    remote_device_action_allowed(device_role, permission_level, action)
}

fn subscription_topic_permitted(
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
    topic: &str,
) -> bool {
    if topic == "bot" {
        return permission_allows(
            device_role,
            permission_level,
            RemoteActionClass::ReadAgentSession,
        ) || permission_allows(
            device_role,
            permission_level,
            RemoteActionClass::PeerBotCollaborate,
        );
    }
    let action = match topic {
        "agent_session" | "agent_notification" | "runtime" | "sidebar" => {
            RemoteActionClass::ReadAgentSession
        }
        "terminal" | "file" | "git" => RemoteActionClass::ReadProject,
        "provider" | "scheduled" | "automation" => RemoteActionClass::ReadProviderSettings,
        "device" => RemoteActionClass::ReadDeviceManagement,
        _ => return false,
    };
    permission_allows(device_role, permission_level, action)
}

fn domain_event_permitted(
    device_role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
    channel: &str,
) -> bool {
    if channel == "bot" {
        return permission_allows(
            device_role,
            permission_level,
            RemoteActionClass::ReadAgentSession,
        ) || permission_allows(
            device_role,
            permission_level,
            RemoteActionClass::PeerBotCollaborate,
        );
    }
    let action = match channel {
        "file" | "git" => RemoteActionClass::ReadProject,
        "sidebar" | "runtime" => RemoteActionClass::ReadAgentSession,
        "provider" | "scheduled" | "automation" => RemoteActionClass::ReadProviderSettings,
        "device" => RemoteActionClass::ReadDeviceManagement,
        _ => return false,
    };
    permission_allows(device_role, permission_level, action)
}

fn spawn_terminal_stream(
    manager: TerminalManager,
    terminal_id: TerminalId,
    stream_id: String,
    after_sequence: u64,
    generation: u64,
    outbound: mpsc::Sender<OutboundFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut next_sequence = after_sequence.max(1);
        let mut dropped_chunks = 0;
        let mut interval = tokio::time::interval(Duration::from_millis(40));
        loop {
            interval.tick().await;
            let requested = i64::try_from(next_sequence).unwrap_or(i64::MAX);
            let snapshot = match manager.raw_snapshot_from(&terminal_id, requested) {
                Ok(snapshot) => snapshot,
                Err(_) => {
                    let eof = RemoteBinaryFrame {
                        header: RemoteBinaryFrameHeader {
                            protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                            kind: RemoteBinaryFrameKind::TerminalOutput,
                            stream_id: stream_id.clone(),
                            request_id: None,
                            generation,
                            sequence: next_sequence,
                            offset: 0,
                            total_size: None,
                            snapshot: false,
                            end_of_stream: true,
                            checksum_sha256: None,
                            payload_length: 0,
                        },
                        payload: Vec::new(),
                    };
                    if let Ok(encoded) = eof.encode() {
                        let _ = outbound.send(OutboundFrame::Binary(encoded)).await;
                    }
                    break;
                }
            };
            let is_running = snapshot.session.status == vibex_core::TerminalStatus::Running;
            let first_sequence = snapshot
                .chunks
                .first()
                .and_then(|chunk| u64::try_from(chunk.sequence).ok());
            let reset = next_sequence > u64::try_from(snapshot.next_sequence).unwrap_or_default()
                || first_sequence.is_some_and(|sequence| sequence > next_sequence)
                || snapshot.dropped_chunks > dropped_chunks;
            dropped_chunks = snapshot.dropped_chunks;
            for (index, chunk) in snapshot.chunks.into_iter().enumerate() {
                let Ok(sequence) = u64::try_from(chunk.sequence) else {
                    continue;
                };
                let frame = RemoteBinaryFrame {
                    header: RemoteBinaryFrameHeader {
                        protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                        kind: RemoteBinaryFrameKind::TerminalOutput,
                        stream_id: stream_id.clone(),
                        request_id: None,
                        generation,
                        sequence,
                        offset: 0,
                        total_size: None,
                        snapshot: reset && index == 0,
                        end_of_stream: false,
                        checksum_sha256: None,
                        payload_length: 0,
                    },
                    payload: chunk.data,
                };
                let Ok(encoded) = frame.encode() else {
                    continue;
                };
                if outbound.send(OutboundFrame::Binary(encoded)).await.is_err() {
                    return;
                }
                next_sequence = sequence.saturating_add(1);
            }
            if !is_running {
                let eof = RemoteBinaryFrame {
                    header: RemoteBinaryFrameHeader {
                        protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                        kind: RemoteBinaryFrameKind::TerminalOutput,
                        stream_id: stream_id.clone(),
                        request_id: None,
                        generation,
                        sequence: next_sequence,
                        offset: 0,
                        total_size: None,
                        snapshot: false,
                        end_of_stream: true,
                        checksum_sha256: None,
                        payload_length: 0,
                    },
                    payload: Vec::new(),
                };
                if let Ok(encoded) = eof.encode() {
                    let _ = outbound.send(OutboundFrame::Binary(encoded)).await;
                }
                break;
            }
        }
    })
}

fn spawn_relay_terminal_stream(
    manager: TerminalManager,
    terminal_id: TerminalId,
    stream_id: String,
    after_sequence: u64,
    generation: u64,
    outbound: mpsc::Sender<RelayRemoteOutbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut next_sequence = after_sequence.max(1);
        let mut dropped_chunks = 0;
        let mut interval = tokio::time::interval(Duration::from_millis(40));
        loop {
            interval.tick().await;
            let requested = i64::try_from(next_sequence).unwrap_or(i64::MAX);
            let snapshot = match manager.raw_snapshot_from(&terminal_id, requested) {
                Ok(snapshot) => snapshot,
                Err(_) => {
                    let eof = RemoteBinaryFrame {
                        header: RemoteBinaryFrameHeader {
                            protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                            kind: RemoteBinaryFrameKind::TerminalOutput,
                            stream_id: stream_id.clone(),
                            request_id: None,
                            generation,
                            sequence: next_sequence,
                            offset: 0,
                            total_size: None,
                            snapshot: false,
                            end_of_stream: true,
                            checksum_sha256: None,
                            payload_length: 0,
                        },
                        payload: Vec::new(),
                    };
                    if let Ok(encoded) = eof.encode() {
                        let _ = outbound.send(RelayRemoteOutbound::Binary(encoded)).await;
                    }
                    break;
                }
            };
            let is_running = snapshot.session.status == vibex_core::TerminalStatus::Running;
            let first_sequence = snapshot
                .chunks
                .first()
                .and_then(|chunk| u64::try_from(chunk.sequence).ok());
            let reset = next_sequence > u64::try_from(snapshot.next_sequence).unwrap_or_default()
                || first_sequence.is_some_and(|sequence| sequence > next_sequence)
                || snapshot.dropped_chunks > dropped_chunks;
            dropped_chunks = snapshot.dropped_chunks;
            for (index, chunk) in snapshot.chunks.into_iter().enumerate() {
                let Ok(sequence) = u64::try_from(chunk.sequence) else {
                    continue;
                };
                let frame = RemoteBinaryFrame {
                    header: RemoteBinaryFrameHeader {
                        protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                        kind: RemoteBinaryFrameKind::TerminalOutput,
                        stream_id: stream_id.clone(),
                        request_id: None,
                        generation,
                        sequence,
                        offset: 0,
                        total_size: None,
                        snapshot: reset && index == 0,
                        end_of_stream: false,
                        checksum_sha256: None,
                        payload_length: 0,
                    },
                    payload: chunk.data,
                };
                let Ok(encoded) = frame.encode() else {
                    continue;
                };
                if outbound
                    .send(RelayRemoteOutbound::Binary(encoded))
                    .await
                    .is_err()
                {
                    return;
                }
                next_sequence = sequence.saturating_add(1);
            }
            if !is_running {
                let eof = RemoteBinaryFrame {
                    header: RemoteBinaryFrameHeader {
                        protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                        kind: RemoteBinaryFrameKind::TerminalOutput,
                        stream_id: stream_id.clone(),
                        request_id: None,
                        generation,
                        sequence: next_sequence,
                        offset: 0,
                        total_size: None,
                        snapshot: false,
                        end_of_stream: true,
                        checksum_sha256: None,
                        payload_length: 0,
                    },
                    payload: Vec::new(),
                };
                if let Ok(encoded) = eof.encode() {
                    let _ = outbound.send(RelayRemoteOutbound::Binary(encoded)).await;
                }
                break;
            }
        }
    })
}

fn parse_browser_capture_quality(scope_id: Option<&str>) -> vibex_core::BrowserCaptureQuality {
    match scope_id.map(str::trim) {
        Some("high") => vibex_core::BrowserCaptureQuality::High,
        _ => vibex_core::BrowserCaptureQuality::Standard,
    }
}

fn parse_computer_attachment_session(resource_id: &str) -> Option<vibex_core::ComputerSessionId> {
    let trimmed = resource_id.trim();
    if trimmed.is_empty() || trimmed == "active" {
        None
    } else {
        vibex_core::ComputerSessionId::parse(trimmed.to_string()).ok()
    }
}

fn spawn_browser_frame_stream(
    mut rx: mpsc::Receiver<(vibex_core::BrowserFrame, u64)>,
    stream_id: String,
    generation: u64,
    outbound: mpsc::Sender<OutboundFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_sequence = 0u64;
        while let Some((frame, dropped)) = rx.recv().await {
            let sequence = frame.sequence;
            last_sequence = sequence;
            let Ok(payload) = vibex_core::encode_browser_frame_wire(&frame, dropped) else {
                continue;
            };
            let wire = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::BrowserFrame,
                    stream_id: stream_id.clone(),
                    request_id: None,
                    generation,
                    sequence,
                    offset: 0,
                    total_size: None,
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: 0,
                },
                payload,
            };
            let Ok(encoded) = wire.encode() else {
                continue;
            };
            if outbound.send(OutboundFrame::Binary(encoded)).await.is_err() {
                return;
            }
        }
        let eof = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::BrowserFrame,
                stream_id,
                request_id: None,
                generation,
                sequence: last_sequence.saturating_add(1),
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: Vec::new(),
        };
        if let Ok(encoded) = eof.encode() {
            let _ = outbound.send(OutboundFrame::Binary(encoded)).await;
        }
    })
}

fn spawn_relay_browser_frame_stream(
    mut rx: mpsc::Receiver<(vibex_core::BrowserFrame, u64)>,
    stream_id: String,
    generation: u64,
    outbound: mpsc::Sender<RelayRemoteOutbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_sequence = 0u64;
        while let Some((frame, dropped)) = rx.recv().await {
            let sequence = frame.sequence;
            last_sequence = sequence;
            let Ok(payload) = vibex_core::encode_browser_frame_wire(&frame, dropped) else {
                continue;
            };
            let wire = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::BrowserFrame,
                    stream_id: stream_id.clone(),
                    request_id: None,
                    generation,
                    sequence,
                    offset: 0,
                    total_size: None,
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: 0,
                },
                payload,
            };
            let Ok(encoded) = wire.encode() else {
                continue;
            };
            if outbound
                .send(RelayRemoteOutbound::Binary(encoded))
                .await
                .is_err()
            {
                return;
            }
        }
        let eof = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::BrowserFrame,
                stream_id,
                request_id: None,
                generation,
                sequence: last_sequence.saturating_add(1),
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: Vec::new(),
        };
        if let Ok(encoded) = eof.encode() {
            let _ = outbound.send(RelayRemoteOutbound::Binary(encoded)).await;
        }
    })
}

fn spawn_phone_frame_stream(
    mut rx: mpsc::Receiver<vibex_core::PhoneLiveFrame>,
    stream_id: String,
    generation: u64,
    outbound: mpsc::Sender<OutboundFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_sequence = 0u64;
        while let Some(frame) = rx.recv().await {
            last_sequence = frame.sequence;
            let wire = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                    stream_id: stream_id.clone(),
                    request_id: None,
                    generation,
                    sequence: frame.sequence,
                    offset: 0,
                    total_size: None,
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: 0,
                },
                payload: frame.bytes,
            };
            let Ok(encoded) = wire.encode() else {
                continue;
            };
            if outbound.send(OutboundFrame::Binary(encoded)).await.is_err() {
                return;
            }
        }
        let eof = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                stream_id,
                request_id: None,
                generation,
                sequence: last_sequence.saturating_add(1),
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: Vec::new(),
        };
        if let Ok(encoded) = eof.encode() {
            let _ = outbound.send(OutboundFrame::Binary(encoded)).await;
        }
    })
}

fn spawn_relay_phone_frame_stream(
    mut rx: mpsc::Receiver<vibex_core::PhoneLiveFrame>,
    stream_id: String,
    generation: u64,
    outbound: mpsc::Sender<RelayRemoteOutbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_sequence = 0u64;
        while let Some(frame) = rx.recv().await {
            last_sequence = frame.sequence;
            let wire = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                    stream_id: stream_id.clone(),
                    request_id: None,
                    generation,
                    sequence: frame.sequence,
                    offset: 0,
                    total_size: None,
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: 0,
                },
                payload: frame.bytes,
            };
            let Ok(encoded) = wire.encode() else {
                continue;
            };
            if outbound
                .send(RelayRemoteOutbound::Binary(encoded))
                .await
                .is_err()
            {
                return;
            }
        }
        let eof = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                stream_id,
                request_id: None,
                generation,
                sequence: last_sequence.saturating_add(1),
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: Vec::new(),
        };
        if let Ok(encoded) = eof.encode() {
            let _ = outbound.send(RelayRemoteOutbound::Binary(encoded)).await;
        }
    })
}

fn spawn_computer_frame_stream(
    mut rx: mpsc::Receiver<vibex_core::ComputerFrame>,
    stream_id: String,
    generation: u64,
    outbound: mpsc::Sender<OutboundFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_sequence = 0u64;
        while let Some(frame) = rx.recv().await {
            last_sequence = frame.sequence;
            let Ok(payload) = vibex_core::encode_computer_frame_wire(&frame) else {
                continue;
            };
            let wire = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::ComputerFrame,
                    stream_id: stream_id.clone(),
                    request_id: None,
                    generation,
                    sequence: frame.sequence,
                    offset: 0,
                    total_size: None,
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: 0,
                },
                payload,
            };
            let Ok(encoded) = wire.encode() else {
                continue;
            };
            if outbound.send(OutboundFrame::Binary(encoded)).await.is_err() {
                return;
            }
        }
        let eof = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::ComputerFrame,
                stream_id,
                request_id: None,
                generation,
                sequence: last_sequence.saturating_add(1),
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: Vec::new(),
        };
        if let Ok(encoded) = eof.encode() {
            let _ = outbound.send(OutboundFrame::Binary(encoded)).await;
        }
    })
}

fn spawn_relay_computer_frame_stream(
    mut rx: mpsc::Receiver<vibex_core::ComputerFrame>,
    stream_id: String,
    generation: u64,
    outbound: mpsc::Sender<RelayRemoteOutbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_sequence = 0u64;
        while let Some(frame) = rx.recv().await {
            last_sequence = frame.sequence;
            let Ok(payload) = vibex_core::encode_computer_frame_wire(&frame) else {
                continue;
            };
            let wire = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::ComputerFrame,
                    stream_id: stream_id.clone(),
                    request_id: None,
                    generation,
                    sequence: frame.sequence,
                    offset: 0,
                    total_size: None,
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: 0,
                },
                payload,
            };
            let Ok(encoded) = wire.encode() else {
                continue;
            };
            if outbound
                .send(RelayRemoteOutbound::Binary(encoded))
                .await
                .is_err()
            {
                return;
            }
        }
        let eof = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::ComputerFrame,
                stream_id,
                request_id: None,
                generation,
                sequence: last_sequence.saturating_add(1),
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: Vec::new(),
        };
        if let Ok(encoded) = eof.encode() {
            let _ = outbound.send(RelayRemoteOutbound::Binary(encoded)).await;
        }
    })
}

async fn handle_active_binary(
    state: &GatewayState,
    ticket: &WsTicketRecord,
    encoded: &[u8],
    outbound: &mpsc::Sender<OutboundFrame>,
    sequences: &mut HashMap<(String, u64), u64>,
) -> VibexResult<()> {
    let frame = RemoteBinaryFrame::decode(encoded)?;
    let key = (frame.header.stream_id.clone(), frame.header.generation);
    let is_live_phone_stream = frame.header.kind == RemoteBinaryFrameKind::PhoneScreenFrame
        && frame.header.request_id.is_none()
        && frame
            .header
            .stream_id
            .starts_with(REMOTE_PHONE_STREAM_ID_PREFIX);
    if let Some(previous) = sequences.get(&key) {
        if frame.header.sequence <= *previous {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_binary_replay_detected",
                "remote binary frame sequence was already processed",
            ));
        }
        // Live phone previews are intentionally lossy (latest-value), so a
        // dropped intermediate frame advances sequence monotonically without
        // tearing down the session; ordered streams still enforce +1.
        if !is_live_phone_stream && frame.header.sequence != previous.saturating_add(1) {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_binary_sequence_gap",
                "remote binary frame sequence has a gap",
            ));
        }
    }

    match frame.header.kind {
        RemoteBinaryFrameKind::TerminalInput => {
            let terminal_id = TerminalId::parse(frame.header.stream_id.clone())?;
            if frame.header.generation != state.session_epoch {
                return Err(VibexError::conflict(
                    "remote_binary_generation_stale",
                    "remote binary frame belongs to a stale connection generation",
                ));
            }
            let connection = state.db_pool.open_migrated()?;
            let auth = authenticate_active_ticket(state, ticket)?;
            RemoteTrustService::authorize_action(
                &connection,
                &auth,
                RemoteActionClass::MutateTerminal,
                frame.header.request_id.clone(),
                None,
            )?;
            let write_result = terminal_manager(&state.dispatcher)
                .ok_or_else(|| {
                    VibexError::capability(
                        "remote_terminal_unavailable",
                        "remote Terminal runtime is unavailable",
                    )
                })?
                .write_bytes(&terminal_id, &frame.payload);
            if !write_result.is_ok()
                || frame.header.request_id.is_some()
                || should_audit_streaming_terminal_input(&auth.device_id, &terminal_id)
            {
                audit_terminal_binary_input(
                    &connection,
                    &auth,
                    &terminal_id,
                    frame.header.request_id.clone(),
                    write_result.is_ok(),
                )?;
            }
            write_result?;
            sequences.insert(key, frame.header.sequence);
            if let Some(request_id) = frame.header.request_id {
                let response = RemoteRpcResponseV2 {
                    request_id,
                    correlation_id: None,
                    payload: Some(serde_json::json!({
                        "written": true,
                        "sequence": frame.header.sequence,
                    })),
                    error: None,
                    metadata: RemoteRpcResultMetadata {
                        generation: Some(frame.header.generation),
                        cursor: Some(frame.header.sequence),
                        ..RemoteRpcResultMetadata::default()
                    },
                    completed_at_ms: unix_timestamp_ms(),
                };
                let _ = send_json(outbound, RemoteJsonMessageV2::RpcResponse(response)).await;
            }
            Ok(())
        }
        RemoteBinaryFrameKind::FileUploadChunk => Err(VibexError::capability(
            "remote_file_binary_upload_not_enabled",
            "binary file upload is not enabled by this server",
        )),
        // Browser frames and input are a later phase. Rejecting them with an
        // explicit capability error is the honest answer: the client learns the
        // transport is not enabled instead of waiting for frames that never
        // arrive.
        RemoteBinaryFrameKind::PhoneScreenFrame => {
            let auth = authenticate_active_ticket(state, ticket)?;
            // Screen frames come from a phone. A compute worker has no screen
            // and must not feed the runtime's phone tooling.
            if !auth.device_role.is_client() {
                return Err(device_role_frame_forbidden("phone screen frames"));
            }
            // A frame with a request id answers one `observe`; a frame on a
            // stream id is one picture of a live stream the device is pushing.
            // The two are told apart by the id, so a still never lands in the
            // stream and a stream frame never waits for a request that is not
            // coming.
            let Some(request_id) = frame.header.request_id else {
                if !frame
                    .header
                    .stream_id
                    .starts_with(REMOTE_PHONE_STREAM_ID_PREFIX)
                {
                    return Err(VibexError::validation(
                        "remote_phone_frame_missing_request_id",
                        "a PhoneScreenFrame outside a live stream requires a requestId correlating to an active device RPC",
                    ));
                }
                // A live stream is the one phone feature whose cost grows with
                // how long it runs, so the Relay leg honours the operator's
                // switch. Refusing here rather than at `stream_start` keeps the
                // check on the path that actually spends the bandwidth: a stream
                // the phone started on its own cannot slip past it.
                if ticket.relay_authenticated {
                    let server_preview_allowed = state
                        .relay_server_live_preview
                        .load(std::sync::atomic::Ordering::Acquire);
                    if !server_preview_allowed {
                        return Err(VibexError::capability(
                            "remote_relay_server_live_preview_disabled",
                            "live phone preview is disabled by the Relay server",
                        ));
                    }
                    let relay_preview_allowed = state
                        .relay_live_preview
                        .load(std::sync::atomic::Ordering::Acquire);
                    if !relay_preview_allowed {
                        return Err(VibexError::capability(
                            "remote_relay_live_preview_disabled",
                            "live phone preview is disabled over the Relay on this runtime",
                        ));
                    }
                }
                let meta = frame
                    .header
                    .total_size
                    .map(|total| serde_json::json!({ "totalSize": total }));
                let ack_stream_id = frame.header.stream_id.clone();
                let ack_sequence = frame.header.sequence;
                let device_id = auth.device_id;
                let _ = state.registry.phone_frames.send(InboundPhoneFrame {
                    device_id: device_id.clone(),
                    stream_id: frame.header.stream_id,
                    sequence: ack_sequence,
                    jpeg: frame.payload,
                    meta,
                    received_at_ms: unix_timestamp_ms(),
                });
                sequences.insert(key, ack_sequence);
                if state
                    .registry
                    .device_has_capability(&device_id, REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1)
                {
                    let _ = send_json(
                        outbound,
                        RemoteJsonMessageV2::Control(RemoteControlMessageV2::FrameAck(
                            RemotePhoneFrameAckV2 {
                                stream_id: ack_stream_id,
                                sequence: ack_sequence,
                            },
                        )),
                    )
                    .await;
                }
                return Ok(());
            };
            let _attached =
                state
                    .registry
                    .attach_device_frame(&auth.device_id, &request_id, frame.payload);
            sequences.insert(key, frame.header.sequence);
            Ok(())
        }
        RemoteBinaryFrameKind::BrowserFrame | RemoteBinaryFrameKind::BrowserInput => {
            Err(VibexError::capability(
                "remote_browser_transport_not_enabled",
                "the remote browser frame transport is not enabled by this server",
            ))
        }
        RemoteBinaryFrameKind::TerminalOutput
        | RemoteBinaryFrameKind::TerminalSnapshot
        | RemoteBinaryFrameKind::FileDownloadChunk
        | RemoteBinaryFrameKind::FileSnapshot
        | RemoteBinaryFrameKind::ComputerFrame
        | RemoteBinaryFrameKind::Unknown => Err(VibexError::validation(
            "remote_binary_direction_invalid",
            "client sent a server-only or unknown binary frame kind",
        )),
    }
}

fn should_audit_streaming_terminal_input(
    device_id: &vibex_core::DeviceId,
    terminal_id: &TerminalId,
) -> bool {
    const WINDOW_MS: i64 = 15_000;
    static WINDOWS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<(String, String), i64>>,
    > = std::sync::OnceLock::new();
    let now_ms = unix_timestamp_ms();
    let map = WINDOWS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() > 256 {
        guard.retain(|_, last| now_ms.saturating_sub(*last) < WINDOW_MS * 4);
    }
    let key = (
        device_id.as_str().to_string(),
        terminal_id.as_str().to_string(),
    );
    match guard.get_mut(&key) {
        Some(last) if now_ms.saturating_sub(*last) < WINDOW_MS => false,
        Some(last) => {
            *last = now_ms;
            true
        }
        None => {
            guard.insert(key, now_ms);
            true
        }
    }
}

fn audit_terminal_binary_input(
    connection: &vibex_db::DbConnection,
    auth: &RemoteAuthContext,
    terminal_id: &TerminalId,
    request_id: Option<RequestId>,
    succeeded: bool,
) -> VibexResult<()> {
    RemoteTrustService::insert_audit(
        connection,
        Some(auth.device_id.clone()),
        if succeeded {
            vibex_core::RemoteAuditAction::MutationAllowed
        } else {
            vibex_core::RemoteAuditAction::MutationDenied
        },
        vibex_core::RemoteAuditTargetKind::Terminal,
        Some(terminal_id.as_str().to_string()),
        if succeeded {
            vibex_core::RemoteAuditOutcome::Allowed
        } else {
            vibex_core::RemoteAuditOutcome::Failed
        },
        "Terminal binary input",
        request_id,
        None,
    )
}

/// Runs an RPC on a Tokio blocking worker when running on a multi-threaded
/// runtime so synchronous SQLite/filesystem/git work inside RPC handlers never
/// starves the async worker threads servicing WebSocket reads, heartbeats, and
/// live event streams.
///
/// The whole RPC is bounded by its timeout class (10/30/120 s, the same
/// budgets the client waits), and the caller gets `remote_rpc_timeout` and
/// frees its slot at that deadline even when the handler is stuck in
/// synchronous work. When the deadline passes, or the caller drops this
/// future because the connection closed, a request the server classifies as
/// read-only (`rpc_is_cancellable`) is cancelled at its next await point.
/// Anything else is left to finish on its worker instead: cutting a mutation
/// short could apply half of it, and finishing lets its idempotency record
/// answer the client's retry. On a current-thread runtime (tests) the RPC
/// runs inline and is always cancelled.
async fn run_rpc_isolated(
    state: GatewayState,
    proof: RemoteAuthProof,
    device_role: RemoteDeviceRole,
    request: RemoteRpcRequestV2,
    connection_auth: Option<ConnectionAuth>,
) -> RemoteRpcResponseV2 {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    let deadline = rpc_timeout(request.timeout_class);
    let cancellable = rpc_is_cancellable(&request);
    // The same classification decides which reads may be audited in
    // aggregate: a request that is not provably read-only is audited per call.
    let read_only = cancellable;
    let handle = tokio::runtime::Handle::current();
    let outcome = if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
        // Dropped when this future completes or is dropped; a read watching
        // the receiver then stops at its next await point.
        let (_cancel, cancelled) = oneshot::channel::<()>();
        let blocking_handle = handle.clone();
        let worker = tokio::task::spawn_blocking(move || {
            blocking_handle.block_on(connection_auth::run_scoped(
                connection_auth,
                read_only,
                async move {
                    if !cancellable {
                        return Some(
                            Box::pin(process_rpc(&state, &proof, device_role, request)).await,
                        );
                    }
                    tokio::select! {
                        biased;
                        _ = cancelled => None,
                        response = Box::pin(process_rpc(&state, &proof, device_role, request)) => Some(response),
                    }
                },
            ))
        });
        match tokio::time::timeout(deadline, worker).await {
            Ok(Ok(Some(response))) => return response,
            Ok(Ok(None)) => Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_rpc_cancelled",
                "remote RPC was cancelled before it finished",
            )),
            Ok(Err(error)) => Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_rpc_worker_failed",
                format!("remote RPC worker did not finish: {error}"),
            )),
            Err(_) => Err(rpc_timeout_error(deadline)),
        }
    } else {
        tokio::time::timeout(
            deadline,
            connection_auth::run_scoped(
                connection_auth,
                read_only,
                Box::pin(process_rpc(&state, &proof, device_role, request)),
            ),
        )
        .await
        .map_err(|_| rpc_timeout_error(deadline))
    };
    match outcome {
        Ok(response) => response,
        Err(error) => rpc_error_response(request_id, correlation_id, error),
    }
}

/// Whether `run_rpc_isolated` may cancel this RPC part-way, at its deadline
/// or when its connection closes.
///
/// Decided on the server from the operation itself: only a request the
/// authority classifies as read-only (`is_read_only`, an exhaustive match per
/// request type, delegating Bot and Forge passthroughs to their inner action's
/// `is_read_only`) is cancellable. A mutation contract on the request can only
/// make this stricter, so a mutating operation is never cancelled even when an
/// older client leaves `mutation` out. A payload that does not decode, an
/// unknown operation, and mutating or sensitive Bot/Forge actions are not
/// cancellable.
/// The classification lives in `vibex-core`
/// ([`RemoteRpcRequestV2::is_read_only`]), so a client decides with the same
/// rule what it may compress; it runs after the connection's proof was
/// filled in, so a request that left its own out is classified the same.
fn rpc_is_cancellable(request: &RemoteRpcRequestV2) -> bool {
    request.is_read_only()
}

/// Whether the answer to `request` may be sent compressed
/// (`frame_deflate_v1`).
///
/// Compression must never mix a secret with text an attacker can influence
/// in one frame, because the frame's size would then leak the secret. Every
/// answer that carries one comes from a request that is not read-only: the
/// provider credential and profile secret reads, operator token issue,
/// rotate and reveal, pairing offers and claims. So only read-only requests
/// (the exhaustive classification of [`rpc_is_cancellable`]) qualify, and
/// device management, whose read-only answers include pairing offers and
/// verification codes, is excluded outright. A request that does not decode
/// is answered uncompressed.
fn rpc_response_compressible(request: &RemoteRpcRequestV2) -> bool {
    operation_from_wire(&request.operation)
        .is_some_and(|operation| operation != RemoteOperationKind::DeviceManagement)
        && rpc_is_cancellable(request)
}

fn rpc_timeout(class: RemoteTimeoutClass) -> Duration {
    match class {
        RemoteTimeoutClass::Interactive => Duration::from_secs(10),
        RemoteTimeoutClass::Standard | RemoteTimeoutClass::Unknown => Duration::from_secs(30),
        RemoteTimeoutClass::LongRunning => Duration::from_secs(120),
    }
}

fn rpc_timeout_error(timeout: Duration) -> VibexError {
    VibexError::new(
        ErrorCategory::Remote,
        "remote_rpc_timeout",
        "remote RPC exceeded its timeout class",
    )
    .with_diagnostic("timeout_ms", timeout.as_millis().to_string())
}

async fn process_rpc(
    state: &GatewayState,
    proof: &RemoteAuthProof,
    device_role: RemoteDeviceRole,
    request: RemoteRpcRequestV2,
) -> RemoteRpcResponseV2 {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    // A compute worker is exec-only: it answers device RPCs and calls no
    // runtime operation, whatever its permission level says. This check runs
    // before dispatch so it holds for operations that never reach
    // `RemoteTrustService::authorize_action`.
    if !device_role.grants_business_actions() {
        return rpc_error_response(
            request_id,
            correlation_id,
            VibexError::new(
                ErrorCategory::Permission,
                "remote_permission_denied",
                "this device's role does not allow runtime operations",
            ),
        );
    }
    match process_rpc_inner(state, proof, request).await {
        Ok(response) => response,
        Err(error) => rpc_error_response(request_id, correlation_id, error),
    }
}

async fn process_rpc_inner(
    state: &GatewayState,
    proof: &RemoteAuthProof,
    mut request: RemoteRpcRequestV2,
) -> VibexResult<RemoteRpcResponseV2> {
    let operation = operation_from_wire(&request.operation).ok_or_else(|| {
        VibexError::capability(
            "remote_unsupported_operation",
            "remote RPC operation is not supported",
        )
        .with_diagnostic("operation", bounded_diagnostic(&request.operation))
    })?;
    let requires_idempotency = request
        .payload
        .as_ref()
        .is_some_and(payload_requires_idempotency);
    let event_domain = requires_idempotency
        .then(|| mutation_event_domain(operation))
        .flatten();
    let event_correlation_id = request.correlation_id.clone();
    if requires_idempotency && request.mutation.is_none() {
        return Err(VibexError::validation(
            "remote_idempotency_key_required",
            "remote mutation requires an idempotency key",
        ));
    }
    let cache_key = validate_mutation_contract(
        &mut request.payload,
        request.mutation.as_ref(),
        &proof.device_id,
    )?;
    if operation == RemoteOperationKind::DeviceManagement {
        inject_auth(&mut request.payload, proof)?;
        let (response, fresh) = process_device_management_rpc(
            state,
            request.request_id,
            request.correlation_id,
            request.payload,
            cache_key.as_ref(),
        )
        .await?;
        if fresh && let Some(cache_key) = cache_key {
            store_cached_rpc_response(state, cache_key, response.clone())?;
        }
        if fresh && let Some(domain) = event_domain {
            state
                .domain_events
                .publish(domain, state.session_epoch, event_correlation_id)?;
        }
        return Ok(response);
    }
    if let Some(cache_key) = &cache_key
        && let Some(mut cached) = cached_rpc_response(state, cache_key, proof)?
    {
        cached.request_id = request.request_id;
        cached.correlation_id = request.correlation_id;
        return Ok(cached);
    }
    inject_auth(&mut request.payload, proof)?;
    let legacy = RemoteRequestEnvelope {
        protocol_version: RemoteProtocolVersion::foundation(),
        request_id: request.request_id.clone(),
        correlation_id: request.correlation_id.clone(),
        device_id: Some(proof.device_id.clone()),
        operation,
        created_at_ms: request.created_at_ms,
        payload: request.payload,
    };
    // `run_rpc_isolated` bounds the whole RPC by its timeout class.
    let legacy_response = Box::pin(state.dispatcher.dispatch(legacy)).await;
    let response = response_from_legacy(legacy_response);
    if let Some(cache_key) = cache_key {
        store_cached_rpc_response(state, cache_key, response.clone())?;
    }
    if response.error.is_none()
        && let Some(domain) = event_domain
    {
        state
            .domain_events
            .publish(domain, state.session_epoch, event_correlation_id)?;
    }
    Ok(response)
}

async fn process_device_management_rpc(
    state: &GatewayState,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    payload: Option<serde_json::Value>,
    cache_key: Option<&IdempotencyCacheKey>,
) -> VibexResult<(RemoteRpcResponseV2, bool)> {
    let request = payload
        .ok_or_else(|| {
            VibexError::validation(
                "remote_device_payload_missing",
                "remote device management requires a payload",
            )
        })
        .and_then(|payload| {
            serde_json::from_value::<RemoteDeviceRequest>(payload).map_err(|_| {
                VibexError::validation(
                    "remote_device_payload_invalid",
                    "remote device management payload is invalid",
                )
            })
        })?;
    let connection = state.db_pool.open_migrated()?;
    let (proof, action) = match &request {
        RemoteDeviceRequest::CreatePairingOffer(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::CancelPairingOffer(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::StartLanPairing(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::StartZeroConfigLanPairing(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::LanPairingStatus(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::DecideLanPairing(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::CancelLanPairing(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::ListDevices(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::PairingPublications(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::PairingOfferStatus(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::RevokeDevice(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::RestoreDevice(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::DeleteDevice(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::RenameDevice(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::RenameRuntime(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::ListAudit(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::ExportDiagnostics(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::BackupCreate(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::BackupInspect(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::BackupRestore(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::GetRemoteConnectivitySnapshot(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::EnableRemoteConnectivityMethod(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::DisableRemoteConnectivityMethod(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::RepairRemoteConnectivityMethod(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::DisableAllRemoteConnectivity(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::SetLocalClientsEnabled(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::ProbeRelayInfo(request) => (
            request.auth.clone(),
            RemoteActionClass::ReadDeviceManagement,
        ),
        RemoteDeviceRequest::RecordClaimedPairingEntry(request) => (
            request.auth.clone(),
            RemoteActionClass::MutateDeviceManagement,
        ),
        RemoteDeviceRequest::PhoneRpc(request) => (
            request.auth.clone(),
            if request.action.is_read_only() {
                RemoteActionClass::ReadDeviceManagement
            } else {
                RemoteActionClass::MutateDeviceManagement
            },
        ),
    };
    let auth = authorize_device_management(
        &connection,
        &proof,
        action,
        &request_id,
        correlation_id.as_ref(),
    )?;
    if let Some(cache_key) = cache_key
        && let Some(mut cached) = cached_rpc_response(state, cache_key, &proof)?
    {
        cached.request_id = request_id;
        cached.correlation_id = correlation_id;
        return Ok((cached, false));
    }
    let response = match request {
        RemoteDeviceRequest::CreatePairingOffer(request) => {
            serde_json::to_value(create_pairing_offer_with_routes(
                &connection,
                &state.identity,
                request.request,
                &state.pairing_routes,
            )?)
        }
        RemoteDeviceRequest::ListAudit(request) => {
            let records = vibex_db::RemoteAuditRepository::list(&connection, &request.request)?;
            serde_json::to_value(vibex_core::RemoteDeviceAuditListResponse { records })
        }
        RemoteDeviceRequest::CancelPairingOffer(request) => serde_json::to_value(
            RemoteTrustService::cancel_pairing_offer(&connection, request.request)?,
        ),
        RemoteDeviceRequest::StartLanPairing(request) => {
            let _ = request;
            let window = lan_pairing_source(state)?
                .start_lan_pairing_window(
                    request.request.permission_level,
                    request
                        .request
                        .ttl_ms
                        .unwrap_or(vibex_core::DEFAULT_PAIRING_TTL_MS),
                )
                .await?;
            serde_json::to_value(RemoteDeviceLanPairingResponse {
                window: Some(window),
            })
        }
        RemoteDeviceRequest::StartZeroConfigLanPairing(request) => {
            let window = lan_pairing_source(state)?
                .start_zero_config_lan_pairing(
                    request.request.permission_level,
                    request
                        .request
                        .ttl_ms
                        .unwrap_or(vibex_core::DEFAULT_PAIRING_TTL_MS),
                )
                .await?;
            serde_json::to_value(RemoteDeviceLanPairingResponse {
                window: Some(window),
            })
        }
        RemoteDeviceRequest::LanPairingStatus(request) => {
            let _ = request;
            let window = lan_pairing_source(state)?.lan_pairing_window().await?;
            serde_json::to_value(RemoteDeviceLanPairingResponse { window })
        }
        RemoteDeviceRequest::DecideLanPairing(request) => {
            let window = lan_pairing_source(state)?
                .decide_lan_pairing_request(&request.decision.request_id, request.decision.approve)
                .await?;
            serde_json::to_value(RemoteDeviceLanPairingResponse {
                window: Some(window),
            })
        }
        RemoteDeviceRequest::CancelLanPairing(request) => {
            let _ = request;
            lan_pairing_source(state)?
                .cancel_lan_pairing_window()
                .await?;
            serde_json::to_value(RemoteDeviceLanPairingResponse { window: None })
        }
        RemoteDeviceRequest::ListDevices(request) => {
            let _ = request;
            let devices = vibex_db::RemoteDeviceRepository::list(&connection)?
                .into_iter()
                .map(|record| {
                    let mut detail = record.detail;
                    detail.public_key = None;
                    detail
                })
                .collect();
            let connected_device_ids = state.registry.connected_device_ids();
            serde_json::to_value(RemoteDeviceListResponse {
                devices,
                connected_device_ids,
            })
        }
        RemoteDeviceRequest::PairingPublications(request) => {
            let _ = request;
            let publications = pairing_route_source(state)?.pairing_publications().await?;
            serde_json::to_value(vibex_core::RemoteDevicePairingPublicationsResponse {
                publications,
            })
        }
        RemoteDeviceRequest::PairingOfferStatus(request) => {
            let offer_id = request.request.offer_id;
            let summary = vibex_db::RemotePairingOfferRepository::get(&connection, &offer_id)?
                .map(|record| record.summary)
                .ok_or_else(|| {
                    VibexError::new(
                        vibex_core::ErrorCategory::Remote,
                        "remote_pairing_offer_unknown",
                        "pairing offer is unknown",
                    )
                })?;
            serde_json::to_value(summary)
        }
        RemoteDeviceRequest::ExportDiagnostics(request) => {
            let outcome = recovery_source(state)?
                .export_diagnostics(request.payload)
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceDiagnosticsExportResponse { outcome })
        }
        RemoteDeviceRequest::BackupCreate(request) => {
            let outcome = recovery_source(state)?
                .backup_create(request.payload)
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceBackupCreateResponse { outcome })
        }
        RemoteDeviceRequest::BackupInspect(request) => {
            let outcome = recovery_source(state)?
                .backup_inspect(request.payload)
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceBackupInspectResponse { outcome })
        }
        RemoteDeviceRequest::BackupRestore(request) => {
            let outcome = recovery_source(state)?
                .backup_restore(request.payload)
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceBackupRestoreResponse { outcome })
        }
        RemoteDeviceRequest::RevokeDevice(request) => {
            if auth.device_id == request.request.device_id {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    "remote_device_self_revoke_forbidden",
                    "a remote device cannot revoke its own active connection",
                ));
            }
            let device_id = request.request.device_id.clone();
            let mut detail = RemoteTrustService::revoke_device(&connection, request.request)?;
            detail.public_key = None;
            state.registry.disconnect_device(
                &device_id,
                RemoteCloseReason {
                    code: RemoteCloseCode::DeviceRevoked,
                    message: "remote device was revoked".to_string(),
                    retry: RemoteRetryClass::Never,
                },
            );
            serde_json::to_value(detail)
        }
        RemoteDeviceRequest::RestoreDevice(request) => {
            let mut detail = RemoteTrustService::restore_device(&connection, request.request)?;
            detail.public_key = None;
            serde_json::to_value(detail)
        }
        RemoteDeviceRequest::DeleteDevice(request) => {
            let device_id = request.request.device_id.clone();
            if auth.device_id == device_id {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    "remote_device_self_delete_forbidden",
                    "a remote device cannot forget its own connection",
                ));
            }
            let mut detail = RemoteTrustService::delete_device(&connection, request.request)?;
            detail.public_key = None;
            // A forgotten device is not a device with a revoked grant: the row
            // is gone, so leaving its sockets open would leave a connection the
            // trust store no longer knows how to authorise on its next call.
            state.registry.disconnect_device(
                &device_id,
                RemoteCloseReason {
                    code: RemoteCloseCode::DeviceRevoked,
                    message: "remote device was deleted".to_string(),
                    retry: RemoteRetryClass::Never,
                },
            );
            serde_json::to_value(detail)
        }
        RemoteDeviceRequest::RenameDevice(request) => {
            let device_id = request.request.device_id.clone();
            let mut detail = RemoteTrustService::rename_device(&connection, request.request)?;
            detail.public_key = None;
            // The renamed device is the only client that acts on this, and it
            // matches on its own id; every other client can ignore it.
            state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                Some(
                    serde_json::to_value(vibex_core::RemoteDeviceRenamed {
                        device_id,
                        display_name: detail.display_name.clone(),
                    })
                    .map_err(|_| {
                        VibexError::validation(
                            "remote_device_payload_encode_failed",
                            "remote device management response could not be encoded",
                        )
                    })?,
                ),
            )?;
            serde_json::to_value(detail)
        }
        RemoteDeviceRequest::RenameRuntime(request) => {
            RemoteTrustService::rename_runtime(&connection, &request.request.display_name)?;
            let display_name = gateway_server_display_name(state, &connection);
            // Every connected client of this runtime renders the published
            // name, so the rename is broadcast rather than answered only to
            // the client that asked for it.
            state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                Some(
                    serde_json::to_value(vibex_core::RemoteRuntimeRenamed {
                        display_name: display_name.clone(),
                    })
                    .map_err(|_| {
                        VibexError::validation(
                            "remote_device_payload_encode_failed",
                            "remote device management response could not be encoded",
                        )
                    })?,
                ),
            )?;
            serde_json::to_value(vibex_core::RemoteRuntimeRenameResponse { display_name })
        }
        RemoteDeviceRequest::GetRemoteConnectivitySnapshot(request) => {
            let _ = request;
            let snapshot = pairing_route_source(state)?
                .remote_connectivity_snapshot()
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::EnableRemoteConnectivityMethod(request) => {
            let snapshot = pairing_route_source(state)?
                .enable_remote_connectivity_method(request.request)
                .await?;
            let _ = state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                None,
            );
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::DisableRemoteConnectivityMethod(request) => {
            let snapshot = pairing_route_source(state)?
                .disable_remote_connectivity_method(request.method)
                .await?;
            let _ = state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                None,
            );
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::RepairRemoteConnectivityMethod(request) => {
            let snapshot = pairing_route_source(state)?
                .repair_remote_connectivity_method(request.method)
                .await?;
            let _ = state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                None,
            );
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::DisableAllRemoteConnectivity(request) => {
            let _ = request;
            let snapshot = pairing_route_source(state)?
                .disable_all_remote_connectivity()
                .await?;
            let _ = state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                None,
            );
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::SetLocalClientsEnabled(request) => {
            let snapshot = pairing_route_source(state)?
                .set_local_clients_enabled(request.enabled)
                .await?;
            let _ = state.domain_events.publish_with_payload(
                "device",
                state.session_epoch,
                correlation_id.clone(),
                None,
            );
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::ProbeRelayInfo(request) => {
            let info = pairing_route_source(state)?
                .probe_relay_info(request.origin)
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceProbeRelayInfoResponse { info })
        }
        RemoteDeviceRequest::RecordClaimedPairingEntry(request) => {
            let snapshot = pairing_route_source(state)?
                .record_claimed_pairing_entry(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteDeviceConnectivitySnapshotResponse { snapshot })
        }
        RemoteDeviceRequest::PhoneRpc(request) => {
            let is_read = request.action.is_read_only();
            let action_name = request.action.action_name();
            let invalidates_device = matches!(
                request.action,
                vibex_core::RemotePhoneAction::SetDeviceAllowed { .. }
                    | vibex_core::RemotePhoneAction::HandoffDevice { .. }
                    | vibex_core::RemotePhoneAction::ReleaseDevice { .. }
                    | vibex_core::RemotePhoneAction::StopDeviceControl { .. }
            );
            let source = state.dispatcher.phone_source().ok_or_else(|| {
                VibexError::capability(
                    "phone_control_unavailable",
                    "phone control is not available on this service",
                )
            })?;
            let result = source.execute(request.action).await;
            if !is_read {
                let _ = RemoteTrustService::insert_audit(
                    &connection,
                    Some(auth.device_id.clone()),
                    if result.is_ok() {
                        vibex_core::RemoteAuditAction::MutationAllowed
                    } else {
                        vibex_core::RemoteAuditAction::MutationDenied
                    },
                    vibex_core::RemoteAuditTargetKind::Device,
                    Some(auth.device_id.as_str().to_string()),
                    if result.is_ok() {
                        vibex_core::RemoteAuditOutcome::Allowed
                    } else {
                        vibex_core::RemoteAuditOutcome::Failed
                    },
                    format!("Remote phone action: {action_name}"),
                    Some(request_id.clone()),
                    None,
                );
                if invalidates_device && result.is_ok() {
                    let _ = state.domain_events.publish_with_payload(
                        "device",
                        state.session_epoch,
                        correlation_id.clone(),
                        None,
                    );
                }
            }
            Ok(result?)
        }
    }
    .map_err(|_| {
        VibexError::validation(
            "remote_device_payload_encode_failed",
            "remote device management response could not be encoded",
        )
    })?;
    Ok((
        RemoteRpcResponseV2 {
            request_id,
            correlation_id,
            payload: Some(response),
            error: None,
            metadata: RemoteRpcResultMetadata::default(),
            completed_at_ms: unix_timestamp_ms(),
        },
        true,
    ))
}

/// Recovery runs on the authority, whose handles the gateway cannot reach, so
/// the runtime installs the source on the dispatcher.
/// The name this runtime publishes to every client.
///
/// An operator rename wins; otherwise the deployment's configured service name
/// is used, which the desktop and headless entry points default to the
/// machine's device name.
fn gateway_server_display_name(
    state: &GatewayState,
    connection: &vibex_db::DbConnection,
) -> String {
    gateway_server_display_name_for(&state.config, connection)
}

fn gateway_server_display_name_for(
    config: &RemoteGatewayConfig,
    connection: &vibex_db::DbConnection,
) -> String {
    RemoteTrustService::runtime_display_name(connection, &config.service.service_name)
        .unwrap_or_else(|_| config.service.service_name.clone())
}

fn recovery_source(state: &GatewayState) -> VibexResult<Arc<dyn RemoteRecoverySource>> {
    state.dispatcher.recovery_source().cloned().ok_or_else(|| {
        VibexError::capability(
            "remote_recovery_unavailable",
            "diagnostic export and database backup are not available on this service",
        )
    })
}

/// The runtime's LAN pairing windows.
///
/// A runtime that never installs this source is one that cannot advertise
/// itself on the local network at all — a headless service behind a proxy, for
/// instance — and the client is told so rather than being handed a window
/// nobody will ever see.
fn lan_pairing_source(state: &GatewayState) -> VibexResult<Arc<dyn RemoteLanPairingSource>> {
    state
        .dispatcher
        .lan_pairing_source()
        .cloned()
        .ok_or_else(|| {
            VibexError::capability(
                "remote_lan_pairing_unavailable",
                "this runtime cannot advertise itself for local-network pairing",
            )
        })
}

/// The runtime's published pairing routes, as a client reads them.
///
/// A runtime that never installs this source cannot say what it publishes, which
/// is what a client that predates the question already assumes: the read is
/// refused, and the page falls back to the offer's own error instead of guessing
/// at a route list.
fn pairing_route_source(state: &GatewayState) -> VibexResult<Arc<dyn RemotePairingRouteSource>> {
    state
        .dispatcher
        .pairing_route_source()
        .cloned()
        .ok_or_else(|| {
            VibexError::capability(
                "remote_pairing_publications_unavailable",
                "this runtime cannot report how it publishes itself for pairing",
            )
        })
}

fn authorize_device_management(
    connection: &vibex_db::DbConnection,
    proof: &RemoteAuthProof,
    action: RemoteActionClass,
    request_id: &RequestId,
    correlation_id: Option<&vibex_core::CorrelationId>,
) -> VibexResult<RemoteAuthContext> {
    RemoteTrustService::authorize_request(
        connection,
        proof.clone(),
        action,
        Some(request_id.clone()),
        correlation_id.cloned(),
    )
}

fn validate_mutation_contract(
    payload: &mut Option<serde_json::Value>,
    mutation: Option<&RemoteMutationContract>,
    device_id: &DeviceId,
) -> VibexResult<Option<IdempotencyCacheKey>> {
    let Some(mutation) = mutation else {
        return Ok(None);
    };
    let key = mutation.idempotency_key.trim();
    if key.is_empty() || key.len() > 128 || key.chars().any(|character| character.is_control()) {
        return Err(VibexError::validation(
            "remote_idempotency_key_invalid",
            "remote idempotency key must be non-empty and bounded",
        ));
    }
    if let Some(expected_revision) = mutation
        .expected_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let request_object = payload
            .as_mut()
            .and_then(|payload| payload.get_mut("data"))
            .and_then(|data| data.get_mut("request"))
            .and_then(serde_json::Value::as_object_mut);
        if let Some(request_object) = request_object {
            if let Some(existing) = request_object
                .get("expectedRevision")
                .and_then(|value| value.as_str())
                && existing != expected_revision
            {
                return Err(VibexError::conflict(
                    "remote_revision_contract_mismatch",
                    "RPC expected revision conflicts with its typed payload",
                ));
            }
            request_object.insert(
                "expectedRevision".to_string(),
                serde_json::Value::String(expected_revision.to_string()),
            );
        }
    }
    Ok(Some(IdempotencyCacheKey {
        device_id: device_id.clone(),
        key: key.to_string(),
    }))
}

fn inject_auth(
    payload: &mut Option<serde_json::Value>,
    proof: &RemoteAuthProof,
) -> VibexResult<()> {
    let auth = serde_json::to_value(proof).map_err(|_| {
        VibexError::validation(
            "remote_auth_injection_failed",
            "remote authenticated request could not be constructed",
        )
    })?;
    let data = payload
        .as_mut()
        .and_then(|payload| payload.get_mut("data"))
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| {
            VibexError::validation(
                "remote_rpc_payload_invalid",
                "remote RPC payload must be a typed request object",
            )
        })?;
    data.insert("auth".to_string(), auth);
    Ok(())
}

fn response_from_legacy(response: RemoteResponseEnvelope) -> RemoteRpcResponseV2 {
    let metadata = metadata_from_payload(response.payload.as_ref());
    RemoteRpcResponseV2 {
        request_id: response.request_id,
        correlation_id: response.correlation_id,
        payload: response.payload,
        error: response.error.map(RemoteProtocolError::from_error),
        metadata,
        completed_at_ms: response.completed_at_ms,
    }
}

fn metadata_from_payload(payload: Option<&serde_json::Value>) -> RemoteRpcResultMetadata {
    fn find<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        match value {
            serde_json::Value::Object(object) => object
                .get(key)
                .or_else(|| object.values().find_map(|value| find(value, key))),
            serde_json::Value::Array(values) => values.iter().find_map(|value| find(value, key)),
            _ => None,
        }
    }
    RemoteRpcResultMetadata {
        revision: payload
            .and_then(|payload| find(payload, "contentRevision"))
            .and_then(|value| value.as_str())
            .map(str::to_string),
        generation: payload
            .and_then(|payload| find(payload, "generation"))
            .and_then(|value| value.as_u64()),
        cursor: payload
            .and_then(|payload| find(payload, "nextSequence"))
            .and_then(|value| value.as_u64()),
        resync_required: payload
            .and_then(|payload| find(payload, "resyncRequired"))
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
    }
}

fn cached_rpc_response(
    state: &GatewayState,
    key: &IdempotencyCacheKey,
    proof: &RemoteAuthProof,
) -> VibexResult<Option<RemoteRpcResponseV2>> {
    let connection = state.db_pool.open_migrated()?;
    let auth = RemoteTrustService::authenticate_request(&connection, proof.clone())?;
    if auth.device_id != key.device_id {
        return Err(VibexError::new(
            ErrorCategory::Permission,
            "remote_idempotency_device_mismatch",
            "remote idempotency key belongs to another device",
        ));
    }
    let grant_revision = vibex_db::RemoteDeviceRepository::get(&connection, &auth.device_id)?
        .ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_device_unknown",
                "remote device is unknown",
            )
        })?
        .detail
        .grant_revision;
    let now = unix_timestamp_ms();
    let mut cache = state
        .idempotency
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.retain(|_, value| now - value.created_at_ms <= IDEMPOTENCY_CACHE_TTL_MS);
    Ok(cache
        .get(key)
        .filter(|cached| cached.grant_revision == grant_revision)
        .map(|cached| cached.response.clone()))
}

fn store_cached_rpc_response(
    state: &GatewayState,
    key: IdempotencyCacheKey,
    response: RemoteRpcResponseV2,
) -> VibexResult<()> {
    let connection = state.db_pool.open_migrated()?;
    let grant_revision = vibex_db::RemoteDeviceRepository::get(&connection, &key.device_id)?
        .ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Remote,
                "remote_device_unknown",
                "remote device is unknown",
            )
        })?
        .detail
        .grant_revision;
    let mut cache = state
        .idempotency
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= MAX_IDEMPOTENCY_CACHE_ENTRIES
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, value)| value.created_at_ms)
            .map(|(key, _)| key.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(
        key,
        CachedRpcResponse {
            response,
            created_at_ms: unix_timestamp_ms(),
            grant_revision,
        },
    );
    Ok(())
}

fn operation_from_wire(operation: &str) -> Option<RemoteOperationKind> {
    match operation {
        "agent_session" => Some(RemoteOperationKind::AgentSession),
        "workspace_file" => Some(RemoteOperationKind::WorkspaceFile),
        "git" => Some(RemoteOperationKind::Git),
        "terminal" => Some(RemoteOperationKind::Terminal),
        "provider_settings" => Some(RemoteOperationKind::ProviderSettings),
        "device_management" => Some(RemoteOperationKind::DeviceManagement),
        "scheduled_tasks" => Some(RemoteOperationKind::ScheduledTasks),
        "automation" => Some(RemoteOperationKind::Automation),
        _ => None,
    }
}

fn payload_requires_idempotency(payload: &serde_json::Value) -> bool {
    let Some(kind) = payload.get("type").and_then(serde_json::Value::as_str) else {
        return false;
    };
    if kind == "office_rpc" {
        return payload
            .get("data")
            .and_then(|data| data.get("action"))
            .and_then(|action| action.get("kind"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|action_kind| {
                matches!(
                    action_kind,
                    "unlock_template"
                        | "apply_edits"
                        | "propose_edits"
                        | "decide_proposal"
                        | "step_history"
                        | "save_document"
                )
            });
    }
    mutation_requires_idempotency(kind)
}

fn mutation_requires_idempotency(kind: &str) -> bool {
    matches!(
        kind,
        "open_workspace"
            | "delete_workspace"
            | "set_desired_runtime"
            | "cancel_runtime_switch"
            | "send_message"
            | "send_message_with_mentions"
            | "steer_message"
            | "set_session_access"
            | "delegate_session"
            | "control_team_task"
            | "present_team"
            | "acknowledge_team_events"
            | "continue_turn"
            | "interrupt"
            | "resolve_permission"
            | "resolve_elicitation"
            | "submit_ui_surface"
            | "dismiss_ui_surface"
            | "attach_runtime"
            | "detach_runtime"
            | "file_write"
            | "file_write_bytes"
            | "file_delete"
            | "file_rename"
            | "delete_project"
            | "git_worktree_rename_branch"
            | "file_create_directory"
            | "file_copy"
            | "git_stage"
            | "git_unstage"
            | "git_revert"
            | "git_apply_patch"
            | "git_commit"
            | "git_branch_create"
            | "git_branch_checkout"
            | "git_branch_delete"
            | "git_branch_rename"
            | "git_remote_action"
            | "terminal_create"
            | "terminal_write"
            | "terminal_resize"
            | "terminal_kill"
            | "run_health_probes"
            | "create_custom_agent"
            | "delete_custom_agent"
            | "create_model_provider_profile"
            | "update_model_provider_profile"
            | "create_agent_runtime_profile"
            | "update_agent_runtime_profile"
            | "create_agent_model_provider_binding"
            | "update_agent_model_provider_binding"
            | "mutate_provider_credential_secret"
            | "set_agent_model_provider_default"
            | "create_pairing_offer"
            | "cancel_pairing_offer"
            | "revoke_device"
            | "project_port_export_start"
            | "project_port_release"
    )
}

fn mutation_event_domain(operation: RemoteOperationKind) -> Option<&'static str> {
    match operation {
        RemoteOperationKind::WorkspaceFile => Some("file"),
        RemoteOperationKind::Git => Some("git"),
        RemoteOperationKind::ProviderSettings => Some("provider"),
        RemoteOperationKind::DeviceManagement => Some("device"),
        RemoteOperationKind::ScheduledTasks => Some("scheduled"),
        RemoteOperationKind::Automation => Some("automation"),
        RemoteOperationKind::Handshake
        | RemoteOperationKind::Health
        | RemoteOperationKind::Info
        | RemoteOperationKind::CatchUp
        | RemoteOperationKind::AgentSession
        | RemoteOperationKind::Terminal
        | RemoteOperationKind::Unsupported => None,
    }
}

fn rpc_error_response(
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    mut error: VibexError,
) -> RemoteRpcResponseV2 {
    if let Some(correlation_id) = correlation_id.clone() {
        error = error.with_correlation_id(correlation_id);
    }
    RemoteRpcResponseV2 {
        request_id,
        correlation_id,
        payload: None,
        error: Some(RemoteProtocolError::from_error(error)),
        metadata: RemoteRpcResultMetadata::default(),
        completed_at_ms: unix_timestamp_ms(),
    }
}

fn terminal_manager(dispatcher: &RemoteDispatcher) -> Option<TerminalManager> {
    dispatcher
        .state
        .workbench
        .as_ref()
        .map(|workbench| workbench.terminals.clone())
}

fn prepare_file_download(
    state: &GatewayState,
    scope_id: Option<&str>,
    resource_id: &str,
) -> VibexResult<(WorkspaceId, Vec<u8>)> {
    let scope_id = scope_id.ok_or_else(|| {
        VibexError::validation(
            "remote_file_scope_required",
            "file attachment requires a workspace scope",
        )
    })?;
    let workspace_id = WorkspaceId::parse(scope_id.to_string()).map_err(|_| {
        VibexError::validation(
            "remote_file_scope_invalid",
            "file attachment workspace scope is invalid",
        )
    })?;
    let path = resource_id.trim();
    if path.is_empty() || path.len() > 4096 {
        return Err(VibexError::validation(
            "remote_file_path_invalid",
            "file attachment path is empty or exceeds the bounded size",
        ));
    }
    let (_connection, service) = file_service_for_workspace(&state.db_pool, &workspace_id)?;
    let bytes = service.read_bytes(&workspace_id, path, MAX_FILE_TRANSFER_BYTES)?;
    Ok((workspace_id, bytes))
}

fn encoded_file_frames(
    bytes: &[u8],
    _workspace_id: &WorkspaceId,
    stream_id: &str,
    generation: u64,
    after_sequence: u64,
) -> VibexResult<Vec<Vec<u8>>> {
    if bytes.len() > MAX_FILE_TRANSFER_BYTES {
        return Err(VibexError::capability(
            "remote_file_binary_exceeds_limit",
            "file attachment exceeds the bounded transfer limit",
        ));
    }
    let chunk_size = FILE_TRANSFER_CHUNK_BYTES.min(REMOTE_V2_MAX_BINARY_PAYLOAD_BYTES);
    let total_size = u64::try_from(bytes.len()).map_err(|_| {
        VibexError::capability(
            "remote_file_binary_exceeds_limit",
            "file attachment size is not representable",
        )
    })?;
    let mut frames = Vec::new();
    let mut sequence = after_sequence;
    let mut offset = 0_u64;
    if bytes.is_empty() {
        frames.push(
            RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                    kind: RemoteBinaryFrameKind::FileDownloadChunk,
                    stream_id: stream_id.to_string(),
                    request_id: None,
                    generation,
                    sequence,
                    offset,
                    total_size: Some(0),
                    snapshot: true,
                    end_of_stream: true,
                    checksum_sha256: Some(hex_sha256(&[])),
                    payload_length: 0,
                },
                payload: Vec::new(),
            }
            .encode()?,
        );
        return Ok(frames);
    }
    while offset < total_size {
        let start = usize::try_from(offset).map_err(|_| {
            VibexError::capability(
                "remote_file_binary_exceeds_limit",
                "file attachment offset is not representable",
            )
        })?;
        let end = start.saturating_add(chunk_size).min(bytes.len());
        let payload = bytes[start..end].to_vec();
        let end_of_stream = end == bytes.len();
        let frame = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::FileDownloadChunk,
                stream_id: stream_id.to_string(),
                request_id: None,
                generation,
                sequence,
                offset,
                total_size: Some(total_size),
                snapshot: sequence == after_sequence,
                end_of_stream,
                checksum_sha256: Some(hex_sha256(&payload)),
                payload_length: 0,
            },
            payload,
        }
        .encode()?;
        frames.push(frame);
        offset = u64::try_from(end).unwrap_or(total_size);
        sequence = sequence.saturating_add(1);
    }
    Ok(frames)
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn spawn_file_download_stream(
    bytes: Vec<u8>,
    workspace_id: WorkspaceId,
    stream_id: String,
    generation: u64,
    after_sequence: u64,
    outbound: mpsc::Sender<OutboundFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let Ok(frames) = encoded_file_frames(
            &bytes,
            &workspace_id,
            &stream_id,
            generation,
            after_sequence,
        ) else {
            return;
        };
        for frame in frames {
            if outbound.send(OutboundFrame::Binary(frame)).await.is_err() {
                break;
            }
        }
    })
}

fn spawn_relay_file_download_stream(
    bytes: Vec<u8>,
    workspace_id: WorkspaceId,
    stream_id: String,
    generation: u64,
    after_sequence: u64,
    outbound: mpsc::Sender<RelayRemoteOutbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let Ok(frames) = encoded_file_frames(
            &bytes,
            &workspace_id,
            &stream_id,
            generation,
            after_sequence,
        ) else {
            return;
        };
        for frame in frames {
            if outbound
                .send(RelayRemoteOutbound::Binary(frame))
                .await
                .is_err()
            {
                break;
            }
        }
    })
}

/// Whether a frame the gateway sends on its own, rather than as the answer
/// to an RPC, may be compressed: events, and control answers other than
/// `ServerInfo` (which precedes negotiation), carry no credential. An RPC
/// answer is compressed only through [`rpc_response_compressible`] of the
/// request it answers, and a device RPC request never.
fn json_message_compressible(message: &RemoteJsonMessageV2) -> bool {
    match message {
        RemoteJsonMessageV2::Event(_) | RemoteJsonMessageV2::EventBatch(_) => true,
        RemoteJsonMessageV2::Control(control) => !matches!(
            control,
            RemoteControlMessageV2::Hello(_) | RemoteControlMessageV2::ServerInfo(_)
        ),
        RemoteJsonMessageV2::RpcRequest(_)
        | RemoteJsonMessageV2::RpcResponse(_)
        | RemoteJsonMessageV2::RpcResponseChunk(_)
        | RemoteJsonMessageV2::DeviceRpcRequest(_)
        | RemoteJsonMessageV2::DeviceRpcResponse(_)
        | RemoteJsonMessageV2::DeviceEvent(_)
        | RemoteJsonMessageV2::Unknown => false,
    }
}

/// Queues one JSON frame the gateway sends on its own; see
/// [`json_message_compressible`]. An event goes as [`OutboundFrame::Event`],
/// which the Direct writer may batch.
async fn send_json(
    outbound: &mpsc::Sender<OutboundFrame>,
    message: RemoteJsonMessageV2,
) -> Result<(), ()> {
    if let RemoteJsonMessageV2::Event(event) = &message {
        let body = serde_json::to_string(event).map_err(|_| ())?;
        return outbound
            .send(OutboundFrame::Event(body))
            .await
            .map_err(|_| ());
    }
    let compressible = json_message_compressible(&message);
    send_encoded_json(outbound, &message, compressible).await
}

/// Queues an RPC response. `compressible` is [`rpc_response_compressible`]
/// of the request it answers; `chunked`: the client reassembles chunked
/// answers (`chunked_response_v1`), so a long one goes in chunks (see
/// [`rpc_response_frames`]).
///
/// The caller has already released the RPC's execution slot: each chunk
/// waits for room on the outbound queue like any other frame, holding only
/// the RPC's pending permit.
async fn send_rpc_response(
    outbound: &mpsc::Sender<OutboundFrame>,
    response: RemoteRpcResponseV2,
    compressible: bool,
    chunked: bool,
) -> Result<(), ()> {
    let texts = match rpc_response_frames(response, chunked)? {
        RpcResponseFrames::Whole(text) => vec![text],
        RpcResponseFrames::Chunks(chunks) => chunks
            .into_iter()
            .map(|chunk| {
                serde_json::to_string(&RemoteJsonMessageV2::RpcResponseChunk(chunk)).map_err(|_| ())
            })
            .collect::<Result<Vec<_>, _>>()?,
    };
    for text in texts {
        let frame = if compressible {
            OutboundFrame::Compressible(text)
        } else {
            OutboundFrame::Text(text)
        };
        outbound.send(frame).await.map_err(|_| ())?;
    }
    Ok(())
}

/// How one RPC answer goes out.
#[derive(Debug)]
enum RpcResponseFrames {
    /// One `rpc_response` frame: its JSON text.
    Whole(String),
    /// `rpc_response_chunk` frames, in order.
    Chunks(Vec<RemoteRpcResponseChunkV2>),
}

/// Whole, unless the client reassembles chunked answers and the answer's
/// JSON is longer than [`REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES`]: then in
/// chunks of at most that. An answer longer than
/// [`REMOTE_CHUNKED_RESPONSE_MAX_BYTES`], which such a client would refuse
/// to reassemble, is replaced by a `remote_response_too_large` error.
fn rpc_response_frames(
    response: RemoteRpcResponseV2,
    chunked: bool,
) -> Result<RpcResponseFrames, ()> {
    if !chunked {
        return serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(response))
            .map(RpcResponseFrames::Whole)
            .map_err(|_| ());
    }
    chunk_rpc_response(
        response,
        REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES,
        REMOTE_CHUNKED_RESPONSE_MAX_BYTES,
    )
}

/// [`rpc_response_frames`] for a client that reassembles chunked answers,
/// with its limits as parameters.
fn chunk_rpc_response(
    response: RemoteRpcResponseV2,
    chunk_bytes: usize,
    max_bytes: usize,
) -> Result<RpcResponseFrames, ()> {
    let request_id = response.request_id.clone();
    let correlation_id = response.correlation_id.clone();
    let text =
        serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(response)).map_err(|_| ())?;
    if text.len() <= chunk_bytes {
        return Ok(RpcResponseFrames::Whole(text));
    }
    if text.len() > max_bytes {
        let error = response_too_large(request_id, correlation_id, text.len());
        return serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(error))
            .map(RpcResponseFrames::Whole)
            .map_err(|_| ());
    }
    split_rpc_response_chunks(&request_id, &text, chunk_bytes)
        .map(RpcResponseFrames::Chunks)
        .ok_or(())
}

/// [`rpc_response_frames`] for a Relay session, whose writer seals messages
/// rather than text. An answer that goes whole is measured, not written out.
fn rpc_response_messages(response: RemoteRpcResponseV2, chunked: bool) -> Vec<RemoteJsonMessageV2> {
    if !chunked || json_len(&response) <= REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES {
        return vec![RemoteJsonMessageV2::RpcResponse(response)];
    }
    let request_id = response.request_id.clone();
    let correlation_id = response.correlation_id.clone();
    match rpc_response_frames(response, true) {
        Ok(RpcResponseFrames::Chunks(chunks)) => chunks
            .into_iter()
            .map(RemoteJsonMessageV2::RpcResponseChunk)
            .collect(),
        Ok(RpcResponseFrames::Whole(text)) => serde_json::from_str(&text).into_iter().collect(),
        Err(()) => vec![RemoteJsonMessageV2::RpcResponse(rpc_error_response(
            request_id,
            correlation_id,
            VibexError::new(
                ErrorCategory::Remote,
                "remote_response_encode_failed",
                "remote RPC answer could not be encoded",
            ),
        ))],
    }
}

/// The length of `value` serialized as JSON, without writing it out.
fn json_len<T: serde::Serialize>(value: &T) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    let _ = serde_json::to_writer(&mut counter, value);
    counter.0
}

fn response_too_large(
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    bytes: usize,
) -> RemoteRpcResponseV2 {
    rpc_error_response(
        request_id,
        correlation_id,
        VibexError::new(
            ErrorCategory::Remote,
            "remote_response_too_large",
            "remote RPC answer is larger than a chunked answer may be",
        )
        .with_diagnostic("bytes", bytes.to_string()),
    )
}

async fn send_encoded_json(
    outbound: &mpsc::Sender<OutboundFrame>,
    message: &RemoteJsonMessageV2,
    compressible: bool,
) -> Result<(), ()> {
    let encoded = serde_json::to_string(message).map_err(|_| ())?;
    let frame = if compressible {
        OutboundFrame::Compressible(encoded)
    } else {
        OutboundFrame::Text(encoded)
    };
    outbound.send(frame).await.map_err(|_| ())
}

/// The error a connection gets for a frame its device's role may not send.
fn device_role_frame_forbidden(what: &str) -> VibexError {
    VibexError::new(
        ErrorCategory::Permission,
        "remote_device_role_frame_forbidden",
        format!("this device's role cannot send {what}"),
    )
}

async fn close_with_error(outbound: &mpsc::Sender<OutboundFrame>, error: VibexError) {
    let (code, retry) = match error.category {
        // Refreshing the grant cannot fix a hello whose client type disagrees
        // with the role the device was paired with, so it is not offered as a
        // retry: the device is told to stop instead of looping on tickets.
        ErrorCategory::Permission if error.code == "remote_device_role_mismatch" => {
            (RemoteCloseCode::PolicyViolation, RemoteRetryClass::Never)
        }
        ErrorCategory::Permission => (
            RemoteCloseCode::AuthenticationRequired,
            RemoteRetryClass::RefreshAuthentication,
        ),
        ErrorCategory::Remote if error.code.contains("version") => {
            (RemoteCloseCode::UnsupportedVersion, RemoteRetryClass::Never)
        }
        _ => (RemoteCloseCode::ProtocolError, RemoteRetryClass::Never),
    };
    close_with_reason(
        outbound,
        RemoteCloseReason {
            code,
            message: error.message,
            retry,
        },
    )
    .await;
}

async fn close_with_reason(outbound: &mpsc::Sender<OutboundFrame>, reason: RemoteCloseReason) {
    let _ = send_json(
        outbound,
        RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason.clone())),
    )
    .await;
    let _ = outbound.send(OutboundFrame::Close(reason)).await;
}

async fn finish_writer(outbound: mpsc::Sender<OutboundFrame>, mut writer_task: JoinHandle<()>) {
    drop(outbound);
    if tokio::time::timeout(Duration::from_secs(1), &mut writer_task)
        .await
        .is_err()
    {
        writer_task.abort();
    }
}

fn websocket_close_code(code: RemoteCloseCode) -> u16 {
    match code {
        RemoteCloseCode::Normal => 1000,
        RemoteCloseCode::ServerShutdown => 1012,
        RemoteCloseCode::ProtocolError | RemoteCloseCode::Unknown => 4400,
        RemoteCloseCode::AuthenticationRequired => 4401,
        RemoteCloseCode::DeviceRevoked => 4403,
        RemoteCloseCode::UnsupportedVersion => 4406,
        RemoteCloseCode::PolicyViolation => 4408,
    }
}

async fn security_perimeter(
    State(state): State<GatewayState>,
    mut request: Request,
    next: Next,
) -> Response {
    let origin = request
        .headers()
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    if let Err((status, error)) = validate_perimeter_request(&state, &request, origin.as_deref()) {
        return protocol_error_response(status, error);
    }
    let peer = peer_key_for_request(&state.config, &request);
    if request.method() != Method::OPTIONS
        && PEER_LIMITED_PATHS.contains(&request.uri().path())
        && let PeerLimitDecision::Limited { retry_after_ms } = state
            .peer_limiter
            .check_unauthenticated_request(&peer.0, &state.config.peer_limits, unix_timestamp_ms())
    {
        return rate_limited_response(retry_after_ms);
    }
    request.extensions_mut().insert(peer);
    if request.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(&mut response, &request, origin.as_deref());
        return response;
    }
    let request_headers = request.headers().clone();
    let mut response = next.run(request).await;
    if origin.is_some() {
        apply_cors_headers_from_headers(&mut response, &request_headers, origin.as_deref());
    }
    response
}

#[allow(clippy::result_large_err)]
fn validate_perimeter_request(
    state: &GatewayState,
    request: &Request<Body>,
    origin: Option<&str>,
) -> Result<(), (StatusCode, VibexError)> {
    let host_header = request
        .headers()
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| {
            request
                .uri()
                .authority()
                .map(|authority| authority.as_str())
        })
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                VibexError::validation(
                    "remote_host_required",
                    "RemoteGateway requires a valid Host header",
                ),
            )
        })?;
    let host = normalize_host(host_header).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            VibexError::validation(
                "remote_host_required",
                "RemoteGateway requires a valid Host header",
            ),
        )
    })?;
    let host_allowed = if state.config.tls_policy == RemoteGatewayTlsPolicy::PinnedCertificate {
        is_local_lan_host(&host)
    } else {
        state
            .config
            .allowed_hosts
            .iter()
            .filter_map(|allowed| normalize_host(allowed))
            .any(|allowed| allowed == host)
    };
    if !host_allowed {
        return Err((
            StatusCode::MISDIRECTED_REQUEST,
            VibexError::new(
                ErrorCategory::Remote,
                "remote_host_rejected",
                "RemoteGateway rejected the Host header",
            ),
        ));
    }
    if query_contains_sensitive_key(request.uri()) {
        return Err((
            StatusCode::BAD_REQUEST,
            VibexError::validation(
                "remote_secret_in_url_rejected",
                "RemoteGateway authentication and pairing secrets must not appear in URLs",
            ),
        ));
    }
    if request.uri().path() == "/ws/v2" && origin.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            VibexError::new(
                ErrorCategory::Remote,
                "remote_origin_required",
                "RemoteGateway WebSocket requires an Origin header",
            ),
        ));
    }
    if let Some(origin) = origin
        && !origin_allowed(&state.config, origin, host_header)
    {
        return Err((
            StatusCode::FORBIDDEN,
            VibexError::new(
                ErrorCategory::Remote,
                "remote_origin_rejected",
                "RemoteGateway rejected the Origin header",
            ),
        ));
    }
    Ok(())
}

fn origin_allowed(config: &RemoteGatewayConfig, origin: &str, request_host: &str) -> bool {
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let explicitly_allowed = normalize_origin(origin).is_some_and(|origin| {
        config
            .allowed_origins
            .iter()
            .filter_map(|allowed| normalize_origin(allowed))
            .any(|allowed| allowed == origin)
    });
    let scheme_allowed = if config.tls_policy.requires_https() {
        url.scheme() == "https"
    } else {
        matches!(url.scheme(), "http" | "https")
    };
    if !scheme_allowed {
        return false;
    }
    explicitly_allowed
        || origin_authority(&url)
            .zip(normalize_authority(request_host))
            .is_some_and(|(origin, request)| origin == request)
}

fn origin_authority(url: &Url) -> Option<(String, Option<u16>)> {
    Some((
        url.host_str()?.trim_end_matches('.').to_ascii_lowercase(),
        url.port(),
    ))
}

fn normalize_authority(value: &str) -> Option<(String, Option<u16>)> {
    let value = value.trim();
    if value.is_empty()
        || value.contains('/')
        || value.contains('@')
        || value.chars().any(char::is_whitespace)
    {
        return None;
    }
    if let Some(rest) = value.strip_prefix('[') {
        let (host, suffix) = rest.split_once(']')?;
        let port = if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':')?.parse::<u16>().ok()?)
        };
        return Some((host.trim_end_matches('.').to_ascii_lowercase(), port));
    }
    if let Some((host, port)) = value.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
    {
        return (!host.is_empty())
            .then(|| (host.trim_end_matches('.').to_ascii_lowercase(), Some(port)));
    }
    Some((value.trim_end_matches('.').to_ascii_lowercase(), None))
}

fn normalize_host(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.contains('/')
        || value.contains('@')
        || value.chars().any(char::is_whitespace)
    {
        return None;
    }
    let host = if let Some(rest) = value.strip_prefix('[') {
        rest.split_once(']')?.0
    } else if let Some((host, port)) = value.rsplit_once(':') {
        if port.parse::<u16>().is_ok() {
            host
        } else {
            value
        }
    } else {
        value
    };
    (!host.is_empty()).then(|| host.trim_end_matches('.').to_ascii_lowercase())
}

fn is_loopback_host(host: &str) -> bool {
    host.parse::<IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

fn is_local_lan_host(host: &str) -> bool {
    host.parse::<IpAddr>()
        .is_ok_and(vibex_core::is_local_network_address)
}

fn validate_origin_value(origin: &str) -> VibexResult<()> {
    normalize_origin(origin).map(|_| ()).ok_or_else(|| {
        VibexError::validation(
            "remote_gateway_origin_invalid",
            "RemoteGateway Origin allowlist entry is invalid",
        )
    })
}

fn normalize_origin(origin: &str) -> Option<String> {
    let url = Url::parse(origin.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let host = if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host
    };
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!("{}://{host}{port}", url.scheme()))
}

fn query_contains_sensitive_key(uri: &Uri) -> bool {
    uri.query().is_some_and(|query| {
        query.split('&').any(|pair| {
            let key = pair.split_once('=').map(|(key, _)| key).unwrap_or(pair);
            let normalized = key
                .chars()
                .filter(|character| character.is_ascii_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>();
            ["auth", "token", "secret", "pairing", "code", "proof"]
                .iter()
                .any(|marker| normalized.contains(marker))
        })
    })
}

fn apply_cors_headers(response: &mut Response, request: &Request, origin: Option<&str>) {
    apply_cors_headers_from_headers(response, request.headers(), origin);
}

fn apply_cors_headers_from_headers(
    response: &mut Response,
    request_headers: &HeaderMap,
    origin: Option<&str>,
) {
    let Some(origin) = origin.and_then(|origin| HeaderValue::from_str(origin).ok()) else {
        return;
    };
    response
        .headers_mut()
        .insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    response
        .headers_mut()
        .insert(VARY, HeaderValue::from_static("Origin"));
    response.headers_mut().insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    response.headers_mut().insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Content-Type, Sec-WebSocket-Protocol"),
    );
    let request_private_network = HeaderName::from_static("access-control-request-private-network");
    if request_headers
        .get(request_private_network)
        .is_some_and(|value| value == "true")
    {
        response.headers_mut().insert(
            HeaderName::from_static("access-control-allow-private-network"),
            HeaderValue::from_static("true"),
        );
    }
}

fn protocol_error_response(status: StatusCode, error: VibexError) -> Response {
    (status, Json(RemoteProtocolError::from_error(error))).into_response()
}

fn status_for_error(error: &VibexError) -> StatusCode {
    match error.category {
        ErrorCategory::Validation => StatusCode::BAD_REQUEST,
        ErrorCategory::Permission => StatusCode::FORBIDDEN,
        ErrorCategory::Conflict => StatusCode::CONFLICT,
        ErrorCategory::Remote if error.code.contains("identity") => StatusCode::UNAUTHORIZED,
        ErrorCategory::Remote => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn gateway_state_error() -> VibexError {
    VibexError::process(
        "remote_gateway_state_unavailable",
        "RemoteGateway state is unavailable",
    )
}

fn gateway_capabilities() -> Vec<String> {
    [
        "full_duplex_rpc",
        "server_events",
        "binary_terminal",
        "binary_file_contract",
        "cursor_generation",
        "idempotency",
        "revision_cas",
        "resync_required",
        "single_use_ws_ticket",
        REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1,
        REMOTE_CAPABILITY_CATALOG_DELTA_V1,
        REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1,
        REMOTE_CAPABILITY_EVENT_REPLAY_V1,
        REMOTE_CAPABILITY_BOT_EVENTS_V1,
        REMOTE_CAPABILITY_PEER_FEDERATION_V1,
        REMOTE_CAPABILITY_PEER_COLLAB_V2,
        vibex_core::project_port::REMOTE_CAPABILITY_PROJECT_PORT_V1,
        // Requests may leave their per-request proof out: every RPC is
        // answered under the connection's authentication.
        REMOTE_CAPABILITY_CONNECTION_AUTH_V1,
        // Informational: what this gateway sends a client that advertised
        // them (the client decides by its own hello).
        REMOTE_CAPABILITY_EVENT_BATCH_V1,
        REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1,
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// What a Direct socket's `ServerInfo` advertises: the shared set, plus
/// `frame_deflate_v1`, which only the Direct socket implements (the Relay
/// compresses inside its encryption, `plaintext_deflate_v1`).
fn direct_gateway_capabilities() -> Vec<String> {
    let mut capabilities = gateway_capabilities();
    capabilities.push(REMOTE_CAPABILITY_FRAME_DEFLATE_V1.to_string());
    capabilities
}

/// What a Relay session's `ServerInfo` advertises: the shared set, plus
/// `flow_ack_v1` and `relay_binary_v1`, which only the desktop's Relay host
/// implements (its writer windows on acknowledgements; its reader opens
/// binary plaintexts).
fn relay_gateway_capabilities() -> Vec<String> {
    let mut capabilities = gateway_capabilities();
    capabilities.push(vibex_core::REMOTE_CAPABILITY_FLOW_ACK_V1.to_string());
    capabilities.push(vibex_relay::RELAY_CAPABILITY_BINARY_V1.to_string());
    capabilities
}

/// The pairing features one runtime advertises.
///
/// Split from [`gateway_features`] so the rule can be tested without standing up
/// a gateway, because the rule is the interesting part: `device_pairing` is about
/// an offer being creatable, and `device_pairing_publications` is about the read
/// that explains when one is not — so the second must **not** be gated on the
/// first. A client that treated the read as a pairing verb would be wrong, and a
/// runtime that withheld it whenever it had nothing to pair with would be silent
/// exactly when it needs to speak.
fn pairing_features(
    has_routes: bool,
    has_lan_source: bool,
    has_zero_config_lan_source: bool,
    has_route_source: bool,
) -> Vec<&'static str> {
    let mut features = Vec::new();
    if has_routes {
        features.push("device_pairing");
    }
    if has_lan_source {
        features.push("device_lan_pairing");
    }
    // Advertised separately because the two LAN bootstraps have different
    // preconditions: the legacy window stands on a published Direct route and
    // this one brings its own listener, so a client that only knew the first
    // would hide a row that would have worked.
    if has_zero_config_lan_source {
        features.push("device_zero_config_lan_pairing");
    }
    if has_route_source {
        features.push("device_pairing_publications");
    }
    features
}

fn gateway_features(state: &GatewayState) -> Vec<String> {
    let mut features = [
        "agent",
        "agent_tools",
        "local_history",
        "workspace_file",
        "file_write_bytes",
        "git",
        "git_patch_branch",
        "git_stash",
        "git_worktree_read",
        "terminal",
        "provider_settings",
        "device_management",
        // The trust store's newer verbs, named so a client can tell a gateway
        // that speaks them from one that predates them: the domain feature above
        // says "device management works here", not which writes it accepts.
        "device_restore",
        "device_delete",
    ]
    .into_iter()
    .map(str::to_string)
    .collect::<Vec<_>>();
    if state
        .dispatcher
        .info()
        .capabilities
        .supports_agent_account_auth
    {
        features.push("agent_account_auth".to_string());
    }
    if state.dispatcher.supports_team() {
        features.push("agent_team".to_string());
    }
    if state.dispatcher.supports_timeline_display_settings() {
        features.push("agent_timeline_display_settings".to_string());
    }
    if state.dispatcher.supports_composer_drafts() {
        features.push("agent_composer_draft".to_string());
    }
    if state
        .dispatcher
        .info()
        .capabilities
        .supports_provider_management
    {
        features.push("provider_management".to_string());
    }
    features.extend(
        pairing_features(
            !state
                .pairing_routes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty(),
            state.dispatcher.has_lan_pairing_source(),
            state
                .dispatcher
                .lan_pairing_source()
                .is_some_and(|source| source.supports_zero_config_lan_pairing()),
            state.dispatcher.has_pairing_route_source(),
        )
        .into_iter()
        .map(str::to_string),
    );
    if state.dispatcher.has_pairing_route_source() {
        features.push("device_connectivity".to_string());
    }
    if state.dispatcher.has_scheduled_task_source() {
        features.push("scheduled_tasks".to_string());
    }
    if state.dispatcher.has_automation_source() {
        features.push("automation".to_string());
    }
    if state.dispatcher.has_worktree_lifecycle_source() {
        features.push("git_worktree_lifecycle".to_string());
    }
    if state.dispatcher.has_management_snapshot_source() {
        features.push("management_snapshot".to_string());
        features.push("helper_ai".to_string());
        features.push("im_channels".to_string());
        features.push("compute_workers".to_string());
        features.push("model_routes".to_string());
        features.push("storage".to_string());
        features.push("network_proxy".to_string());
        features.push("agent_updates".to_string());
    }
    if state.dispatcher.has_recovery_source() {
        features.push("recovery".to_string());
    }
    if state.dispatcher.has_browser_source() {
        features.push("browser".to_string());
        features.push("browser_frames".to_string());
    }
    if state.dispatcher.has_phone_source() {
        features.push("phone_control".to_string());
        features.push("phone_frames".to_string());
    }
    if state.dispatcher.has_computer_source() {
        features.push("computer_use".to_string());
        features.push("computer_frames".to_string());
    }
    if state.dispatcher.has_office_source() {
        features.push("office".to_string());
    }
    features
}

fn gateway_topics() -> [&'static str; 12] {
    [
        "agent_session",
        "agent_notification",
        "sidebar",
        "terminal",
        "git",
        "file",
        "provider",
        "device",
        "runtime",
        "scheduled",
        "automation",
        "bot",
    ]
}

fn bounded_diagnostic(value: &str) -> String {
    value.chars().take(64).collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path as FsPath;

    use axum::body::{Body, to_bytes};
    use axum::http::Request as HttpRequest;
    use axum::http::header::CONTENT_TYPE;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as ClientMessage;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::header::{
        ORIGIN as WS_ORIGIN, SEC_WEBSOCKET_PROTOCOL as WS_PROTOCOL,
    };
    use tower::ServiceExt;
    use vibex_core::{
        RelayFrameKind, RelayPeerId, RemoteClaimPairingCodeRequest, RemoteCreatePairingCodeRequest,
        RemoteCreatePairingOfferRequest, RemoteDeviceCancelPairingOfferRequest,
        RemoteDeviceCreatePairingOfferRequest, RemoteDeviceListRequest, RemoteDeviceListResponse,
        RemoteDevicePermissionLevel, RemoteDeviceRequest, RemoteDeviceRevokeRequest,
        RemoteLanPairingRequestState, RemoteMutationContract, RemotePairingOfferSummary,
        RemoteRevokeDeviceRequest,
    };
    use vibex_db::{RemoteDeviceRepository, apply_migrations};
    use vibex_relay::{RelayCryptoSuite, RelayKeypair, RelaySession, RelaySessionConfig};

    use super::*;

    fn test_gateway(
        directory: &tempfile::TempDir,
        mut config: RemoteGatewayConfig,
    ) -> RemoteGateway {
        let database_path = directory.path().join("gateway.db");
        let mut connection = open_migrated_database(&database_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        config.service.enabled = true;
        let dispatcher = RemoteDispatcher::new(config.service.clone());
        RemoteGateway::new(
            config,
            dispatcher,
            &database_path,
            directory.path().join("identity.json"),
        )
    }

    async fn send_zero_config_encrypted<T, R>(
        client: &reqwest::Client,
        origin: &str,
        path: &str,
        session: &mut RelaySession,
        value: &T,
    ) -> R
    where
        T: serde::Serialize,
        R: serde::de::DeserializeOwned,
    {
        let payload = serde_json::to_value(value).unwrap();
        let frame = session
            .seal_json(RelayFrameKind::PairRequest, None, payload)
            .unwrap();
        let response = client
            .post(format!("{origin}{path}"))
            .json(&frame)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<RelayEncryptedFrame>()
            .await
            .unwrap();
        let plaintext = session.open_json(&response).unwrap().business_payload_json;
        serde_json::from_value(plaintext).unwrap()
    }

    #[test]
    fn elicitation_resolution_requires_mutation_idempotency() {
        assert!(mutation_requires_idempotency("resolve_elicitation"));
        assert!(mutation_requires_idempotency("submit_ui_surface"));
        assert!(mutation_requires_idempotency("dismiss_ui_surface"));
    }

    #[test]
    fn timeline_live_events_use_a_connection_scoped_domain_sequence() {
        let envelope = |session: &str, timeline_sequence| RemoteLiveEventEnvelope {
            protocol_version: RemoteProtocolVersion::foundation(),
            event_id: EventId::new(),
            correlation_id: None,
            channel: vibex_core::RemoteLiveEventChannel::AgentSession,
            sequence: timeline_sequence,
            payload: Some(serde_json::json!({
                "sessionId": session,
                "sequence": timeline_sequence,
            })),
            emitted_at_ms: 0,
        };
        let mut domain_sequence = 0;

        let first = timeline_domain_event(envelope("session-running", 19), 7, &mut domain_sequence);
        let second =
            timeline_domain_event(envelope("session-complete", 3), 7, &mut domain_sequence);

        assert_eq!(first.sequence, 1);
        assert_eq!(second.sequence, 2);
        assert_eq!(first.payload.unwrap()["sequence"], 19);
        assert_eq!(second.payload.unwrap()["sequence"], 3);
    }

    #[test]
    fn the_publication_read_is_advertised_even_with_nothing_to_pair_with() {
        // A runtime with a source but no published route: it can pair nothing,
        // and it is exactly the runtime that has to answer "why not".
        assert_eq!(
            pairing_features(false, true, false, true),
            vec!["device_lan_pairing", "device_pairing_publications"]
        );
        // A peer that predates the read advertises neither the read nor a route.
        assert!(pairing_features(false, false, false, false).is_empty());
        // A runtime with a route keeps all of them: the read is additive, never
        // a replacement for the verb.
        assert_eq!(
            pairing_features(true, true, true, true),
            vec![
                "device_pairing",
                "device_lan_pairing",
                "device_zero_config_lan_pairing",
                "device_pairing_publications"
            ]
        );
        // The read does not drag the pairing verb in behind it.
        assert_eq!(
            pairing_features(false, false, false, true),
            vec!["device_pairing_publications"]
        );
        // The zero-config window brings its own listener, so it is a fact about
        // the runtime rather than about the routes it publishes.
        assert_eq!(
            pairing_features(false, false, true, false),
            vec!["device_zero_config_lan_pairing"]
        );
    }

    #[test]
    fn gateway_config_requires_explicit_lan_tls_and_valid_allowlists() {
        let mut config = RemoteGatewayConfig::loopback_enabled("0.0.0.0:0");
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_lan_requires_opt_in"
        );
        config.deployment_mode = RemoteGatewayDeploymentMode::Lan;
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_lan_tls_required"
        );
        config.tls_policy = RemoteGatewayTlsPolicy::TrustedHttpsProxy;
        config.allowed_hosts = vec!["vibex.example.test".to_string()];
        config.allowed_origins = vec!["https://vibex.example.test".to_string()];
        assert!(config.validate().is_ok());

        let mut disabled = RemoteGatewayConfig::default();
        disabled.pairing_routes.direct_candidates = vec![RemotePairingCandidate {
            transport: RemotePairingTransport::Direct,
            url: "https://private-gateway.example.test".to_string(),
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        }];
        assert_eq!(
            disabled.validate().unwrap_err().code,
            "remote_pairing_direct_gateway_disabled"
        );
        let debug = format!("{:?}", disabled.pairing_routes);
        assert!(debug.contains("direct_candidate_count"));
        assert!(!debug.contains("private-gateway"));
    }

    #[tokio::test]
    async fn gateway_config_replacement_is_stopped_only_and_routes_are_independent() {
        let directory = tempfile::tempdir().unwrap();
        let initial = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        let gateway = test_gateway(&directory, initial);

        let mut replacement = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        replacement.max_connections = 7;
        gateway
            .apply_config_while_stopped(replacement.clone())
            .await
            .unwrap();
        assert_eq!(gateway.current_config().max_connections, 7);

        gateway.start().await.unwrap();
        let running = gateway.status();
        let relay = RemotePairingCandidate {
            transport: RemotePairingTransport::SelfHostedRelay,
            url: "https://relay.example.test".to_string(),
            relay_room_id: Some(vibex_core::RelayRoomId::new()),
            relay_pc_peer_id: Some(vibex_core::RelayPeerId::new()),
            relay_pc_public_key: Some("relay-public-key".to_string()),
        };
        gateway
            .set_pairing_routes(RemoteGatewayPairingRoutes {
                direct_candidates: Vec::new(),
                relay_candidate: Some(relay.clone()),
            })
            .unwrap();
        let route_updated = gateway.status();
        assert_eq!(route_updated.bound_addr, running.bound_addr);
        assert_eq!(route_updated.session_epoch, running.session_epoch);
        gateway
            .set_pairing_routes(RemoteGatewayPairingRoutes::default())
            .unwrap();
        let error = gateway
            .apply_config_while_stopped(RemoteGatewayConfig::default())
            .await
            .unwrap_err();
        assert_eq!(error.code, "remote_gateway_config_running");
        assert_eq!(gateway.current_config(), replacement);
        gateway.stop().await.unwrap();

        let mut disabled = RemoteGatewayConfig::default();
        disabled.pairing_routes.relay_candidate = Some(relay.clone());
        gateway.apply_config_while_stopped(disabled).await.unwrap();
        assert!(!gateway.current_config().service.enabled);
        assert!(gateway.pairing_routes_available());

        gateway
            .set_pairing_routes(RemoteGatewayPairingRoutes {
                direct_candidates: Vec::new(),
                relay_candidate: Some(relay),
            })
            .unwrap();
        assert!(!gateway.current_config().service.enabled);
    }

    #[test]
    fn relay_epoch_change_requests_reconnect_without_revoking_the_device() {
        let stale = relay_close_reason(
            "remote_relay_session_epoch_stale",
            "relay session epoch changed",
        );
        let revoked = relay_close_reason("remote_device_revoked", "device revoked");

        assert_eq!(stale.code, RemoteCloseCode::PolicyViolation);
        assert_eq!(stale.retry, RemoteRetryClass::Reconnect);
        assert_eq!(revoked.code, RemoteCloseCode::DeviceRevoked);
        assert_eq!(revoked.retry, RemoteRetryClass::Never);
    }

    #[test]
    fn rpc_concurrency_limit_is_bounded_per_connection() {
        let slots = Arc::new(Semaphore::new(1));
        let request = RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None);

        let permit = acquire_rpc_slot(&slots, &request).unwrap();
        let error = acquire_rpc_slot(&slots, &request).unwrap_err();
        assert_eq!(
            error.error.unwrap().error.code,
            "remote_rpc_concurrency_limit"
        );

        drop(permit);
        assert!(acquire_rpc_slot(&slots, &request).is_ok());
    }

    #[test]
    fn subscriptions_are_filtered_by_the_device_grant() {
        let topics = gateway_topics()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let read_only = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let accepted = update_subscriptions(
            &read_only,
            RemoteSubscribeRequestV2 {
                subscription_id: "read-only".to_string(),
                topics: topics.clone(),
                session_ids: None,
                cursors: Vec::new(),
                replay: None,
            },
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::ReadOnly,
        );
        assert!(accepted.topics.contains(&"agent_session".to_string()));
        assert!(accepted.topics.contains(&"agent_notification".to_string()));
        assert!(accepted.topics.contains(&"sidebar".to_string()));
        assert!(accepted.topics.contains(&"file".to_string()));
        assert!(accepted.topics.contains(&"provider".to_string()));
        assert!(!accepted.topics.contains(&"device".to_string()));
        assert!(
            accepted
                .resync_required
                .iter()
                .all(|item| item.domain != "device")
        );

        let full_control = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let accepted = update_subscriptions(
            &full_control,
            RemoteSubscribeRequestV2 {
                subscription_id: "full-control".to_string(),
                topics,
                session_ids: None,
                cursors: Vec::new(),
                replay: None,
            },
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::FullControl,
        );
        assert!(accepted.topics.contains(&"device".to_string()));
    }

    #[test]
    fn a_resubscription_replaces_the_timeline_session_scope() {
        let subscriptions = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let session = VibexSessionId::new();
        let other = VibexSessionId::new();

        update_subscriptions(
            &subscriptions,
            RemoteSubscribeRequestV2 {
                subscription_id: "scoped".to_string(),
                topics: vec!["agent_session".to_string()],
                session_ids: Some(vec![session.clone()]),
                cursors: Vec::new(),
                replay: None,
            },
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::FullControl,
        );
        let active = subscriptions.lock().unwrap();
        assert!(active.wants_timeline_session(&session));
        assert!(!active.wants_timeline_session(&other));
        drop(active);

        // A phone in the background keeps notifications and drops the
        // timeline topic; the next subscription is a complete statement.
        update_subscriptions(
            &subscriptions,
            RemoteSubscribeRequestV2 {
                subscription_id: "background".to_string(),
                topics: vec!["agent_notification".to_string()],
                session_ids: Some(Vec::new()),
                cursors: Vec::new(),
                replay: None,
            },
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::FullControl,
        );
        let active = subscriptions.lock().unwrap();
        assert!(!active.contains("agent_session"));
        assert!(active.contains("agent_notification"));
        assert!(!active.wants_timeline_session(&session));
    }

    #[tokio::test]
    async fn full_control_device_management_is_typed_authorized_and_redacted() {
        let directory = tempfile::tempdir().unwrap();
        let mut gateway_config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        gateway_config.pairing_routes.direct_candidates = vec![RemotePairingCandidate {
            transport: RemotePairingTransport::Direct,
            url: "http://127.0.0.1:1428".to_string(),
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        }];
        let gateway = test_gateway(&directory, gateway_config);
        let database_path = directory.path().join("gateway.db");
        let admin = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            None,
        );
        let target = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::ReadOnly,
            Some("device-public-key-sentinel".to_string()),
        );
        let state = gateway_state_for_test(&gateway);
        let mut domain_events = state.domain_events.subscribe();

        let create_payload =
            RemoteDeviceRequest::CreatePairingOffer(RemoteDeviceCreatePairingOfferRequest {
                auth: admin.clone(),
                request: RemoteCreatePairingOfferRequest {
                    permission_level: RemoteDevicePermissionLevel::ReadOnly,
                    ttl_ms: Some(60_000),
                    direct_candidates: vec![RemotePairingCandidate {
                        transport: RemotePairingTransport::Direct,
                        url: "https://client-controlled.invalid".to_string(),
                        relay_room_id: None,
                        relay_pc_peer_id: None,
                        relay_pc_public_key: None,
                    }],
                    relay_candidate: None,
                },
            });
        let mut create = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(serde_json::to_value(create_payload).unwrap()),
        );
        create.mutation = Some(RemoteMutationContract {
            idempotency_key: "device-pairing-create".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let create_retry = create.clone();
        let created = process_rpc_inner(&state, &admin, create).await.unwrap();
        let offer: vibex_core::RemoteCreatePairingOfferResponse =
            serde_json::from_value(created.payload.unwrap()).unwrap();
        assert!(!offer.launch_fragment.is_empty());
        assert_eq!(
            offer.offer.summary.direct_candidates[0].url,
            "http://127.0.0.1:1428/"
        );
        assert!(
            !offer.offer.summary.direct_candidates[0]
                .url
                .contains("client-controlled")
        );
        let event = domain_events.try_recv().unwrap();
        assert_eq!(event.channel, "device");
        assert_eq!(event.sequence, 1);
        assert!(event.payload.is_none());
        let cached = process_rpc_inner(&state, &admin, create_retry.clone())
            .await
            .unwrap();
        assert!(cached.payload.is_some());
        assert!(matches!(
            domain_events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        let cancel_payload =
            RemoteDeviceRequest::CancelPairingOffer(RemoteDeviceCancelPairingOfferRequest {
                auth: admin.clone(),
                request: vibex_core::RemoteCancelPairingOfferRequest {
                    offer_id: offer.offer.summary.offer_id,
                },
            });
        let mut cancel = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(serde_json::to_value(cancel_payload).unwrap()),
        );
        cancel.mutation = Some(RemoteMutationContract {
            idempotency_key: "device-pairing-cancel".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let canceled = process_rpc_inner(&state, &admin, cancel).await.unwrap();
        let canceled: RemotePairingOfferSummary =
            serde_json::from_value(canceled.payload.unwrap()).unwrap();
        assert!(canceled.canceled);
        assert_eq!(domain_events.try_recv().unwrap().sequence, 2);

        let list = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::ListDevices(RemoteDeviceListRequest {
                    auth: admin.clone(),
                }))
                .unwrap(),
            ),
        );
        let listed = process_rpc_inner(&state, &admin, list).await.unwrap();
        let listed: RemoteDeviceListResponse =
            serde_json::from_value(listed.payload.unwrap()).unwrap();
        assert!(listed.devices.len() >= 2);
        assert!(
            listed
                .devices
                .iter()
                .all(|device| device.public_key.is_none())
        );
        assert!(matches!(
            domain_events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        let revoke_payload = RemoteDeviceRequest::RevokeDevice(RemoteDeviceRevokeRequest {
            auth: admin.clone(),
            request: RemoteRevokeDeviceRequest {
                device_id: target.device_id.clone(),
                reason: Some("workflow regression".to_string()),
            },
        });
        let mut revoke = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(serde_json::to_value(revoke_payload).unwrap()),
        );
        revoke.mutation = Some(RemoteMutationContract {
            idempotency_key: "device-revoke-target".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let revoked = process_rpc_inner(&state, &admin, revoke).await.unwrap();
        let revoked: vibex_core::RemoteDeviceDetail =
            serde_json::from_value(revoked.payload.unwrap()).unwrap();
        assert_eq!(revoked.status, vibex_core::RemoteDeviceStatus::Revoked);
        assert!(revoked.public_key.is_none());
        assert_eq!(domain_events.try_recv().unwrap().sequence, 3);

        let self_revoke_payload = RemoteDeviceRequest::RevokeDevice(RemoteDeviceRevokeRequest {
            auth: admin.clone(),
            request: RemoteRevokeDeviceRequest {
                device_id: admin.device_id.clone(),
                reason: None,
            },
        });
        let mut self_revoke = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(serde_json::to_value(self_revoke_payload).unwrap()),
        );
        self_revoke.mutation = Some(RemoteMutationContract {
            idempotency_key: "device-revoke-self".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        assert_eq!(
            process_rpc_inner(&state, &admin, self_revoke)
                .await
                .unwrap_err()
                .code,
            "remote_device_self_revoke_forbidden"
        );
        assert!(matches!(
            domain_events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        let reader = pair_test_device(&database_path, RemoteDevicePermissionLevel::ReadOnly, None);
        let reader_list = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::ListDevices(RemoteDeviceListRequest {
                    auth: reader.clone(),
                }))
                .unwrap(),
            ),
        );
        assert_eq!(
            process_rpc_inner(&state, &reader, reader_list)
                .await
                .unwrap_err()
                .code,
            "remote_permission_denied"
        );

        let connection = open_migrated_database(&database_path).unwrap();
        let mut admin_record = RemoteDeviceRepository::get(&connection, &admin.device_id)
            .unwrap()
            .unwrap();
        admin_record.detail.grant_revision = admin_record.detail.grant_revision.saturating_add(1);
        admin_record.detail.permission_level = RemoteDevicePermissionLevel::ReadOnly;
        RemoteDeviceRepository::upsert(&connection, &admin_record).unwrap();
        assert!(
            cached_rpc_response(
                &state,
                &IdempotencyCacheKey {
                    device_id: admin.device_id.clone(),
                    key: "device-pairing-create".to_string(),
                },
                &admin,
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(
            process_rpc_inner(&state, &admin, create_retry.clone())
                .await
                .unwrap_err()
                .code,
            "remote_permission_denied"
        );
        RemoteDeviceRepository::revoke(&connection, &admin.device_id, unix_timestamp_ms()).unwrap();
        assert_eq!(
            process_rpc_inner(&state, &admin, create_retry)
                .await
                .unwrap_err()
                .code,
            "remote_device_revoked"
        );
    }

    #[test]
    fn live_terminal_attach_reauthenticates_before_streaming() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let auth = pair_test_device(
            &directory.path().join("gateway.db"),
            RemoteDevicePermissionLevel::ReadOnly,
            None,
        );
        let ticket = WsTicketRecord {
            proof: auth.clone(),
            auth: RemoteAuthContext {
                device_id: auth.device_id.clone(),
                display_name: "Integration Browser".to_string(),
                permission_level: RemoteDevicePermissionLevel::ReadOnly,
                device_role: RemoteDeviceRole::Client,
                authenticated_at_ms: unix_timestamp_ms(),
            },
            expires_at_ms: unix_timestamp_ms() + 30_000,
            proof_challenge: "unused-test-challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        let state = gateway_state_for_test(&gateway);
        assert!(authorize_live_action(&state, &ticket, RemoteActionClass::ReadProject).is_ok());

        let connection = open_migrated_database(&directory.path().join("gateway.db")).unwrap();
        RemoteDeviceRepository::revoke(&connection, &auth.device_id, unix_timestamp_ms()).unwrap();
        assert_eq!(
            authorize_live_action(&state, &ticket, RemoteActionClass::ReadProject)
                .unwrap_err()
                .code,
            "remote_device_revoked"
        );
    }

    #[test]
    fn terminal_binary_input_rejects_stale_connection_generation() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let state = gateway_state_for_test(&gateway);
        let auth = pair_test_device(
            &directory.path().join("gateway.db"),
            RemoteDevicePermissionLevel::FullControl,
            None,
        );
        let ticket = WsTicketRecord {
            proof: auth.clone(),
            auth: RemoteAuthContext {
                device_id: auth.device_id,
                display_name: "Integration Browser".to_string(),
                permission_level: RemoteDevicePermissionLevel::FullControl,
                device_role: RemoteDeviceRole::Client,
                authenticated_at_ms: unix_timestamp_ms(),
            },
            expires_at_ms: unix_timestamp_ms() + 30_000,
            proof_challenge: "unused-test-challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        let frame = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersion { major: 2, minor: 0 },
                kind: RemoteBinaryFrameKind::TerminalInput,
                stream_id: "terminal_stale".to_string(),
                request_id: None,
                generation: state.session_epoch.saturating_sub(1),
                sequence: 1,
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: false,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: b"must-not-be-written".to_vec(),
        }
        .encode()
        .unwrap();
        let (outbound, _) = mpsc::channel(1);

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let error = runtime
            .block_on(handle_active_binary(
                &state,
                &ticket,
                &frame,
                &outbound,
                &mut HashMap::new(),
            ))
            .unwrap_err();
        assert_eq!(error.code, "remote_binary_generation_stale");
    }

    #[tokio::test]
    async fn relay_attachment_tasks_abort_on_detach() {
        struct AbortFlag(Arc<std::sync::atomic::AtomicBool>);

        impl Drop for AbortFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let aborted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let task_flag = aborted.clone();
        let task = tokio::spawn(async move {
            let _flag = AbortFlag(task_flag);
            futures_util::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;

        let mut tasks = RelayAttachmentTasks::default();
        tasks.insert("terminal-a".to_string(), task).unwrap();
        tasks.detach("terminal-a");
        for _ in 0..10 {
            if aborted.load(Ordering::Acquire) {
                return;
            }
            tokio::task::yield_now().await;
        }
        assert!(aborted.load(Ordering::Acquire));
    }

    #[test]
    fn hello_rejects_non_contributory_device_identity_key() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let zero_public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 32]);
        let auth = pair_test_device(
            &directory.path().join("gateway.db"),
            RemoteDevicePermissionLevel::ReadOnly,
            Some(zero_public_key.clone()),
        );
        let ticket = WsTicketRecord {
            proof: auth.clone(),
            auth: RemoteAuthContext {
                device_id: auth.device_id.clone(),
                display_name: "Integration Browser".to_string(),
                permission_level: RemoteDevicePermissionLevel::ReadOnly,
                device_role: RemoteDeviceRole::Client,
                authenticated_at_ms: unix_timestamp_ms(),
            },
            expires_at_ms: unix_timestamp_ms() + 30_000,
            proof_challenge: "proof-challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        let hello = RemoteHello {
            client_id: "non-contributory-client".to_string(),
            client_type: vibex_core::RemoteClientType::Browser,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: auth.device_id,
            device_identity_public_key: zero_public_key,
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&StaticSecret::random_from_rng(OsRng)).as_bytes()),
            identity_proof: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 32]),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: Vec::new(),
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };

        let result =
            verify_hello_device_identity(&gateway_state_for_test(&gateway), &hello, &ticket);
        match result {
            Ok(_) => panic!("non-contributory identity key must be rejected"),
            Err(error) => assert_eq!(error.code, "remote_device_identity_key_invalid"),
        }
    }

    #[test]
    fn hello_client_type_must_agree_with_the_stored_device_role() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database = directory.path().join("gateway.db");
        // The zero key fails identity verification only after the role check,
        // so the error says which check a hello reached.
        let zero_public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 32]);
        let client = pair_test_device(
            &database,
            RemoteDevicePermissionLevel::FullControl,
            Some(zero_public_key.clone()),
        );
        let connection = open_migrated_database(&database).unwrap();
        let code =
            RemoteTrustService::create_compute_worker_pairing_code(&connection, Some(60_000))
                .unwrap();
        let worker_key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([1u8; 32]);
        let worker = RemoteTrustService::claim_compute_worker_pairing_code(
            &connection,
            RemoteClaimPairingCodeRequest {
                pairing_code: code.pairing_code,
                display_name: "build-box".to_string(),
                public_key: Some(worker_key.clone()),
            },
        )
        .unwrap();
        let state = gateway_state_for_test(&gateway);
        let attempt = |device_id: &DeviceId,
                       key: &str,
                       role: RemoteDeviceRole,
                       client_type: vibex_core::RemoteClientType| {
            let ticket = WsTicketRecord {
                proof: RemoteAuthProof {
                    device_id: device_id.clone(),
                    auth_token: String::new(),
                },
                auth: RemoteAuthContext {
                    device_id: device_id.clone(),
                    display_name: "device".to_string(),
                    permission_level: RemoteDevicePermissionLevel::FullControl,
                    device_role: role,
                    authenticated_at_ms: unix_timestamp_ms(),
                },
                expires_at_ms: unix_timestamp_ms() + 30_000,
                proof_challenge: "proof-challenge".to_string(),
                relay_authenticated: false,
                connection_auth: None,
            };
            let hello = RemoteHello {
                client_id: "role-check".to_string(),
                client_type,
                app_version: "test".to_string(),
                protocol_range: RemoteProtocolVersionRange::v2(),
                device_id: device_id.clone(),
                device_identity_public_key: key.to_string(),
                client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .encode(PublicKey::from(&StaticSecret::random_from_rng(OsRng)).as_bytes()),
                identity_proof: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 32]),
                relay_auth: None,
                transport_endpoint: None,
                permission_context_hash: None,
                capabilities: Vec::new(),
                enabled_features: Vec::new(),
                last_session_epoch: None,
                cursors: Vec::new(),
            };
            match verify_hello_device_identity(&state, &hello, &ticket) {
                Ok(_) => "ok".to_string(),
                Err(error) => error.code,
            }
        };

        assert_eq!(
            attempt(
                &client.device_id,
                &zero_public_key,
                RemoteDeviceRole::Client,
                vibex_core::RemoteClientType::ComputeWorker,
            ),
            "remote_device_role_mismatch"
        );
        assert_eq!(
            attempt(
                &client.device_id,
                &zero_public_key,
                RemoteDeviceRole::Client,
                vibex_core::RemoteClientType::Native,
            ),
            "remote_device_identity_key_invalid"
        );
        // The ticket's role is not what decides: the stored row is.
        assert_eq!(
            attempt(
                &worker.device.device_id,
                &worker_key,
                RemoteDeviceRole::Client,
                vibex_core::RemoteClientType::Mobile,
            ),
            "remote_device_role_mismatch"
        );
        assert_ne!(
            attempt(
                &worker.device.device_id,
                &worker_key,
                RemoteDeviceRole::ComputeWorker,
                vibex_core::RemoteClientType::ComputeWorker,
            ),
            "remote_device_role_mismatch"
        );
    }

    fn pair_test_worker(database_path: &FsPath, public_key: String) -> RemoteAuthProof {
        let connection = open_migrated_database(database_path).unwrap();
        let code =
            RemoteTrustService::create_compute_worker_pairing_code(&connection, Some(60_000))
                .unwrap();
        let claimed = RemoteTrustService::claim_compute_worker_pairing_code(
            &connection,
            RemoteClaimPairingCodeRequest {
                pairing_code: code.pairing_code,
                display_name: "build-box".to_string(),
                public_key: Some(public_key),
            },
        )
        .unwrap();
        RemoteAuthProof {
            device_id: claimed.device.device_id,
            auth_token: claimed.auth_token,
        }
    }

    fn relay_connection_capabilities(
        gateway: &RemoteGateway,
        context: &RelayRemoteHandshakeContext,
    ) -> Vec<String> {
        let connections = gateway.inner.registry.connections.lock().unwrap();
        connections
            .values()
            .find(|connection| {
                connection.relay_session_key.as_deref() == Some(context.proof_challenge.as_str())
            })
            .expect("relay connection registered")
            .capabilities
            .clone()
    }

    fn phone_screen_frame(sequence: u64) -> Vec<u8> {
        let payload = vec![0xFF, 0xD8, 0x01, 0xFF, 0xD9];
        RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersionRange::v2().max,
                kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                stream_id: format!("{REMOTE_PHONE_STREAM_ID_PREFIX}worker"),
                request_id: None,
                generation: 1,
                sequence,
                offset: 0,
                total_size: Some(payload.len() as u64),
                snapshot: false,
                end_of_stream: false,
                checksum_sha256: None,
                payload_length: payload.len() as u32,
            },
            payload,
        }
        .encode()
        .unwrap()
    }

    /// Over Relay, a worker's hello is verified before it changes anything,
    /// it keeps only compute capabilities, and it can neither report phone
    /// events, push phone frames, subscribe to topics, nor get event pumps.
    #[tokio::test]
    async fn relay_compute_worker_is_held_to_its_role() {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("gateway.db");
        let mut connection = open_migrated_database(&db_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        drop(connection);
        let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config.service.enabled = true;
        let dispatcher = RemoteDispatcher::with_agent_manager(config.service.clone(), manager);
        let gateway = RemoteGateway::new(
            config,
            dispatcher,
            &db_path,
            directory.path().join("identity.json"),
        );

        let worker_identity = StaticSecret::random_from_rng(OsRng);
        let worker_public = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&worker_identity).as_bytes());
        let worker = pair_test_worker(&db_path, worker_public.clone());
        let client_identity = StaticSecret::random_from_rng(OsRng);
        let client_public = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&client_identity).as_bytes());
        let client = pair_test_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(client_public.clone()),
        );

        // Event pumps: a client at the same permission keeps its pumps
        // running; a worker never gets any.
        let client_subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let client_ctx = gateway
            .relay_handshake_context(&client.device_id, &client_public, "https://relay.example")
            .unwrap();
        let (_client_tx, _client_rx, client_tasks) =
            gateway.relay_outbound(&client_ctx, client_subs).unwrap();
        let subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let ctx = gateway
            .relay_handshake_context(&worker.device_id, &worker_public, "https://relay.example")
            .unwrap();
        let (outbound_tx, _outbound_rx, worker_tasks) =
            gateway.relay_outbound(&ctx, subs.clone()).unwrap();
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(!client_tasks.timeline.is_finished());
        assert!(worker_tasks.timeline.is_finished());
        assert!(worker_tasks.notifications.is_finished());
        assert!(worker_tasks.domains.is_finished());

        let all_capabilities = vec![
            REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string(),
            REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1.to_string(),
            vibex_core::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
        ];
        let mut attachments = RelayAttachmentTasks::default();
        // A hello that names the wrong client type fails before it can
        // register anything.
        let impostor = signed_relay_hello(
            &gateway,
            &ctx,
            &worker,
            &worker_identity,
            all_capabilities.clone(),
        );
        let error = gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(impostor)),
                &subs,
                None,
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "remote_device_role_mismatch");
        assert!(relay_connection_capabilities(&gateway, &ctx).is_empty());
        // So does one whose identity proof does not verify.
        let mut forged = signed_relay_hello(
            &gateway,
            &ctx,
            &worker,
            &worker_identity,
            all_capabilities.clone(),
        );
        forged.client_type = vibex_core::RemoteClientType::ComputeWorker;
        let error = gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(forged)),
                &subs,
                None,
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "remote_device_identity_proof_invalid");
        assert!(relay_connection_capabilities(&gateway, &ctx).is_empty());

        // A correct worker hello keeps only its compute capability.
        let mut hello =
            signed_relay_hello(&gateway, &ctx, &worker, &worker_identity, all_capabilities);
        hello.client_type = vibex_core::RemoteClientType::ComputeWorker;
        sign_relay_hello(&gateway, &ctx, &worker_identity, &mut hello);
        gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)),
                &subs,
                None,
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .expect("a worker hello that agrees with its role is accepted");
        assert_eq!(
            relay_connection_capabilities(&gateway, &ctx),
            vec![vibex_core::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string()]
        );

        // Phone events are refused and change nothing.
        let mut device_events = gateway.subscribe_device_events();
        let error = gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::DeviceEvent(RemoteDeviceEventV2::new(
                    "phone.readiness_changed",
                    Some(serde_json::json!({ "ready": true })),
                )),
                &subs,
                Some(&worker),
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "remote_device_role_frame_forbidden");
        assert_eq!(
            relay_connection_capabilities(&gateway, &ctx),
            vec![vibex_core::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string()]
        );
        assert!(device_events.try_recv().is_err());

        // Phone screen frames are refused and reach no watcher.
        let mut frames = gateway.subscribe_phone_frames();
        let error = gateway
            .relay_process_binary(
                &ctx,
                &phone_screen_frame(1),
                &mut HashMap::new(),
                Some(&worker),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "remote_device_role_frame_forbidden");
        assert!(frames.try_recv().is_err());

        // Every subscription topic is refused.
        let subscribed = gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(
                    RemoteSubscribeRequestV2 {
                        subscription_id: "worker-subscription".to_string(),
                        topics: gateway_topics()
                            .iter()
                            .map(|topic| topic.to_string())
                            .collect(),
                        session_ids: None,
                        cursors: Vec::new(),
                        replay: None,
                    },
                )),
                &subs,
                Some(&worker),
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();
        match subscribed.as_slice() {
            [RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribed(accepted))] => {
                assert!(accepted.topics.is_empty(), "{:?}", accepted.topics);
            }
            other => panic!("expected a subscription answer, got {other:?}"),
        }
        assert!(subs.lock().unwrap().topics.is_empty());

        // Phone RPCs never route to the worker.
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            gateway.call_device_rpc(
                &worker.device_id,
                RemoteDeviceRpcRequestV2::new("device.phone.status", None, 2_000, None),
            ),
        )
        .await
        .expect("a phone RPC to a worker must not wait for its timeout")
        .unwrap_err();
        assert_eq!(error.code, "remote_device_capability_unavailable");
    }

    /// On Direct, a worker's phone frames and device events are refused the
    /// same way.
    #[tokio::test]
    async fn direct_compute_worker_cannot_push_phone_screen_frames_or_events() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(&directory, RemoteGatewayConfig::default());
        let db_path = directory.path().join("gateway.db");
        let worker = pair_test_worker(
            &db_path,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32]),
        );
        let state = gateway_state_for_test(&gateway);
        let connection = open_migrated_database(&db_path).unwrap();
        let auth = RemoteTrustService::authenticate(&connection, worker.clone()).unwrap();
        assert_eq!(auth.device_role, RemoteDeviceRole::ComputeWorker);
        let worker_ticket = WsTicketRecord {
            proof: worker.clone(),
            auth: auth.clone(),
            expires_at_ms: unix_timestamp_ms() + 60_000,
            proof_challenge: "challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        // The ticket says client; the stored role still decides.
        let ticket = WsTicketRecord {
            proof: worker,
            auth: RemoteAuthContext {
                device_role: RemoteDeviceRole::Client,
                ..auth
            },
            expires_at_ms: unix_timestamp_ms() + 60_000,
            proof_challenge: "challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        let (outbound_tx, _outbound_rx) = mpsc::channel(4);
        let mut frames = gateway.subscribe_phone_frames();
        let error = handle_active_binary(
            &state,
            &ticket,
            &phone_screen_frame(1),
            &outbound_tx,
            &mut HashMap::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "remote_device_role_frame_forbidden");
        assert!(frames.try_recv().is_err());

        // A device event closes the worker's socket as a policy violation and
        // reaches nothing.
        let mut device_events = gateway.subscribe_device_events();
        let (outbound_tx, mut outbound_rx) = mpsc::channel(4);
        let event =
            serde_json::to_string(&RemoteJsonMessageV2::DeviceEvent(RemoteDeviceEventV2::new(
                "phone.readiness_changed",
                Some(serde_json::json!({ "ready": true })),
            )))
            .unwrap();
        let keep_open = handle_active_text(
            &state,
            &worker_ticket,
            &event,
            &outbound_tx,
            &Arc::new(Mutex::new(GatewaySubscriptions::default())),
            &mut HashMap::new(),
            &mut ConnectionRpcs::new(1),
        )
        .await;
        assert!(!keep_open);
        let Some(Ok(text)) = outbound_rx.recv().await.map(OutboundFrame::into_json_text) else {
            panic!("expected a close frame");
        };
        let RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) =
            serde_json::from_str(&text).unwrap()
        else {
            panic!("expected a close");
        };
        assert_eq!(reason.code, RemoteCloseCode::PolicyViolation);
        assert!(device_events.try_recv().is_err());
    }

    /// Unauthenticated worker claims share the per-peer request budget, so a
    /// stream of malformed bodies that never reaches the handler is still
    /// limited.
    #[tokio::test]
    async fn worker_pairing_claim_is_peer_rate_limited() {
        assert!(PEER_LIMITED_PATHS.contains(&REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH));
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        config.peer_limits.unauthenticated_requests_per_window = 2;
        let router = test_gateway(&directory, config).router().unwrap();
        let mut statuses = Vec::new();
        for _ in 0..3 {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::post(REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH)
                        .header(HOST, "127.0.0.1")
                        .header(CONTENT_TYPE, "application/json")
                        .body(Body::from("{not json"))
                        .unwrap(),
                )
                .await
                .unwrap();
            statuses.push(response.status());
        }
        assert!(statuses[0].is_client_error() && statuses[0] != StatusCode::TOO_MANY_REQUESTS);
        assert!(statuses[1].is_client_error() && statuses[1] != StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(statuses[2], StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn peer_instance_pairing_claim_is_peer_rate_limited() {
        assert!(PEER_LIMITED_PATHS.contains(&REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH));
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        config.peer_limits.unauthenticated_requests_per_window = 2;
        let router = test_gateway(&directory, config).router().unwrap();
        let mut statuses = Vec::new();
        for _ in 0..3 {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::post(REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH)
                        .header(HOST, "127.0.0.1")
                        .header(CONTENT_TYPE, "application/json")
                        .body(Body::from("{not json"))
                        .unwrap(),
                )
                .await
                .unwrap();
            statuses.push(response.status());
        }
        assert!(statuses[0].is_client_error() && statuses[0] != StatusCode::TOO_MANY_REQUESTS);
        assert!(statuses[1].is_client_error() && statuses[1] != StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(statuses[2], StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn peer_instance_pairing_claim_route_claims_peer_code() {
        let directory = tempfile::tempdir().unwrap();
        let config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        let gateway = test_gateway(&directory, config);
        let connection = open_migrated_database(&directory.path().join("gateway.db")).unwrap();
        let created = RemoteTrustService::create_peer_instance_pairing_code(
            &connection,
            RemoteDevicePermissionLevel::FullControl,
            Some(60_000),
        )
        .unwrap();
        let router = gateway.router().unwrap();
        let claim_body = serde_json::to_vec(&RemoteClaimPairingCodeRequest {
            pairing_code: created.pairing_code.clone(),
            display_name: "peer-host-b".to_string(),
            public_key: Some("peer-test-pub-key".to_string()),
        })
        .unwrap();
        let response = router
            .oneshot(
                HttpRequest::post(REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH)
                    .header(HOST, "127.0.0.1")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let claimed: RemoteClaimPairingCodeResponse = serde_json::from_slice(&bytes).unwrap();
        assert!(!claimed.device.device_id.as_str().is_empty());
        assert!(!claimed.auth_token.is_empty());
    }

    /// A role mismatch at hello is not something a refreshed grant fixes, so
    /// the close tells the device not to retry.
    #[tokio::test]
    async fn role_mismatch_close_is_not_retryable() {
        let (outbound, mut receiver) = mpsc::channel(4);
        close_with_error(
            &outbound,
            VibexError::new(
                ErrorCategory::Permission,
                "remote_device_role_mismatch",
                "hello client type does not match the role this device was paired with",
            ),
        )
        .await;
        match receiver.recv().await.map(OutboundFrame::into_json_text) {
            Some(Ok(text)) => {
                let message: RemoteJsonMessageV2 = serde_json::from_str(&text).unwrap();
                match message {
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) => {
                        assert_eq!(reason.code, RemoteCloseCode::PolicyViolation);
                        assert_eq!(reason.retry, RemoteRetryClass::Never);
                    }
                    other => panic!("expected a close, got {other:?}"),
                }
            }
            _ => panic!("expected a close frame"),
        }
        // Other permission failures still ask for a refreshed grant.
        let (outbound, mut receiver) = mpsc::channel(4);
        close_with_error(
            &outbound,
            VibexError::new(ErrorCategory::Permission, "remote_auth_invalid", "denied"),
        )
        .await;
        let Some(Ok(text)) = receiver.recv().await.map(OutboundFrame::into_json_text) else {
            panic!("expected a close frame");
        };
        let RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) =
            serde_json::from_str(&text).unwrap()
        else {
            panic!("expected a close");
        };
        assert_eq!(reason.code, RemoteCloseCode::AuthenticationRequired);
    }

    /// A paired client has to be able to tell a desktop it can also sit in
    /// front of from a headless server, and the claim reads this endpoint
    /// before the handshake ever happens.
    #[tokio::test]
    async fn info_endpoint_reports_the_server_kind() {
        let directory = tempfile::tempdir().unwrap();

        let mut headless = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        headless.server_kind = vibex_core::RemoteServerKind::Headless;
        let router = test_gateway(&directory, headless).router().unwrap();
        let response = router
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(
            body.contains("\"serverKind\":\"headless\""),
            "the claim must be able to learn the peer kind: {body}"
        );

        let mut desktop = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        desktop.server_kind = vibex_core::RemoteServerKind::Desktop;
        let router = test_gateway(&directory, desktop).router().unwrap();
        let response = router
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains("\"serverKind\":\"desktop\""),
            "a desktop-hosted runtime must say so"
        );
    }

    /// The runtime's published name defaults to the deployment's configured
    /// service name and follows an operator rename, so the unauthenticated
    /// claim probe reports exactly what the handshake later will.
    #[tokio::test]
    async fn info_endpoint_reports_the_published_runtime_name() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        config.service.service_name = "dev".to_string();
        let gateway = test_gateway(&directory, config);
        let router = gateway.router().unwrap();

        let response = router
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains("\"serverDisplayName\":\"dev\""),
            "the claim must see the runtime's own name"
        );

        // The rename is written by the authority, which is what the RPC handler
        // does; the probe reads the same row.
        let connection = open_migrated_database(&directory.path().join("gateway.db")).unwrap();
        RemoteTrustService::rename_runtime(&connection, "workstation").unwrap();
        drop(connection);

        let response = router
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains("\"serverDisplayName\":\"workstation\""),
            "a renamed runtime publishes the stored name"
        );
    }

    /// A rename is stored with the authority and broadcast with the new name in
    /// the payload, so every connected client applies it without reconnecting.
    #[tokio::test]
    async fn runtime_and_device_renames_are_authoritative_and_broadcast() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let admin = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            None,
        );
        let target = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::ReadOnly,
            Some("device-public-key-rename".to_string()),
        );
        let state = gateway_state_for_test(&gateway);
        let mut domain_events = state.domain_events.subscribe();

        let rename_runtime = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::RenameRuntime(
                    vibex_core::RemoteDeviceRenameRuntimeRequest {
                        auth: admin.clone(),
                        request: vibex_core::RemoteRenameRuntimeRequest {
                            display_name: "  dev  ".to_string(),
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        let response = process_rpc_inner(&state, &admin, rename_runtime)
            .await
            .unwrap();
        let renamed: vibex_core::RemoteRuntimeRenameResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(renamed.display_name, "dev");
        let event = domain_events.try_recv().unwrap();
        assert_eq!(event.channel, "device");
        let published: vibex_core::RemoteRuntimeRenamed =
            serde_json::from_value(event.payload.expect("a rename carries its name")).unwrap();
        assert_eq!(published.display_name, "dev");

        let rename_device = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::RenameDevice(
                    vibex_core::RemoteDeviceRenameRequest {
                        auth: admin.clone(),
                        request: vibex_core::RemoteRenameDeviceRequest {
                            device_id: target.device_id.clone(),
                            display_name: "Alice's phone".to_string(),
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        let response = process_rpc_inner(&state, &admin, rename_device)
            .await
            .unwrap();
        let detail: vibex_core::RemoteDeviceDetail =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(detail.display_name, "Alice's phone");
        // A device-management read never returns the identity key.
        assert!(detail.public_key.is_none());
        let event = domain_events.try_recv().unwrap();
        assert_eq!(event.channel, "device");
        let published: vibex_core::RemoteDeviceRenamed =
            serde_json::from_value(event.payload.expect("a rename carries its name")).unwrap();
        assert_eq!(published.device_id, target.device_id);
        assert_eq!(published.display_name, "Alice's phone");

        // A read-only grant cannot rename anything, including itself.
        let denied = process_rpc_inner(
            &state,
            &target,
            RemoteRpcRequestV2::new(
                RemoteOperationKind::DeviceManagement,
                Some(
                    serde_json::to_value(RemoteDeviceRequest::RenameRuntime(
                        vibex_core::RemoteDeviceRenameRuntimeRequest {
                            auth: target.clone(),
                            request: vibex_core::RemoteRenameRuntimeRequest {
                                display_name: "hijacked".to_string(),
                            },
                        },
                    ))
                    .unwrap(),
                ),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(denied.code, "remote_permission_denied");
        let connection = open_migrated_database(&database_path).unwrap();
        assert_eq!(
            RemoteTrustService::runtime_display_name(&connection, "fallback").unwrap(),
            "dev"
        );
    }

    #[tokio::test]
    async fn security_perimeter_rejects_host_origin_and_secrets_in_url() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428"),
        );
        let router = gateway.router().unwrap();

        let bad_host = router
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "attacker.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::MISDIRECTED_REQUEST);

        let bad_origin = router
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "127.0.0.1")
                    .header(ORIGIN, "https://attacker.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        let secret_url = router
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/info?authToken=sensitive-value-123")
                    .header(HOST, "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(secret_url.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(secret_url.into_body(), usize::MAX).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("sensitive-value-123"));

        let allowed = router
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "127.0.0.1")
                    .header(ORIGIN, "http://127.0.0.1:1428")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(allowed.status(), StatusCode::OK);
        assert_eq!(
            allowed.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(),
            "http://127.0.0.1:1428"
        );
    }

    #[tokio::test]
    async fn lan_security_perimeter_allows_exact_origins_without_loopback_hosts() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        config.deployment_mode = RemoteGatewayDeploymentMode::Lan;
        config.tls_policy = RemoteGatewayTlsPolicy::TrustedHttpsProxy;
        config.allowed_hosts = vec!["desktop.tailnet.ts.net".to_string()];
        config.allowed_origins = vec![
            "https://desktop.tailnet.ts.net".to_string(),
            "https://localhost".to_string(),
        ];
        let gateway = test_gateway(&directory, config);
        let router = gateway.router().unwrap();

        for origin in ["https://localhost"] {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method(Method::OPTIONS)
                        .uri("/api/v2/pairing/claim")
                        .header(HOST, "desktop.tailnet.ts.net")
                        .header(ORIGIN, origin)
                        .header("access-control-request-method", "POST")
                        .header("access-control-request-headers", "content-type")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT, "{origin}");
            assert_eq!(
                response.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(),
                origin
            );
        }

        let loopback_host = router
            .oneshot(
                HttpRequest::get("/api/v2/info")
                    .header(HOST, "localhost")
                    .header(ORIGIN, "https://localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(loopback_host.status(), StatusCode::MISDIRECTED_REQUEST);
    }

    #[tokio::test]
    async fn lan_pairing_http_routes_hide_offer_until_explicit_approval() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        config.pairing_routes.direct_candidates = vec![RemotePairingCandidate {
            transport: RemotePairingTransport::Direct,
            url: "https://desktop.example.test".into(),
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        }];
        let gateway = test_gateway(&directory, config);
        let window = gateway
            .start_lan_pairing_window(
                RemoteDevicePermissionLevel::ReadOnly,
                60_000,
                "https://desktop.example.test",
            )
            .unwrap();
        let router = gateway.router().unwrap();

        let discovery = router
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/pairing/lan")
                    .header(HOST, "127.0.0.1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(discovery.status(), StatusCode::OK);
        let body = to_bytes(discovery.into_body(), usize::MAX).await.unwrap();
        let discovery: RemoteLanPairingDiscoverySummary = serde_json::from_slice(&body).unwrap();
        assert_eq!(discovery, window.discovery);

        let device_secret = StaticSecret::random_from_rng(OsRng);
        let request_secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32]);
        let request = RemoteLanPairingRequest {
            window_id: discovery.window_id,
            device_identity_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&device_secret).as_bytes()),
            display_name: "Integration Phone".into(),
            client_nonce: "client-nonce-abcdefghijklmnop".into(),
            request_secret: request_secret.clone(),
            idempotency_key: RequestId::new().into_string(),
        };
        let accepted = router
            .clone()
            .oneshot(
                HttpRequest::post("/api/v2/pairing/lan/request")
                    .header(HOST, "127.0.0.1")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(accepted.status(), StatusCode::OK);
        let body = to_bytes(accepted.into_body(), usize::MAX).await.unwrap();
        let accepted: RemoteLanPairingRequestAccepted = serde_json::from_slice(&body).unwrap();

        let status_request = RemoteLanPairingStatusRequest {
            request_id: accepted.request_id.clone(),
            request_secret: request_secret.clone(),
        };
        let pending = router
            .clone()
            .oneshot(
                HttpRequest::post("/api/v2/pairing/lan/status")
                    .header(HOST, "127.0.0.1")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&status_request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pending.status(), StatusCode::OK);
        let body = to_bytes(pending.into_body(), usize::MAX).await.unwrap();
        let pending: RemoteLanPairingStatusResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(pending.state, RemoteLanPairingRequestState::Pending);
        assert!(pending.offer.is_none());

        gateway
            .approve_lan_pairing_request(&accepted.request_id)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(510)).await;
        let approved = router
            .oneshot(
                HttpRequest::post("/api/v2/pairing/lan/status")
                    .header(HOST, "127.0.0.1")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&status_request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(approved.status(), StatusCode::OK);
        let body = to_bytes(approved.into_body(), usize::MAX).await.unwrap();
        let approved: RemoteLanPairingStatusResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(approved.state, RemoteLanPairingRequestState::Approved);
        assert!(approved.offer.is_some());
        assert!(!String::from_utf8_lossy(&body).contains(&request_secret));
    }

    #[tokio::test]
    async fn zero_config_listener_encrypts_pairing_and_reuses_the_existing_claim_transaction() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428");
        config.pairing_routes.direct_candidates = vec![RemotePairingCandidate {
            transport: RemotePairingTransport::Direct,
            url: "http://127.0.0.1:1428".into(),
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        }];
        let gateway = test_gateway(&directory, config);
        gateway.start_local_lan_gateway(0).await.unwrap();
        let window = gateway
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        let address = gateway.zero_config_lan_pairing_listener_addr().unwrap();
        let origin = format!("http://127.0.0.1:{}", address.port());
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let client_keypair = RelayKeypair::generate();
        let client_peer_id = RelayPeerId::new();
        let client_nonce = "hello-nonce-0123456789".to_string();
        let hello = RemoteZeroConfigLanPairingHello {
            client_peer_id: client_peer_id.clone(),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(client_keypair.public_key_bytes()),
            client_nonce: client_nonce.clone(),
        };
        let hello_response = client
            .post(format!("{origin}{ZERO_CONFIG_PAIRING_HELLO_PATH}"))
            .json(&hello)
            .send()
            .await
            .unwrap();
        let hello_status = hello_response.status();
        let hello_body = hello_response.text().await.unwrap();
        assert_eq!(hello_status, StatusCode::OK, "{hello_body}");
        let accepted: vibex_core::RemoteZeroConfigLanPairingHelloAccepted =
            serde_json::from_str(&hello_body).unwrap();
        assert_eq!(accepted.discovery, window.discovery);
        assert_eq!(
            accepted.server_identity_public_key,
            gateway.identity().unwrap().public_key_base64()
        );

        let mut session = RelaySession::establish_with_suite(
            &client_keypair,
            &base64::engine::general_purpose::STANDARD.encode(
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(&accepted.server_identity_public_key)
                    .unwrap(),
            ),
            RelaySessionConfig {
                room_id: accepted.room_id,
                session_id: accepted.session_id,
                local_peer_id: client_peer_id,
                remote_peer_id: accepted.server_peer_id,
            },
            RelayCryptoSuite::DirectionalV2,
            Some(&vibex_core::remote_zero_config_lan_session_context(
                &client_nonce,
                accepted.lan_gateway_port,
                &accepted.lan_gateway_tls_certificate,
            )),
        )
        .unwrap();
        let device_secret = StaticSecret::random_from_rng(OsRng);
        let device_public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&device_secret).as_bytes());
        let request_secret = format!(
            "secret-{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([23u8; 32])
        );
        let request = RemoteLanPairingRequest {
            window_id: window.discovery.window_id,
            device_identity_public_key: device_public_key.clone(),
            display_name: "Encrypted Integration Phone".into(),
            client_nonce: "pairing-nonce-0123456789".into(),
            request_secret: request_secret.clone(),
            idempotency_key: "zero-config-idempotency-0001".into(),
        };
        let request_payload = serde_json::to_value(&request).unwrap();
        let request_frame = session
            .seal_json(RelayFrameKind::PairRequest, None, request_payload)
            .unwrap();
        let encoded_frame = serde_json::to_string(&request_frame).unwrap();
        assert!(!encoded_frame.contains(&request_secret));
        assert!(!encoded_frame.contains(&device_public_key));
        let response_frame = client
            .post(format!("{origin}{ZERO_CONFIG_PAIRING_REQUEST_PATH}"))
            .json(&request_frame)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<RelayEncryptedFrame>()
            .await
            .unwrap();
        let accepted_request: RemoteLanPairingRequestAccepted = serde_json::from_value(
            session
                .open_json(&response_frame)
                .unwrap()
                .business_payload_json,
        )
        .unwrap();

        let status_request = RemoteLanPairingStatusRequest {
            request_id: accepted_request.request_id.clone(),
            request_secret,
        };
        let pending: RemoteLanPairingStatusResponse = send_zero_config_encrypted(
            &client,
            &origin,
            ZERO_CONFIG_PAIRING_STATUS_PATH,
            &mut session,
            &status_request,
        )
        .await;
        assert_eq!(pending.state, RemoteLanPairingRequestState::Pending);
        assert!(pending.offer.is_none());

        gateway
            .approve_zero_config_lan_pairing_request(&accepted_request.request_id)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(510)).await;
        let approved: RemoteLanPairingStatusResponse = send_zero_config_encrypted(
            &client,
            &origin,
            ZERO_CONFIG_PAIRING_STATUS_PATH,
            &mut session,
            &status_request,
        )
        .await;
        assert_eq!(approved.state, RemoteLanPairingRequestState::Approved);
        let offer = approved.offer.unwrap();

        let claim = RemoteClaimPairingOfferRequest {
            offer_id: offer.summary.offer_id,
            one_time_challenge: offer.one_time_challenge,
            expected_server_id: offer.summary.server_id,
            expected_server_identity_public_key: offer.summary.server_identity_public_key,
            display_name: "Encrypted Integration Phone".into(),
            device_identity_public_key: device_public_key,
            claim_nonce: "zero-config-claim-nonce-0001".into(),
        };
        let claimed: RemoteClaimPairingOfferResponse = send_zero_config_encrypted(
            &client,
            &origin,
            ZERO_CONFIG_PAIRING_CLAIM_PATH,
            &mut session,
            &claim,
        )
        .await;
        assert_eq!(
            claimed.device.status,
            vibex_core::RemoteDeviceStatus::Active
        );
        assert!(!claimed.device_grant_token.is_empty());

        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(
            gateway
                .inner
                .lifecycle
                .lock()
                .unwrap()
                .zero_config_task
                .as_ref()
                .is_some_and(JoinHandle::is_finished)
        );
        gateway.cancel_zero_config_lan_pairing().await.unwrap();
    }

    #[tokio::test]
    async fn zero_config_pairing_uses_local_gateway_without_an_existing_route() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );

        let local = gateway.start_local_lan_gateway(0).await.unwrap();
        let window = gateway
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        assert_eq!(
            window.discovery.server_id,
            gateway.identity().unwrap().server_id()
        );
        assert!(gateway.zero_config_lan_pairing_listener_addr().is_some());
        assert_eq!(
            gateway.local_lan_gateway_info().unwrap().bound_addr,
            local.bound_addr
        );
        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn create_reciprocal_lan_pairing_offer_prepends_local_lan_candidate_with_pinned_cert() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let local = gateway.start_local_lan_gateway(0).await.unwrap();
        let port = local.bound_addr.port();
        let expected_origin = format!("https://127.0.0.1:{port}");

        let response = gateway
            .create_reciprocal_lan_pairing_offer(
                RemoteDevicePermissionLevel::PeerBotOnly,
                60_000,
                &expected_origin,
            )
            .unwrap();
        assert_eq!(
            response.offer.summary.direct_candidates[0].transport,
            RemotePairingTransport::Direct
        );
        assert_eq!(
            response.offer.summary.direct_candidates[0]
                .url
                .trim_end_matches('/'),
            expected_origin
        );
        assert_eq!(
            response.offer.pinned_tls_certificate_der.as_deref(),
            Some(local.tls_certificate_base64.as_str())
        );

        // Non-local hosts and mismatched ports must be rejected.
        assert!(
            gateway
                .create_reciprocal_lan_pairing_offer(
                    RemoteDevicePermissionLevel::PeerBotOnly,
                    60_000,
                    &format!("https://8.8.8.8:{port}"),
                )
                .is_err()
        );
        assert!(
            gateway
                .create_reciprocal_lan_pairing_offer(
                    RemoteDevicePermissionLevel::PeerBotOnly,
                    60_000,
                    &format!("https://127.0.0.1:{}", port.wrapping_add(1)),
                )
                .is_err()
        );
        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn gateway_listener_start_stop_restart_releases_the_socket() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let first = gateway.start().await.unwrap().unwrap();
        assert!(gateway.status().running);
        let stream = tokio::net::TcpStream::connect(first).await.unwrap();
        drop(stream);

        gateway.stop().await.unwrap();
        assert!(!gateway.status().running);
        assert!(tokio::net::TcpStream::connect(first).await.is_err());

        let second = gateway.restart().await.unwrap().unwrap();
        assert!(gateway.status().running);
        assert!(tokio::net::TcpStream::connect(second).await.is_ok());
        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn ws_ticket_is_single_use_and_v2_hello_rpc_then_revoke_closes_connection() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public = PublicKey::from(&device_identity);
        let auth = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::ReadOnly,
            Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(device_public.as_bytes())),
        );
        let address = gateway.start().await.unwrap().unwrap();
        let origin = format!("http://{address}");

        let ticket = issue_test_ticket(&gateway, auth.clone()).await;
        let (mut socket, _) =
            tokio_tungstenite::connect_async(ws_request(address, &origin, &ticket.subprotocol))
                .await
                .unwrap();
        let client_ephemeral = StaticSecret::random_from_rng(OsRng);
        let client_ephemeral_public = PublicKey::from(&client_ephemeral);
        let identity = gateway.identity().unwrap();
        let mut hello = RemoteHello {
            client_id: "integration-client".to_string(),
            client_type: vibex_core::RemoteClientType::Browser,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: auth.device_id.clone(),
            device_identity_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(device_public.as_bytes()),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(client_ephemeral_public.as_bytes()),
            identity_proof: String::new(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: vec!["rpc".to_string()],
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        let transcript = hello_transcript(
            &hello,
            &ticket.proof_challenge,
            identity.server_id(),
            gateway.status().session_epoch,
        )
        .unwrap();
        let server_public =
            decode_x25519_public_key(&identity.public_key_base64(), "test_server_key_invalid")
                .unwrap();
        let shared = device_identity.diffie_hellman(&server_public);
        let key = derive_key(
            shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )
        .unwrap();
        hello.identity_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(authentication_tag(&key, &transcript).unwrap());
        socket
            .send(ClientMessage::Text(
                serde_json::to_string(&RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Hello(hello),
                ))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        let server_info = next_json_message(&mut socket).await;
        assert!(matches!(
            server_info,
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(_))
        ));

        let rpc_id = RequestId::new();
        socket
            .send(ClientMessage::Text(
                serde_json::to_string(&RemoteJsonMessageV2::RpcRequest(RemoteRpcRequestV2 {
                    request_id: rpc_id.clone(),
                    correlation_id: None,
                    operation: "unsupported_future_operation".to_string(),
                    timeout_class: RemoteTimeoutClass::Interactive,
                    mutation: None,
                    payload: Some(serde_json::json!({
                        "type": "future_operation",
                        "data": {}
                    })),
                    created_at_ms: unix_timestamp_ms(),
                }))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        let response = next_json_message(&mut socket).await;
        match response {
            RemoteJsonMessageV2::RpcResponse(response) => {
                assert_eq!(response.request_id, rpc_id);
                assert_eq!(
                    response.error.unwrap().error.code,
                    "remote_unsupported_operation"
                );
            }
            other => panic!("expected RPC response, got {other:?}"),
        }

        let reused =
            tokio_tungstenite::connect_async(ws_request(address, &origin, &ticket.subprotocol))
                .await
                .unwrap_err();
        assert!(reused.to_string().contains("401"));

        {
            let connection = open_migrated_database(&database_path).unwrap();
            let device = RemoteDeviceRepository::get(&connection, &auth.device_id)
                .unwrap()
                .unwrap();
            RemoteDeviceRepository::revoke(
                &connection,
                &device.detail.device_id,
                unix_timestamp_ms(),
            )
            .unwrap();
        }
        gateway.disconnect_device(&auth.device_id);
        let close_message = next_json_message(&mut socket).await;
        assert!(matches!(
            close_message,
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(RemoteCloseReason {
                code: RemoteCloseCode::DeviceRevoked,
                ..
            }))
        ));
        gateway.stop().await.unwrap();
    }

    /// Opens a Direct socket for a freshly paired read-only device whose hello
    /// advertises `capabilities`, and subscribes it to the `sidebar` topic.
    async fn sidebar_subscriber(
        gateway: &RemoteGateway,
        database_path: &FsPath,
        address: SocketAddr,
        capabilities: Vec<String>,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        topic_subscriber(gateway, database_path, address, capabilities, "sidebar").await
    }

    /// A Direct client subscribed to one topic, with `capabilities` in its
    /// hello.
    async fn topic_subscriber(
        gateway: &RemoteGateway,
        database_path: &FsPath,
        address: SocketAddr,
        capabilities: Vec<String>,
        topic: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        let origin = format!("http://{address}");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public = PublicKey::from(&device_identity);
        let auth = pair_test_device(
            database_path,
            RemoteDevicePermissionLevel::ReadOnly,
            Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(device_public.as_bytes())),
        );
        let ticket = issue_test_ticket(gateway, auth.clone()).await;
        let (mut socket, _) =
            tokio_tungstenite::connect_async(ws_request(address, &origin, &ticket.subprotocol))
                .await
                .unwrap();
        let client_ephemeral = StaticSecret::random_from_rng(OsRng);
        let identity = gateway.identity().unwrap();
        let mut hello = RemoteHello {
            client_id: "sidebar-client".to_string(),
            client_type: vibex_core::RemoteClientType::Browser,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: auth.device_id.clone(),
            device_identity_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(device_public.as_bytes()),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&client_ephemeral).as_bytes()),
            identity_proof: String::new(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities,
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        let transcript = hello_transcript(
            &hello,
            &ticket.proof_challenge,
            identity.server_id(),
            gateway.status().session_epoch,
        )
        .unwrap();
        let server_public =
            decode_x25519_public_key(&identity.public_key_base64(), "test_server_key_invalid")
                .unwrap();
        let shared = device_identity.diffie_hellman(&server_public);
        let key = derive_key(
            shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )
        .unwrap();
        hello.identity_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(authentication_tag(&key, &transcript).unwrap());
        let send = |message: RemoteJsonMessageV2| {
            ClientMessage::Text(serde_json::to_string(&message).unwrap().into())
        };
        socket
            .send(send(RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Hello(hello),
            )))
            .await
            .unwrap();
        let RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(info)) =
            next_json_message(&mut socket).await
        else {
            panic!("expected server info");
        };
        assert!(
            info.capabilities
                .contains(&REMOTE_CAPABILITY_CATALOG_DELTA_V1.to_string())
        );
        socket
            .send(send(RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Subscribe(RemoteSubscribeRequestV2 {
                    subscription_id: topic.to_string(),
                    topics: vec![topic.to_string()],
                    session_ids: Some(Vec::new()),
                    cursors: Vec::new(),
                    replay: None,
                }),
            )))
            .await
            .unwrap();
        loop {
            if let RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribed(_)) =
                next_json_message(&mut socket).await
            {
                return socket;
            }
        }
    }

    /// Over a real socket: a client that predates `sidebar_event_payload_v1`
    /// receives exactly the payload-less invalidation it always did, while a
    /// client that asked for it learns the revision and the changed row.
    #[tokio::test]
    async fn sidebar_payloads_go_only_to_clients_that_advertise_them() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let address = gateway.start().await.unwrap().unwrap();
        let mut old_client =
            sidebar_subscriber(&gateway, &database_path, address, vec!["rpc".to_string()]).await;
        let mut new_client = sidebar_subscriber(
            &gateway,
            &database_path,
            address,
            vec![
                "rpc".to_string(),
                REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1.to_string(),
            ],
        )
        .await;

        let session = VibexSessionId::new();
        gateway
            .publish_session_catalog_changes([session.clone()], std::iter::empty())
            .unwrap();
        async fn next_sidebar_event<S>(
            socket: &mut tokio_tungstenite::WebSocketStream<S>,
        ) -> RemoteEventV2
        where
            S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        {
            loop {
                if let RemoteJsonMessageV2::Event(event) = next_json_message(socket).await
                    && event.channel == "sidebar"
                {
                    return event;
                }
            }
        }
        let old_event = next_sidebar_event(&mut old_client).await;
        assert_eq!(old_event.payload, None);
        let new_event = next_sidebar_event(&mut new_client).await;
        let payload: vibex_core::RemoteSidebarEventPayload =
            serde_json::from_value(new_event.payload.unwrap()).unwrap();
        assert_eq!(payload.revision, 1);
        assert_eq!(payload.changed_session_ids, vec![session]);
        assert_eq!(old_event.sequence, new_event.sequence);
        gateway.stop().await.unwrap();
    }

    /// Over a real socket: the same sidebar event reaches a client that
    /// advertised `frame_deflate_v1` as a deflated binary frame and an older
    /// client as the text frame it always got. The newer client may send
    /// deflated frames too; one that inflates past the limit closes it.
    #[tokio::test]
    async fn direct_frames_are_deflated_only_for_clients_that_negotiate_it() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let address = gateway.start().await.unwrap().unwrap();
        let payload_cap = REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1.to_string();
        let mut old_client =
            sidebar_subscriber(&gateway, &database_path, address, vec![payload_cap.clone()]).await;
        let mut new_client = sidebar_subscriber(
            &gateway,
            &database_path,
            address,
            vec![payload_cap, REMOTE_CAPABILITY_FRAME_DEFLATE_V1.to_string()],
        )
        .await;

        // A change that names many sessions makes an event over the threshold.
        let sessions: Vec<VibexSessionId> = (0..vibex_core::REMOTE_SIDEBAR_EVENT_MAX_IDS)
            .map(|_| VibexSessionId::new())
            .collect();
        gateway
            .publish_session_catalog_changes(sessions.clone(), std::iter::empty())
            .unwrap();
        /// The next sidebar event, its wire size, and whether it came deflated.
        async fn next_sidebar_frame<S>(
            socket: &mut tokio_tungstenite::WebSocketStream<S>,
        ) -> (RemoteEventV2, usize, bool)
        where
            S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        {
            loop {
                let message = tokio::time::timeout(Duration::from_secs(3), socket.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                let (text, wire, deflated) = match message {
                    ClientMessage::Text(text) => (text.to_string(), text.len(), false),
                    ClientMessage::Binary(bytes) => (
                        inflate_direct_frame(&bytes).expect("a deflated JSON frame"),
                        bytes.len(),
                        true,
                    ),
                    _ => continue,
                };
                if let RemoteJsonMessageV2::Event(event) = serde_json::from_str(&text).unwrap()
                    && event.channel == "sidebar"
                {
                    return (event, wire, deflated);
                }
            }
        }
        let (old_event, old_wire, old_deflated) = next_sidebar_frame(&mut old_client).await;
        let (new_event, new_wire, new_deflated) = next_sidebar_frame(&mut new_client).await;
        assert!(!old_deflated, "a client without frame_deflate_v1 gets text");
        assert!(
            new_deflated,
            "a client with frame_deflate_v1 gets a deflated frame"
        );
        assert!(old_wire >= REMOTE_FRAME_DEFLATE_MIN_BYTES);
        assert!(new_wire < old_wire, "deflated={new_wire} text={old_wire}");
        assert_eq!(old_event.sequence, new_event.sequence);
        assert_eq!(old_event.payload, new_event.payload);
        let payload: vibex_core::RemoteSidebarEventPayload =
            serde_json::from_value(new_event.payload.unwrap()).unwrap();
        assert_eq!(payload.changed_session_ids.len(), sessions.len());

        // The gateway inflates what the client deflates.
        let request_id = RequestId::new();
        let request = serde_json::to_vec(&RemoteJsonMessageV2::RpcRequest(RemoteRpcRequestV2 {
            request_id: request_id.clone(),
            correlation_id: None,
            operation: "unsupported_future_operation".to_string(),
            timeout_class: RemoteTimeoutClass::Interactive,
            mutation: None,
            payload: Some(serde_json::json!({
                "type": "future_operation",
                "data": { "padding": "compressible ".repeat(256) }
            })),
            created_at_ms: unix_timestamp_ms(),
        }))
        .unwrap();
        new_client
            .send(ClientMessage::Binary(
                vibex_relay::deflate_frame(&request, REMOTE_FRAME_DEFLATE_MIN_BYTES)
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        loop {
            if let RemoteJsonMessageV2::RpcResponse(response) =
                next_json_message(&mut new_client).await
            {
                assert_eq!(response.request_id, request_id);
                assert_eq!(
                    response.error.unwrap().error.code,
                    "remote_unsupported_operation"
                );
                break;
            }
        }

        // A frame that inflates past the message limit is a protocol error.
        let bomb =
            vibex_relay::deflate_frame(&vec![b' '; REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES + 1], 0)
                .unwrap();
        new_client
            .send(ClientMessage::Binary(bomb.into()))
            .await
            .unwrap();
        loop {
            if let RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) =
                next_json_message(&mut new_client).await
            {
                assert_eq!(reason.code, RemoteCloseCode::ProtocolError);
                break;
            }
        }
        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn gateway_pairing_code_claim_issues_one_device_and_rejects_reuse() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:1428"),
        );
        let router = gateway.router().unwrap();
        let connection = open_migrated_database(&gateway.inner.db_path).unwrap();
        let pairing = RemoteTrustService::create_pairing_code(
            &connection,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::ApproveOnly,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let request_body = |pairing_code: &str| {
            HttpRequest::post("/api/v2/pairing/code/claim")
                .header(HOST, "127.0.0.1")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&RemoteClaimPairingCodeRequest {
                        pairing_code: pairing_code.to_string(),
                        display_name: "Headless Client".to_string(),
                        public_key: Some("client-public-key".to_string()),
                    })
                    .unwrap(),
                ))
                .unwrap()
        };

        let claimed = router
            .clone()
            .oneshot(request_body(&pairing.pairing_code))
            .await
            .unwrap();
        assert_eq!(claimed.status(), StatusCode::OK);
        let body = to_bytes(claimed.into_body(), usize::MAX).await.unwrap();
        let claimed: vibex_core::RemoteClaimPairingCodeResponse =
            serde_json::from_slice(&body).unwrap();
        assert_eq!(
            claimed.device.status,
            vibex_core::RemoteDeviceStatus::Active
        );
        assert_eq!(
            claimed.device.permission_level,
            RemoteDevicePermissionLevel::ApproveOnly
        );
        assert_eq!(
            claimed.device.public_key.as_deref(),
            Some("client-public-key")
        );
        assert!(!claimed.auth_token.is_empty());

        let reused = router
            .oneshot(request_body(&pairing.pairing_code))
            .await
            .unwrap();
        assert_eq!(reused.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(reused.into_body(), usize::MAX).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("remote_pairing_code_invalid"));

        let debugged = format!("{:?}", claimed);
        assert!(
            !debugged.contains(&claimed.auth_token),
            "the issued auth token must not appear in derived debug output"
        );
    }

    /// Presence comes from the connection registry, so one device with several
    /// sockets is still one connected device, and a closed socket is gone.
    #[test]
    fn connection_registry_reports_each_connected_device_once() {
        let registry = ConnectionRegistry::default();
        assert!(registry.connected_device_ids().is_empty());

        let first = DeviceId::new();
        let second = DeviceId::new();
        let first_socket = RequestId::new();
        let second_socket = RequestId::new();
        let other_socket = RequestId::new();
        registry
            .register(first_socket.clone(), first.clone(), 8)
            .unwrap();
        registry
            .register(second_socket.clone(), first.clone(), 8)
            .unwrap();
        registry
            .register(other_socket.clone(), second.clone(), 8)
            .unwrap();

        let mut expected = vec![first.clone(), second.clone()];
        expected.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        assert_eq!(registry.connected_device_ids(), expected);

        // Closing one of a device's two sockets keeps it connected.
        registry.unregister(&second_socket);
        assert_eq!(registry.connected_device_ids(), expected);

        registry.unregister(&first_socket);
        registry.unregister(&other_socket);
        assert!(registry.connected_device_ids().is_empty());
    }

    #[tokio::test]
    async fn connection_registry_routes_reverse_device_rpc_with_frame_and_events() {
        let registry = ConnectionRegistry::default();
        let phone = DeviceId::new();
        let other = DeviceId::new();
        let socket_id = RequestId::new();
        let (tx, mut rx) = mpsc::channel(8);
        registry
            .register_with_outbound(
                socket_id.clone(),
                phone.clone(),
                RemoteDeviceRole::Client,
                tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                false,
            )
            .unwrap();

        let mut events = registry.subscribe_device_events();
        registry.record_device_event(
            &phone,
            RemoteDeviceEventV2::new(
                "phone.readiness_changed",
                Some(serde_json::json!({
                    "ready": true,
                    "controlState": "idle",
                    "privilege": "shizuku"
                })),
            ),
        );
        let received_event = events.recv().await.unwrap();
        assert_eq!(received_event.device_id, phone);
        assert_eq!(received_event.event.kind, "phone.readiness_changed");

        let caps = registry.connected_device_capabilities();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].control_state.as_deref(), Some("idle"));

        // Android emits snake_case `control_state`; registry must record it too.
        registry.record_device_event(
            &phone,
            RemoteDeviceEventV2::new(
                "phone.control_state_changed",
                Some(serde_json::json!({
                    "control_state": "ai_active",
                    "epoch": 3
                })),
            ),
        );
        let _ = events.recv().await.unwrap();
        let caps = registry.connected_device_capabilities();
        assert_eq!(caps[0].control_state.as_deref(), Some("ai_active"));

        let request = RemoteDeviceRpcRequestV2::new("device.phone.observe", None, 5_000, None);
        let req_id = request.request_id.clone();
        let reg_clone = registry.clone();
        let phone_clone = phone.clone();
        let rpc_task = tokio::spawn(async move {
            reg_clone
                .call_device_rpc(
                    &phone_clone,
                    request,
                    RelayLivePreviewPolicy {
                        local_allowed: true,
                        server_allowed: true,
                    },
                )
                .await
        });

        let outbound = rx.recv().await.expect("device RPC frame sent");
        let OutboundFrame::Text(text) = outbound else {
            panic!("expected text frame");
        };
        let decoded: RemoteJsonMessageV2 = serde_json::from_str(&text).unwrap();
        assert!(matches!(decoded, RemoteJsonMessageV2::DeviceRpcRequest(_)));

        // Cross-device spoofing must be ignored.
        assert!(!registry.attach_device_frame(&other, &req_id, vec![1, 2, 3]));
        registry.complete_device_rpc(
            &other,
            RemoteDeviceRpcResponseV2::failure(req_id.clone(), "SPOOF", "bad", false),
        );

        // Legitimate device attaches frame then completes RPC.
        assert!(registry.attach_device_frame(&phone, &req_id, vec![0xff, 0xd8, 0xff, 0xd9]));
        registry.complete_device_rpc(
            &phone,
            RemoteDeviceRpcResponseV2::success(
                req_id.clone(),
                Some(serde_json::json!({ "snapshotId": 7 })),
                true,
            ),
        );

        let outcome = rpc_task.await.unwrap().unwrap();
        assert!(outcome.response.ok);
        assert_eq!(outcome.frame, Some(vec![0xff, 0xd8, 0xff, 0xd9]));

        // Pending RPC fails immediately on disconnect.
        let req2 = RemoteDeviceRpcRequestV2::new("device.phone.status", None, 5_000, None);
        let reg_clone = registry.clone();
        let phone_clone = phone.clone();
        let rpc_task2 = tokio::spawn(async move {
            reg_clone
                .call_device_rpc(
                    &phone_clone,
                    req2,
                    RelayLivePreviewPolicy {
                        local_allowed: true,
                        server_allowed: true,
                    },
                )
                .await
        });
        let _ = rx.recv().await.unwrap();
        registry.unregister(&socket_id);
        let err = rpc_task2.await.unwrap().unwrap_err();
        assert_eq!(err.code, "remote_device_disconnected");
    }

    #[tokio::test]
    async fn relay_stream_start_fails_before_wire_when_disabled_and_direct_is_preferred() {
        let registry = ConnectionRegistry::default();
        let phone = DeviceId::new();
        let relay_conn = RequestId::new();
        let (relay_tx, mut relay_rx) = mpsc::channel(4);
        registry
            .register_with_outbound(
                relay_conn.clone(),
                phone.clone(),
                RemoteDeviceRole::Client,
                relay_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                true,
            )
            .unwrap();

        // Relay-only device with local relay live preview disabled must reject before sending.
        let req = RemoteDeviceRpcRequestV2::new("device.phone.stream_start", None, 5_000, None);
        let err = registry
            .call_device_rpc(
                &phone,
                req,
                RelayLivePreviewPolicy {
                    local_allowed: false,
                    server_allowed: true,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "remote_relay_live_preview_disabled");
        assert!(
            relay_rx.try_recv().is_err(),
            "stream_start must not be sent over Relay when disabled locally"
        );

        // Even when local preference allows any route, a Relay server disallowing
        // live preview must reject before sending with the server-specific code.
        let req_server =
            RemoteDeviceRpcRequestV2::new("device.phone.stream_start", None, 5_000, None);
        let err_server = registry
            .call_device_rpc(
                &phone,
                req_server,
                RelayLivePreviewPolicy {
                    local_allowed: true,
                    server_allowed: false,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err_server.code, "remote_relay_server_live_preview_disabled");
        assert!(
            relay_rx.try_recv().is_err(),
            "stream_start must not be sent over Relay when disabled by the Relay server"
        );

        // Once a Direct connection is also present, call_device_rpc prefers Direct
        // and allows stream_start even when relay live preview is off locally or on the Relay server.
        let direct_conn = RequestId::new();
        let (direct_tx, mut direct_rx) = mpsc::channel(4);
        registry
            .register_with_outbound(
                direct_conn,
                phone.clone(),
                RemoteDeviceRole::Client,
                direct_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                false,
            )
            .unwrap();

        let req2 = RemoteDeviceRpcRequestV2::new("device.phone.stream_start", None, 5_000, None);
        let req2_id = req2.request_id.clone();
        let reg_clone = registry.clone();
        let phone_clone = phone.clone();
        let task = tokio::spawn(async move {
            reg_clone
                .call_device_rpc(
                    &phone_clone,
                    req2,
                    RelayLivePreviewPolicy {
                        local_allowed: false,
                        server_allowed: false,
                    },
                )
                .await
        });

        let outbound = direct_rx.recv().await.expect("routed to direct connection");
        assert!(matches!(outbound, OutboundFrame::Text(_)));
        assert!(relay_rx.try_recv().is_err());

        registry.complete_device_rpc(
            &phone,
            RemoteDeviceRpcResponseV2::success(
                req2_id,
                Some(serde_json::json!({"ok": true})),
                false,
            ),
        );
        let outcome = task.await.unwrap().unwrap();
        assert!(outcome.response.ok);
    }

    fn pair_test_device(
        database_path: &FsPath,
        permission_level: RemoteDevicePermissionLevel,
        public_key: Option<String>,
    ) -> RemoteAuthProof {
        let connection = open_migrated_database(database_path).unwrap();
        let pairing = RemoteTrustService::create_pairing_code(
            &connection,
            RemoteCreatePairingCodeRequest {
                permission_level,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            &connection,
            RemoteClaimPairingCodeRequest {
                pairing_code: pairing.pairing_code,
                display_name: "Integration Browser".to_string(),
                public_key,
            },
        )
        .unwrap();
        RemoteAuthProof {
            device_id: claimed.device.device_id,
            auth_token: claimed.auth_token,
        }
    }

    fn gateway_state_for_test(gateway: &RemoteGateway) -> GatewayState {
        let epoch = gateway.ensure_session_epoch();
        GatewayState {
            config: Arc::new(gateway.current_config()),
            dispatcher: gateway.inner.dispatcher.clone(),
            db_pool: gateway.inner.db_pool.clone(),
            identity: gateway.identity().unwrap(),
            tickets: gateway.inner.tickets.clone(),
            registry: gateway.inner.registry.clone(),
            idempotency: gateway.inner.idempotency.clone(),
            domain_events: gateway.inner.domain_events.clone(),
            pairing_routes: gateway.inner.pairing_routes.clone(),
            lan_pairing: gateway.inner.lan_pairing.clone(),
            zero_config_lan_pairing: gateway.inner.zero_config_lan_pairing.clone(),
            zero_config_lan_sessions: gateway.inner.zero_config_lan_sessions.clone(),
            lan_pairing_requests: gateway.inner.lan_pairing_requests.clone(),
            peer_limiter: gateway.inner.peer_limiter.clone(),
            local_lan_info: gateway.local_lan_gateway_info(),
            session_epoch: epoch,
            relay_live_preview: Arc::clone(&gateway.inner.relay_live_preview),
            relay_server_live_preview: Arc::clone(&gateway.inner.relay_server_live_preview),
        }
    }

    async fn issue_test_ticket(
        gateway: &RemoteGateway,
        auth: RemoteAuthProof,
    ) -> RemoteWsTicketResponse {
        let router = gateway.router().unwrap();
        let response = router
            .oneshot(
                HttpRequest::post("/api/v2/ws-ticket")
                    .header(HOST, "127.0.0.1")
                    .header(ORIGIN, "http://127.0.0.1")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&RemoteWsTicketRequest { auth }).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn ws_request(
        address: SocketAddr,
        origin: &str,
        subprotocol: &str,
    ) -> tokio_tungstenite::tungstenite::http::Request<()> {
        let mut request = format!("ws://{address}/ws/v2")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert(WS_ORIGIN, HeaderValue::from_str(origin).unwrap());
        request
            .headers_mut()
            .insert(WS_PROTOCOL, HeaderValue::from_str(subprotocol).unwrap());
        request
    }

    async fn next_json_message<S>(
        socket: &mut tokio_tungstenite::WebSocketStream<S>,
    ) -> RemoteJsonMessageV2
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(3), socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let ClientMessage::Text(text) = message {
                return serde_json::from_str(text.as_ref()).unwrap();
            }
        }
    }

    fn test_pem_block(label: &str, der: &[u8]) -> Vec<u8> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(der);
        let mut pem = format!("-----BEGIN {label}-----\n");
        for chunk in encoded.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).unwrap());
            pem.push('\n');
        }
        pem.push_str(&format!("-----END {label}-----\n"));
        pem.into_bytes()
    }

    #[test]
    fn public_gateway_config_requires_tls_and_explicit_hosts() {
        let mut config = RemoteGatewayConfig::loopback_enabled("0.0.0.0:0");
        config.deployment_mode = RemoteGatewayDeploymentMode::Public;
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_public_tls_required"
        );
        config.tls_policy = RemoteGatewayTlsPolicy::TrustedHttpsProxy;
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_lan_host_allowlist_invalid"
        );
        config.allowed_hosts = vec!["vibex.example.test".to_string()];
        config.allowed_origins = vec!["https://vibex.example.test".to_string()];
        assert!(config.validate().is_ok());
        config.trust_forwarded_headers = true;
        assert!(config.validate().is_ok());

        config.trust_forwarded_headers = false;
        config.tls_policy = RemoteGatewayTlsPolicy::ServerCertificate;
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_tls_identity_missing"
        );
        config.tls_identity = Some(RemoteGatewayTlsIdentity {
            certificate_chain_pem: b"not a certificate".to_vec(),
            private_key_pem: b"not a key".to_vec(),
        });
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_tls_identity_invalid"
        );
        let certified =
            rcgen::generate_simple_self_signed(vec!["vibex.example.test".to_string()]).unwrap();
        config.tls_identity = Some(
            RemoteGatewayTlsIdentity::from_pem(
                test_pem_block("CERTIFICATE", certified.cert.der()),
                test_pem_block("PRIVATE KEY", &certified.signing_key.serialize_der()),
            )
            .unwrap(),
        );
        assert!(config.validate().is_ok());
        config.trust_forwarded_headers = true;
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_forwarded_headers_require_proxy"
        );
        config.trust_forwarded_headers = false;
        let debug = format!("{:?}", config.tls_identity.as_ref().unwrap());
        assert!(debug.contains("has_private_key: true"));
        assert!(!debug.contains("PRIVATE KEY"));

        config.peer_limits.auth_failures_per_window = 0;
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_gateway_peer_limits_invalid"
        );
        assert_eq!(RemoteGatewayDeploymentMode::Public.wire_name(), "public");
        assert_eq!(
            RemoteGatewayTlsPolicy::ServerCertificate.wire_name(),
            "server_certificate"
        );
        assert!(RemoteGatewayTlsPolicy::ServerCertificate.requires_https());
        assert!(!RemoteGatewayTlsPolicy::LoopbackHttp.requires_https());
    }

    #[test]
    fn peer_rate_limiter_bounds_unauthenticated_requests_and_auth_failures() {
        let limiter = PeerRateLimiter::default();
        let limits = RemoteGatewayPeerLimits {
            unauthenticated_requests_per_window: 3,
            auth_failures_per_window: 2,
            window_ms: 1_000,
            max_tracked_peers: 2,
        };
        for _ in 0..3 {
            assert_eq!(
                limiter.check_unauthenticated_request("198.51.100.1", &limits, 10_000),
                PeerLimitDecision::Allowed
            );
        }
        assert!(matches!(
            limiter.check_unauthenticated_request("198.51.100.1", &limits, 10_500),
            PeerLimitDecision::Limited { retry_after_ms } if retry_after_ms == 500
        ));
        assert_eq!(
            limiter.check_unauthenticated_request("198.51.100.1", &limits, 11_000),
            PeerLimitDecision::Allowed,
            "a new window resets the request budget"
        );

        assert_eq!(
            limiter.check_auth_attempt("198.51.100.2", &limits, 20_000),
            PeerLimitDecision::Allowed
        );
        limiter.record_auth_failure("198.51.100.2", &limits, 20_000);
        limiter.record_auth_failure("198.51.100.2", &limits, 20_100);
        assert!(matches!(
            limiter.check_auth_attempt("198.51.100.2", &limits, 20_200),
            PeerLimitDecision::Limited { .. }
        ));
        assert!(
            matches!(
                limiter.check_unauthenticated_request("198.51.100.2", &limits, 20_300),
                PeerLimitDecision::Limited { .. }
            ),
            "an exhausted authentication budget also blocks unauthenticated requests"
        );
        assert_eq!(
            limiter.check_auth_attempt("198.51.100.2", &limits, 21_100),
            PeerLimitDecision::Allowed
        );

        assert_eq!(limiter.tracked_peers(), 2);
        assert_eq!(
            limiter.check_unauthenticated_request("198.51.100.3", &limits, 21_200),
            PeerLimitDecision::Allowed
        );
        assert_eq!(
            limiter.tracked_peers(),
            2,
            "the tracked peer map stays bounded"
        );
    }

    #[test]
    fn forwarded_client_addresses_are_only_trusted_behind_a_proxy() {
        let mut config = RemoteGatewayConfig::default();
        let mut request = HttpRequest::get("/api/v2/info")
            .header("x-forwarded-for", "203.0.113.9, 198.51.100.42")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            peer_key_for_request(&config, &request),
            PeerKey("unknown".to_string())
        );

        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo::<SocketAddr>(
                "192.0.2.7:51000".parse().unwrap(),
            ));
        assert_eq!(
            peer_key_for_request(&config, &request),
            PeerKey("192.0.2.7".to_string()),
            "X-Forwarded-For is ignored altogether when trust_forwarded_headers is false"
        );

        config.trust_forwarded_headers = true;
        assert_eq!(
            peer_key_for_request(&config, &request),
            PeerKey("198.51.100.42".to_string()),
            "multi-hop X-Forwarded-For uses the rightmost proxy-appended IP, not the spoofed leftmost IP"
        );

        let multi_header_request = HttpRequest::get("/api/v2/info")
            .header("x-forwarded-for", "203.0.113.9")
            .header("x-forwarded-for", "198.51.100.42")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            peer_key_for_request(&config, &multi_header_request),
            PeerKey("198.51.100.42".to_string()),
            "multiple X-Forwarded-For headers use the last proxy-appended header"
        );

        let ipv4_port_request = HttpRequest::get("/api/v2/info")
            .header("x-forwarded-for", "203.0.113.9, 198.51.100.42:443")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            peer_key_for_request(&config, &ipv4_port_request),
            PeerKey("198.51.100.42".to_string()),
            "IPv4 host:port entries are parsed to their IP address"
        );

        let ipv6_port_request = HttpRequest::get("/api/v2/info")
            .header("x-forwarded-for", "203.0.113.9, [2001:db8::1]:8443")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            peer_key_for_request(&config, &ipv6_port_request),
            PeerKey("2001:db8::1".to_string()),
            "IPv6 [host]:port entries are parsed to their IP address"
        );

        let oversized_hop = "1".repeat(65);
        for malformed in [
            "not-an-address",
            "203.0.113.9, not-an-address",
            "203.0.113.9, ",
            oversized_hop.as_str(),
        ] {
            let mut request = HttpRequest::get("/api/v2/info")
                .header("x-forwarded-for", malformed)
                .body(Body::empty())
                .unwrap();
            request
                .extensions_mut()
                .insert(axum::extract::ConnectInfo::<SocketAddr>(
                    "192.0.2.7:51000".parse().unwrap(),
                ));
            assert_eq!(
                peer_key_for_request(&config, &request),
                PeerKey("192.0.2.7".to_string()),
                "malformed rightmost forwarded value `{malformed}` falls back to ConnectInfo"
            );
        }

        let mut missing_header_request = HttpRequest::get("/api/v2/info")
            .body(Body::empty())
            .unwrap();
        missing_header_request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo::<SocketAddr>(
                "192.0.2.7:51000".parse().unwrap(),
            ));
        assert_eq!(
            peer_key_for_request(&config, &missing_header_request),
            PeerKey("192.0.2.7".to_string()),
            "an absent forwarded header falls back to ConnectInfo"
        );
    }

    #[tokio::test]
    async fn public_gateway_terminates_tls_with_its_own_certificate_and_rate_limits_peers() {
        let directory = tempfile::tempdir().unwrap();
        let certified =
            rcgen::generate_simple_self_signed(vec!["vibex.example.test".to_string()]).unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config.deployment_mode = RemoteGatewayDeploymentMode::Public;
        config.tls_policy = RemoteGatewayTlsPolicy::ServerCertificate;
        config.tls_identity = Some(
            RemoteGatewayTlsIdentity::from_pem(
                test_pem_block("CERTIFICATE", certified.cert.der()),
                test_pem_block("PRIVATE KEY", &certified.signing_key.serialize_der()),
            )
            .unwrap(),
        );
        config.allowed_hosts = vec!["vibex.example.test".to_string()];
        config.allowed_origins = vec!["https://vibex.example.test".to_string()];
        config.peer_limits.unauthenticated_requests_per_window = 3;
        let gateway = test_gateway(&directory, config);
        let address = gateway.start().await.unwrap().unwrap();

        // The probe must never leave the host, so ignore any proxy environment.
        let client = reqwest::Client::builder()
            .no_proxy()
            .danger_accept_invalid_certs(true)
            .resolve("vibex.example.test", address)
            .build()
            .unwrap();
        let url = format!("https://vibex.example.test:{}/api/v2/info", address.port());
        let response = client.get(&url).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let info: serde_json::Value = response.json().await.unwrap();
        assert_eq!(info["deploymentMode"], "public");
        assert_eq!(info["tlsPolicy"], "server_certificate");

        let mut statuses = Vec::new();
        for _ in 0..3 {
            statuses.push(client.get(&url).send().await.unwrap().status());
        }
        assert_eq!(
            statuses,
            vec![
                reqwest::StatusCode::OK,
                reqwest::StatusCode::OK,
                reqwest::StatusCode::TOO_MANY_REQUESTS
            ]
        );
        let limited = client.get(&url).send().await.unwrap();
        assert_eq!(limited.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
        assert!(
            limited
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .is_some()
        );
        let body: serde_json::Value = limited.json().await.unwrap();
        assert_eq!(body["error"]["code"], "remote_rate_limited");
        assert_eq!(body["retryable"], true);
        assert!(body["retryAfterMs"].as_u64().is_some_and(|ms| ms > 0));

        let plain = reqwest::Client::builder()
            .no_proxy()
            .resolve("vibex.example.test", address)
            .build()
            .unwrap()
            .get(format!(
                "http://vibex.example.test:{}/api/v2/info",
                address.port()
            ))
            .send()
            .await;
        assert!(plain.is_err(), "the TLS listener must not answer plaintext");

        gateway.stop().await.unwrap();
        assert!(!gateway.status().running);
        let rebind = tokio::net::TcpListener::bind(address).await;
        assert!(
            rebind.is_ok(),
            "stopping the TLS listener releases its socket"
        );
    }
    /// A LAN pairing window is the runtime's to hold, not the gateway's: the
    /// advertisement and the Direct-route probe live above this crate, so the
    /// operation is routed to the installed source. A read-only device cannot
    /// open one, and the window a client reads back is the one the source
    /// answered with.
    #[tokio::test]
    async fn lan_pairing_rpc_runs_on_the_runtime_and_reports_the_window() {
        #[derive(Default)]
        struct TestLanPairingSource {
            calls: Mutex<Vec<&'static str>>,
            window: Mutex<Option<vibex_core::RemoteLanPairingWindowSnapshot>>,
        }

        fn window() -> vibex_core::RemoteLanPairingWindowSnapshot {
            vibex_core::RemoteLanPairingWindowSnapshot {
                discovery: vibex_core::RemoteLanPairingDiscoverySummary {
                    schema_version: "vibex-lan-pairing.v1".to_string(),
                    window_id: vibex_core::RequestId::new(),
                    server_id: "server-one".to_string(),
                    server_identity_public_key: "server-key".to_string(),
                    protocol_range: vibex_core::RemoteProtocolVersionRange::v2(),
                    permission_level: RemoteDevicePermissionLevel::FullControl,
                    expires_at_ms: vibex_core::unix_timestamp_ms() + 90_000,
                },
                advertisement: vibex_core::RemoteLanPairingAdvertisement {
                    advertisement_id: "advertisement-one".to_string(),
                    service_instance: "vibex-test".to_string(),
                    display_name: "test runtime".to_string(),
                    direct_origin: "https://127.0.0.1:1428".to_string(),
                    protocol_min: 2,
                    protocol_max: 2,
                },
                pending_requests: vec![vibex_core::RemoteLanPairingPendingRequestSummary {
                    request_id: vibex_core::RequestId::new(),
                    display_name: "Pixel".to_string(),
                    device_fingerprint: "A1B2C3".to_string(),
                    verification_code: "4821".to_string(),
                    state: vibex_core::RemoteLanPairingRequestState::Pending,
                    expires_at_ms: vibex_core::unix_timestamp_ms() + 90_000,
                }],
            }
        }

        #[async_trait::async_trait]
        impl RemoteLanPairingSource for TestLanPairingSource {
            async fn start_lan_pairing_window(
                &self,
                permission_level: RemoteDevicePermissionLevel,
                ttl_ms: u32,
            ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot> {
                self.calls.lock().unwrap().push("start");
                assert_eq!(permission_level, RemoteDevicePermissionLevel::FullControl);
                // The client names no lifetime, so the gateway's default is what
                // the runtime advertises.
                assert_eq!(ttl_ms, vibex_core::DEFAULT_PAIRING_TTL_MS);
                let window = window();
                *self.window.lock().unwrap() = Some(window.clone());
                Ok(window)
            }

            async fn start_zero_config_lan_pairing(
                &self,
                permission_level: RemoteDevicePermissionLevel,
                ttl_ms: u32,
            ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot> {
                self.calls.lock().unwrap().push("start_zero_config");
                assert_eq!(permission_level, RemoteDevicePermissionLevel::FullControl);
                assert_eq!(ttl_ms, vibex_core::DEFAULT_PAIRING_TTL_MS);
                let window = window();
                *self.window.lock().unwrap() = Some(window.clone());
                Ok(window)
            }

            fn supports_zero_config_lan_pairing(&self) -> bool {
                true
            }

            async fn lan_pairing_window(
                &self,
            ) -> VibexResult<Option<vibex_core::RemoteLanPairingWindowSnapshot>> {
                self.calls.lock().unwrap().push("status");
                Ok(self.window.lock().unwrap().clone())
            }

            async fn decide_lan_pairing_request(
                &self,
                _request_id: &vibex_core::RequestId,
                approve: bool,
            ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(if approve { "allow" } else { "refuse" });
                let mut guard = self.window.lock().unwrap();
                let window = guard.as_mut().expect("a window was opened");
                window.pending_requests[0].state = if approve {
                    vibex_core::RemoteLanPairingRequestState::Approved
                } else {
                    vibex_core::RemoteLanPairingRequestState::Rejected
                };
                Ok(window.clone())
            }

            async fn cancel_lan_pairing_window(&self) -> VibexResult<()> {
                self.calls.lock().unwrap().push("cancel");
                *self.window.lock().unwrap() = None;
                Ok(())
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        let database_path = directory.path().join("gateway.db");
        let mut connection = open_migrated_database(&database_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        let source = Arc::new(TestLanPairingSource::default());
        let dispatcher = RemoteDispatcher::new(config.service.clone())
            .with_lan_pairing_source(source.clone() as Arc<dyn RemoteLanPairingSource>);
        let gateway = RemoteGateway::new(
            config,
            dispatcher,
            &database_path,
            directory.path().join("identity.json"),
        );
        let admin = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            None,
        );
        let reader = pair_test_device(&database_path, RemoteDevicePermissionLevel::ReadOnly, None);
        let state = gateway_state_for_test(&gateway);

        assert!(
            gateway_features(&state).contains(&"device_lan_pairing".to_string()),
            "a runtime with a LAN pairing source advertises the feature"
        );

        let start = |auth: vibex_core::RemoteAuthProof| {
            RemoteDeviceRequest::StartLanPairing(vibex_core::RemoteDeviceStartLanPairingRequest {
                auth,
                request: vibex_core::RemoteStartLanPairingRequest {
                    permission_level: RemoteDevicePermissionLevel::FullControl,
                    ttl_ms: None,
                },
            })
        };
        // A read-only device cannot make this runtime discoverable.
        let mut denied = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(serde_json::to_value(start(reader.clone())).unwrap()),
        );
        denied.mutation = Some(RemoteMutationContract {
            idempotency_key: "lan-pairing-denied".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        assert_eq!(
            process_rpc_inner(&state, &reader, denied)
                .await
                .unwrap_err()
                .code,
            "remote_permission_denied"
        );

        let mut open = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(serde_json::to_value(start(admin.clone())).unwrap()),
        );
        open.mutation = Some(RemoteMutationContract {
            idempotency_key: "lan-pairing-start".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let opened = process_rpc_inner(&state, &admin, open).await.unwrap();
        let opened: vibex_core::RemoteDeviceLanPairingResponse =
            serde_json::from_value(opened.payload.unwrap()).unwrap();
        let opened = opened.window.expect("the runtime answered with a window");
        assert_eq!(opened.advertisement.service_instance, "vibex-test");
        assert_eq!(opened.pending_requests.len(), 1);

        // The read is a read: no mutation contract, and it answers with the
        // window the runtime is holding.
        let status = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::LanPairingStatus(
                    vibex_core::RemoteDeviceLanPairingStatusRequest {
                        auth: admin.clone(),
                    },
                ))
                .unwrap(),
            ),
        );
        let read = process_rpc_inner(&state, &admin, status).await.unwrap();
        let read: vibex_core::RemoteDeviceLanPairingResponse =
            serde_json::from_value(read.payload.unwrap()).unwrap();
        assert!(read.window.is_some());

        let request_id = opened.pending_requests[0].request_id.clone();
        let mut decide = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::DecideLanPairing(
                    vibex_core::RemoteDeviceLanPairingDecisionRequest {
                        auth: admin.clone(),
                        decision: vibex_core::RemoteLanPairingDecision {
                            request_id,
                            approve: true,
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        decide.mutation = Some(RemoteMutationContract {
            idempotency_key: "lan-pairing-allow".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let decided = process_rpc_inner(&state, &admin, decide).await.unwrap();
        let decided: vibex_core::RemoteDeviceLanPairingResponse =
            serde_json::from_value(decided.payload.unwrap()).unwrap();
        assert_eq!(
            decided.window.unwrap().pending_requests[0].state,
            vibex_core::RemoteLanPairingRequestState::Approved
        );

        let mut cancel = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::CancelLanPairing(
                    vibex_core::RemoteDeviceCancelLanPairingRequest {
                        auth: admin.clone(),
                    },
                ))
                .unwrap(),
            ),
        );
        cancel.mutation = Some(RemoteMutationContract {
            idempotency_key: "lan-pairing-cancel".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let cancelled = process_rpc_inner(&state, &admin, cancel).await.unwrap();
        let cancelled: vibex_core::RemoteDeviceLanPairingResponse =
            serde_json::from_value(cancelled.payload.unwrap()).unwrap();
        assert!(cancelled.window.is_none());

        assert_eq!(
            source.calls.lock().unwrap().as_slice(),
            ["start", "status", "allow", "cancel"]
        );
    }

    /// Recovery operations must run where the runtime data lives: the client
    /// sends intent, the authority resolves the path, and read-only devices
    /// cannot trigger a restore.
    #[tokio::test]
    async fn recovery_rpc_runs_on_the_authority_and_reports_paths() {
        struct TestRecoverySource {
            calls: Mutex<Vec<&'static str>>,
        }

        #[async_trait::async_trait]
        impl RemoteRecoverySource for TestRecoverySource {
            async fn export_diagnostics(
                &self,
                payload: vibex_core::DiagnosticExportPayload,
            ) -> VibexResult<vibex_core::DiagnosticExportOutcome> {
                self.calls.lock().unwrap().push("diagnostics");
                assert!(payload.request.is_none());
                Ok(vibex_core::DiagnosticExportOutcome {
                    destination: "/authority/home/diagnostics.json".to_string(),
                    redaction_verified: true,
                })
            }

            async fn backup_create(
                &self,
                payload: vibex_core::BackupCreatePayload,
            ) -> VibexResult<vibex_core::BackupCreateOutcome> {
                self.calls.lock().unwrap().push("backup_create");
                assert!(payload.destination.is_none());
                Ok(vibex_core::BackupCreateOutcome {
                    backup_dir: "/authority/home/backup-1700000000000".to_string(),
                })
            }

            async fn backup_inspect(
                &self,
                payload: vibex_core::BackupInspectPayload,
            ) -> VibexResult<vibex_core::BackupInspectOutcome> {
                self.calls.lock().unwrap().push("backup_inspect");
                assert!(payload.backup_dir.is_none());
                Ok(vibex_core::BackupInspectOutcome {
                    backup_dir: "/authority/home/backup-manual".to_string(),
                    database_schema_version: 42,
                    migration_compatibility: vibex_core::BackupMigrationCompatibility::Ready,
                })
            }

            async fn backup_restore(
                &self,
                payload: vibex_core::BackupRestorePayload,
            ) -> VibexResult<vibex_core::BackupRestoreOutcome> {
                self.calls.lock().unwrap().push("backup_restore");
                assert!(payload.backup_dir.is_none());
                assert!(payload.target_db_path.is_none());
                Ok(vibex_core::BackupRestoreOutcome {
                    target_db_path: "/authority/home/management-restored.db".to_string(),
                    status: vibex_core::BackupRestoreOutcomeStatus::Restored,
                })
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config.service.enabled = true;
        let database_path = directory.path().join("gateway.db");
        let mut connection = open_migrated_database(&database_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        let source = Arc::new(TestRecoverySource {
            calls: Mutex::new(Vec::new()),
        });
        let dispatcher = RemoteDispatcher::new(config.service.clone())
            .with_recovery_source(source.clone() as Arc<dyn RemoteRecoverySource>);
        let gateway = RemoteGateway::new(
            config,
            dispatcher,
            &database_path,
            directory.path().join("identity.json"),
        );
        let admin = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            None,
        );
        let reader = pair_test_device(&database_path, RemoteDevicePermissionLevel::ReadOnly, None);
        let state = gateway_state_for_test(&gateway);

        assert!(
            gateway_features(&state).contains(&"recovery".to_string()),
            "a service with a recovery source advertises the feature"
        );

        // The read-shaped inspect needs no mutation contract.
        let inspect = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::BackupInspect(
                    vibex_core::RemoteDeviceBackupInspectRequest {
                        auth: admin.clone(),
                        payload: vibex_core::BackupInspectPayload::default(),
                    },
                ))
                .unwrap(),
            ),
        );
        let inspected = process_rpc_inner(&state, &admin, inspect).await.unwrap();
        let inspected: vibex_core::RemoteDeviceBackupInspectResponse =
            serde_json::from_value(inspected.payload.unwrap()).unwrap();
        assert_eq!(inspected.outcome.database_schema_version, 42);
        assert_eq!(
            inspected.outcome.backup_dir,
            "/authority/home/backup-manual"
        );

        let mut export = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::ExportDiagnostics(
                    vibex_core::RemoteDeviceDiagnosticsExportRequest {
                        auth: admin.clone(),
                        payload: vibex_core::DiagnosticExportPayload::default(),
                    },
                ))
                .unwrap(),
            ),
        );
        export.mutation = Some(RemoteMutationContract {
            idempotency_key: "recovery-diagnostics-export".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let exported = process_rpc_inner(&state, &admin, export).await.unwrap();
        let exported: vibex_core::RemoteDeviceDiagnosticsExportResponse =
            serde_json::from_value(exported.payload.unwrap()).unwrap();
        assert!(exported.outcome.redaction_verified);
        assert_eq!(
            exported.outcome.destination,
            "/authority/home/diagnostics.json"
        );

        let mut restore = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::BackupRestore(
                    vibex_core::RemoteDeviceBackupRestoreRequest {
                        auth: reader.clone(),
                        payload: vibex_core::BackupRestorePayload::default(),
                    },
                ))
                .unwrap(),
            ),
        );
        restore.mutation = Some(RemoteMutationContract {
            idempotency_key: "recovery-reader-restore".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        assert!(
            process_rpc_inner(&state, &reader, restore).await.is_err(),
            "a read-only device cannot restore a backup"
        );

        assert_eq!(
            *source.calls.lock().unwrap(),
            vec!["backup_inspect", "diagnostics"]
        );
    }

    #[tokio::test]
    async fn publish_sidebar_invalidation_coalesces_bursts_to_leading_and_trailing() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("sidebar-coalesce.db");
        let identity_path = dir.path().join("identity.json");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            &db_path,
            &identity_path,
        );
        let mut events = gateway.inner.domain_events.subscribe();

        // A rapid burst of invalidations emits immediately once (leading edge)
        // and schedules at most one trailing invalidation for the window.
        for _ in 0..20 {
            gateway.publish_sidebar_invalidation().unwrap();
        }
        let first = events.try_recv().unwrap();
        assert_eq!(first.channel, "sidebar");
        assert_eq!(first.sequence, 1);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        let trailing = tokio::time::timeout(
            SIDEBAR_INVALIDATION_COALESCE_WINDOW + Duration::from_millis(250),
            events.recv(),
        )
        .await
        .expect("trailing sidebar invalidation arrives after coalesce window")
        .unwrap();
        assert_eq!(trailing.channel, "sidebar");
        assert_eq!(trailing.sequence, 2);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    /// A burst of catalogue changes costs one leading and one trailing event,
    /// and the trailing one names every session its window changed, at the
    /// revision current when it leaves.
    #[tokio::test]
    async fn sidebar_events_carry_the_catalogue_change_behind_them() {
        let dir = tempfile::tempdir().unwrap();
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            dir.path().join("sidebar-payload.db"),
            dir.path().join("identity.json"),
        );
        let mut events = gateway.inner.domain_events.subscribe();
        let first = VibexSessionId::new();
        let second = VibexSessionId::new();
        let gone = VibexSessionId::new();

        gateway
            .publish_session_catalog_changes([first.clone()], std::iter::empty())
            .unwrap();
        gateway
            .publish_session_catalog_changes([second.clone(), first.clone()], [gone.clone()])
            .unwrap();
        gateway.publish_sidebar_invalidation().unwrap();

        let payload = |event: RemoteEventV2| {
            serde_json::from_value::<vibex_core::RemoteSidebarEventPayload>(
                event.payload.expect("a sidebar event carries its change"),
            )
            .unwrap()
        };
        let leading = payload(events.try_recv().unwrap());
        assert_eq!(leading.revision, 1);
        assert_eq!(leading.changed_session_ids, vec![first.clone()]);
        let trailing = tokio::time::timeout(
            SIDEBAR_INVALIDATION_COALESCE_WINDOW + Duration::from_millis(250),
            events.recv(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(trailing.channel, "sidebar");
        let trailing = payload(trailing);
        assert_eq!(trailing.revision, 5);
        assert_eq!(trailing.catalog_epoch, leading.catalog_epoch);
        let mut changed = trailing.changed_session_ids.clone();
        changed.sort();
        let mut expected = vec![first, second];
        expected.sort();
        assert_eq!(changed, expected);
        assert_eq!(trailing.removed_session_ids, vec![gone]);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        gateway.publish_catalog_reset().unwrap();
        tokio::time::sleep(SIDEBAR_INVALIDATION_COALESCE_WINDOW + Duration::from_millis(50)).await;
        let reset = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(payload(reset).overflow, "a lost change is an overflow");
    }

    /// Only a connection whose hello asked for `sidebar_event_payload_v1` sees
    /// the payload; every other one gets the payload-less invalidation an older
    /// client has always received.
    #[test]
    fn the_sidebar_payload_reaches_only_connections_that_asked_for_it() {
        let event = RemoteEventV2 {
            event_id: EventId::new(),
            channel: "sidebar".to_string(),
            generation: 1,
            sequence: 1,
            correlation_id: None,
            payload: Some(serde_json::json!({ "catalogEpoch": 1, "revision": 2 })),
            emitted_at_ms: 0,
        };
        let old_client = GatewaySubscriptions::default();
        assert_eq!(old_client.shape_event(event.clone()).payload, None);

        let mut new_client = GatewaySubscriptions::default();
        new_client.apply_hello_capabilities(&[
            "rpc".to_string(),
            REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1.to_string(),
        ]);
        assert_eq!(new_client.shape_event(event.clone()).payload, event.payload);

        // Other channels keep their payloads whatever the client advertised.
        let device = RemoteEventV2 {
            channel: "device".to_string(),
            ..event.clone()
        };
        assert_eq!(
            old_client.shape_event(device.clone()).payload,
            device.payload
        );
        assert!(gateway_capabilities().contains(&REMOTE_CAPABILITY_CATALOG_DELTA_V1.to_string()));
    }

    /// `flow_ack_v1` is a promise about the desktop's Relay writer, so only a
    /// Relay session's `ServerInfo` makes it; a Direct client never acks.
    #[test]
    fn only_relay_server_info_advertises_flow_ack() {
        let flow_ack = vibex_core::REMOTE_CAPABILITY_FLOW_ACK_V1.to_string();
        assert!(!gateway_capabilities().contains(&flow_ack));
        let relay = relay_gateway_capabilities();
        assert!(relay.contains(&flow_ack));
        assert!(gateway_capabilities().iter().all(|cap| relay.contains(cap)));
    }

    /// A workspace mutation the dispatcher records reaches connected clients
    /// through the gateway's coalesced emitter, like any other catalogue change.
    #[tokio::test]
    async fn a_change_the_dispatcher_records_is_published_as_a_sidebar_event() {
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled());
        let catalog = dispatcher.catalog_log();
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            dispatcher,
            dir.path().join("sidebar-dispatcher.db"),
            dir.path().join("identity.json"),
        );
        let mut events = gateway.inner.domain_events.subscribe();
        catalog.record([CatalogChangeKind::Workspaces]);
        let event = events.try_recv().unwrap();
        assert_eq!(event.channel, "sidebar");
        assert_eq!(event.payload.unwrap()["revision"], 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_rpc_isolated_completes_on_multithread_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("isolated-rpc.db");
        let identity_path = dir.path().join("identity.json");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            &db_path,
            &identity_path,
        );
        let admin = pair_test_device(&db_path, RemoteDevicePermissionLevel::FullControl, None);
        let state = gateway_state_for_test(&gateway);
        let request = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::ListDevices(RemoteDeviceListRequest {
                    auth: admin.clone(),
                }))
                .unwrap(),
            ),
        );
        let response =
            run_rpc_isolated(state, admin, RemoteDeviceRole::Client, request, None).await;
        assert!(
            response.error.is_none(),
            "unexpected RPC error: {:?}",
            response.error
        );
        let listed: RemoteDeviceListResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert!(!listed.devices.is_empty());
    }

    /// Dropping the owner of the Relay event pumps must stop them.
    ///
    /// `relay_outbound` spawns three agent event pumps and hands the caller an
    /// `Arc<GatewayEventTasks>`. The desktop stores that handle on the session,
    /// so a session it replaces (`sessions.retain` when a device reconnects)
    /// has to take the pumps down with it. They used to be left running: each
    /// one still held its agent subscription and kept sealing timeline and
    /// notification frames into a channel whose receiver had been moved to a
    /// forwarding task, so nothing ever observed the session ending. The Relay
    /// link then showed the desktop writing hundreds of KB/s while reading
    /// almost nothing, and the phone timed out on heartbeats.
    ///
    /// A `JoinHandle` only detaches on drop, so this asserts the explicit
    /// `Drop` really aborts rather than merely forgetting.
    #[tokio::test]
    async fn dropping_gateway_event_tasks_stops_its_pumps() {
        let (timeline_tx, timeline_rx) = tokio::sync::oneshot::channel::<()>();
        let (notifications_tx, notifications_rx) = tokio::sync::oneshot::channel::<()>();
        let (domains_tx, domains_rx) = tokio::sync::oneshot::channel::<()>();

        // Each pump reports through a sender dropped when the task is aborted.
        let tasks = GatewayEventTasks {
            timeline: tokio::spawn(async move {
                let _hold = timeline_tx;
                std::future::pending::<()>().await;
            }),
            notifications: tokio::spawn(async move {
                let _hold = notifications_tx;
                std::future::pending::<()>().await;
            }),
            domains: tokio::spawn(async move {
                let _hold = domains_tx;
                std::future::pending::<()>().await;
            }),
            relay_cleanup: None,
        };

        // Nothing has finished yet, so every receiver is still pending.
        assert!(!tasks.timeline.is_finished());
        let owned = Arc::new(tasks);
        assert_eq!(Arc::strong_count(&owned), 1);

        // Dropping the only strong handle must abort all three pumps, which
        // resolves each receiver with a cancellation error.
        drop(owned);
        assert!(
            timeline_rx.await.is_err(),
            "timeline pump outlived its owner"
        );
        assert!(
            notifications_rx.await.is_err(),
            "notification pump outlived its owner"
        );
        assert!(domains_rx.await.is_err(), "domain pump outlived its owner");
    }

    /// The forwarding loop must not keep the pumps alive by itself.
    ///
    /// `relay_outbound` gives that loop a `Weak`, not a strong clone: with a
    /// strong one, a session the desktop had already dropped would leave the
    /// pumps running for as long as the loop drained its channel, which is
    /// precisely the stall this fix removes.
    #[tokio::test]
    async fn the_forwarding_loop_only_borrows_the_event_tasks() {
        let (timeline_tx, timeline_rx) = tokio::sync::oneshot::channel::<()>();
        let tasks = Arc::new(GatewayEventTasks {
            timeline: tokio::spawn(async move {
                let _hold = timeline_tx;
                std::future::pending::<()>().await;
            }),
            notifications: tokio::spawn(async { std::future::pending::<()>().await }),
            domains: tokio::spawn(async { std::future::pending::<()>().await }),
            relay_cleanup: None,
        });

        // This is what the spawned loop holds.
        let borrowed = Arc::downgrade(&tasks);
        assert_eq!(Arc::strong_count(&tasks), 1);

        drop(tasks);
        assert!(
            borrowed.upgrade().is_none(),
            "a weak handle must not keep the pumps alive"
        );
        assert!(timeline_rx.await.is_err(), "the pump outlived its owner");
    }

    #[tokio::test]
    async fn live_phone_screen_frame_tolerates_sequence_gaps_and_rejects_replays() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("phone-live-seq.db");
        let identity_path = dir.path().join("identity.json");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            &db_path,
            &identity_path,
        );
        let proof = pair_test_device(&db_path, RemoteDevicePermissionLevel::FullControl, None);
        let state = gateway_state_for_test(&gateway);
        let connection = open_migrated_database(&db_path).unwrap();
        let auth = RemoteTrustService::authenticate(&connection, proof.clone()).unwrap();
        let ticket = WsTicketRecord {
            proof,
            auth,
            expires_at_ms: unix_timestamp_ms() + 60_000,
            proof_challenge: "challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        let (outbound_tx, _outbound_rx) = mpsc::channel(4);
        let mut sequences = HashMap::new();
        let mut frames = gateway.subscribe_phone_frames();

        let make_frame = |sequence: u64, payload: Vec<u8>| {
            RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersionRange::v2().max,
                    kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                    stream_id: format!("{REMOTE_PHONE_STREAM_ID_PREFIX}test-1"),
                    request_id: None,
                    generation: 1,
                    sequence,
                    offset: 0,
                    total_size: Some(payload.len() as u64),
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: payload.len() as u32,
                },
                payload,
            }
            .encode()
            .unwrap()
        };

        // Sequence 1 -> 5 (dropped intermediate frames 2..4) must succeed for live preview.
        handle_active_binary(
            &state,
            &ticket,
            &make_frame(1, vec![0xFF, 0xD8, 0x01, 0xFF, 0xD9]),
            &outbound_tx,
            &mut sequences,
        )
        .await
        .expect("frame 1 accepted");
        assert_eq!(frames.recv().await.unwrap().sequence, 1);

        handle_active_binary(
            &state,
            &ticket,
            &make_frame(5, vec![0xFF, 0xD8, 0x05, 0xFF, 0xD9]),
            &outbound_tx,
            &mut sequences,
        )
        .await
        .expect("frame 5 with gap accepted for lossy live preview");
        assert_eq!(frames.recv().await.unwrap().sequence, 5);

        // Replaying sequence 5 or going backwards to 3 must still be rejected.
        let dup = handle_active_binary(
            &state,
            &ticket,
            &make_frame(5, vec![0xFF, 0xD8, 0x05, 0xFF, 0xD9]),
            &outbound_tx,
            &mut sequences,
        )
        .await
        .unwrap_err();
        assert_eq!(dup.code, "remote_binary_replay_detected");

        let old = handle_active_binary(
            &state,
            &ticket,
            &make_frame(3, vec![0xFF, 0xD8, 0x03, 0xFF, 0xD9]),
            &outbound_tx,
            &mut sequences,
        )
        .await
        .unwrap_err();
        assert_eq!(old.code, "remote_binary_replay_detected");
    }

    #[tokio::test]
    async fn relay_server_live_preview_blocks_incoming_relay_frames_even_when_local_allows() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("phone-live-server-policy.db");
        let identity_path = dir.path().join("identity.json");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            &db_path,
            &identity_path,
        );
        gateway.set_relay_live_preview(true).unwrap();
        gateway.set_relay_server_live_preview(false);
        assert!(!gateway.relay_server_live_preview_allowed());

        let proof = pair_test_device(&db_path, RemoteDevicePermissionLevel::FullControl, None);
        let state = gateway_state_for_test(&gateway);
        let connection = open_migrated_database(&db_path).unwrap();
        let auth = RemoteTrustService::authenticate(&connection, proof.clone()).unwrap();
        let relay_ticket = WsTicketRecord {
            proof: proof.clone(),
            auth: auth.clone(),
            expires_at_ms: unix_timestamp_ms() + 60_000,
            proof_challenge: "challenge".to_string(),
            relay_authenticated: true,
            connection_auth: None,
        };
        let direct_ticket = WsTicketRecord {
            proof,
            auth,
            expires_at_ms: unix_timestamp_ms() + 60_000,
            proof_challenge: "challenge".to_string(),
            relay_authenticated: false,
            connection_auth: None,
        };
        let (outbound_tx, _outbound_rx) = mpsc::channel(4);
        let mut sequences = HashMap::new();
        let payload = vec![0xFF, 0xD8, 0x01, 0xFF, 0xD9];
        let encoded = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersionRange::v2().max,
                kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                stream_id: format!("{REMOTE_PHONE_STREAM_ID_PREFIX}test-relay"),
                request_id: None,
                generation: 1,
                sequence: 1,
                offset: 0,
                total_size: Some(payload.len() as u64),
                snapshot: false,
                end_of_stream: false,
                checksum_sha256: None,
                payload_length: payload.len() as u32,
            },
            payload,
        }
        .encode()
        .unwrap();

        let err = handle_active_binary(
            &state,
            &relay_ticket,
            &encoded,
            &outbound_tx,
            &mut sequences,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "remote_relay_server_live_preview_disabled");

        // Direct leg remains allowed even while Relay server disallows live preview.
        handle_active_binary(
            &state,
            &direct_ticket,
            &encoded,
            &outbound_tx,
            &mut sequences,
        )
        .await
        .expect("direct frame must remain allowed");
    }

    #[tokio::test]
    async fn live_phone_frame_emits_frame_ack_only_for_capable_devices_and_relay_clamps_stream_start()
     {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("phone-live-ack.db");
        let identity_path = dir.path().join("identity.json");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            &db_path,
            &identity_path,
        );
        let proof = pair_test_device(&db_path, RemoteDevicePermissionLevel::FullControl, None);
        let state = gateway_state_for_test(&gateway);
        let connection = open_migrated_database(&db_path).unwrap();
        let auth = RemoteTrustService::authenticate(&connection, proof.clone()).unwrap();
        let audit_query = vibex_core::RemoteAuditListRequest {
            device_id: Some(auth.device_id.clone()),
            limit: Some(100),
        };
        let initial_audit_count = vibex_db::RemoteAuditRepository::list(&connection, &audit_query)
            .unwrap()
            .len();

        // verify_active_proof checks the device without writing extra DeviceAuthenticated rows.
        RemoteTrustService::verify_active_proof(&connection, &proof).unwrap();
        let after_verify_count = vibex_db::RemoteAuditRepository::list(&connection, &audit_query)
            .unwrap()
            .len();
        assert_eq!(initial_audit_count, after_verify_count);

        // Register the device on Relay WITHOUT phone_frame_ack.v1 first -> no FrameAck emitted.
        let (relay_tx, mut relay_rx) = mpsc::channel(4);
        let relay_conn = RequestId::new();
        state
            .registry
            .register_relay_with_outbound(
                relay_conn.clone(),
                auth.device_id.clone(),
                RemoteDeviceRole::Client,
                relay_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                "chal-1".to_string(),
            )
            .unwrap();

        let ticket = WsTicketRecord {
            proof: proof.clone(),
            auth: auth.clone(),
            expires_at_ms: unix_timestamp_ms() + 60_000,
            proof_challenge: "chal-1".to_string(),
            relay_authenticated: true,
            connection_auth: None,
        };
        let (outbound_tx, mut outbound_rx) = mpsc::channel(4);
        let mut sequences = HashMap::new();
        let encode_frame = |seq: u64| {
            let payload = vec![0xFF, 0xD8, seq as u8, 0xFF, 0xD9];
            RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersionRange::v2().max,
                    kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                    stream_id: format!("{REMOTE_PHONE_STREAM_ID_PREFIX}ack-test"),
                    request_id: None,
                    generation: 1,
                    sequence: seq,
                    offset: 0,
                    total_size: Some(payload.len() as u64),
                    snapshot: false,
                    end_of_stream: false,
                    checksum_sha256: None,
                    payload_length: payload.len() as u32,
                },
                payload,
            }
            .encode()
            .unwrap()
        };

        handle_active_binary(
            &state,
            &ticket,
            &encode_frame(1),
            &outbound_tx,
            &mut sequences,
        )
        .await
        .unwrap();
        assert!(
            outbound_rx.try_recv().is_err(),
            "old client without phone_frame_ack.v1 must not receive FrameAck"
        );

        // Once the device advertises phone_frame_ack.v1, live frames emit FrameAck.
        state.registry.update_relay_device_capabilities(
            &auth.device_id,
            "chal-1",
            vec![
                REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string(),
                REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1.to_string(),
            ],
        );
        handle_active_binary(
            &state,
            &ticket,
            &encode_frame(2),
            &outbound_tx,
            &mut sequences,
        )
        .await
        .unwrap();
        let ack_frame = outbound_rx
            .try_recv()
            .expect("capable client must receive FrameAck");
        let Ok(ack_text) = ack_frame.into_json_text() else {
            panic!("expected text FrameAck");
        };
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&ack_text).unwrap(),
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::FrameAck(RemotePhoneFrameAckV2 {
                stream_id: format!("{REMOTE_PHONE_STREAM_ID_PREFIX}ack-test"),
                sequence: 2,
            }))
        );

        // Relay stream_start RPC must clamp fps/max_width/jpeg_quality to Relay-safe caps.
        let req = RemoteDeviceRpcRequestV2::new(
            "device.phone.stream_start",
            Some(serde_json::json!({
                "fps": 10,
                "max_width": 720,
                "jpeg_quality": 72,
                "skip_unchanged": true
            })),
            5_000,
            None,
        );
        let req_id = req.request_id.clone();
        let registry = state.registry.clone();
        let device_id = auth.device_id.clone();
        let call_task = tokio::spawn(async move {
            registry
                .call_device_rpc(
                    &device_id,
                    req,
                    RelayLivePreviewPolicy {
                        local_allowed: true,
                        server_allowed: true,
                    },
                )
                .await
        });
        let OutboundFrame::Text(sent) = relay_rx.recv().await.expect("stream_start sent") else {
            panic!("expected text stream_start");
        };
        let RemoteJsonMessageV2::DeviceRpcRequest(sent_req) = serde_json::from_str(&sent).unwrap()
        else {
            panic!("expected DeviceRpcRequest");
        };
        let params = sent_req.params.expect("clamped params");
        assert_eq!(params["fps"], RELAY_LIVE_PREVIEW_MAX_FPS);
        assert_eq!(params["max_width"], RELAY_LIVE_PREVIEW_MAX_WIDTH);
        assert_eq!(params["jpeg_quality"], RELAY_LIVE_PREVIEW_MAX_JPEG_QUALITY);
        assert_eq!(params["skip_unchanged"], true);

        state.registry.complete_device_rpc(
            &auth.device_id,
            RemoteDeviceRpcResponseV2::success(
                req_id,
                Some(serde_json::json!({"ok": true})),
                false,
            ),
        );
        call_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn direct_ws_evicts_unresponsive_peer_after_idle_timeout() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config.ws_keepalive_interval_ms = 40;
        config.ws_idle_timeout_ms = 120;
        let gateway = test_gateway(&directory, config);
        let database_path = directory.path().join("gateway.db");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public = PublicKey::from(&device_identity);
        let auth = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(device_public.as_bytes())),
        );
        let address = gateway.start().await.unwrap().unwrap();
        let origin = format!("http://{address}");

        let ticket = issue_test_ticket(&gateway, auth.clone()).await;
        let (mut socket, _) =
            tokio_tungstenite::connect_async(ws_request(address, &origin, &ticket.subprotocol))
                .await
                .unwrap();
        let client_ephemeral = StaticSecret::random_from_rng(OsRng);
        let client_ephemeral_public = PublicKey::from(&client_ephemeral);
        let identity = gateway.identity().unwrap();
        let mut hello = RemoteHello {
            client_id: "frozen-phone-test".to_string(),
            client_type: vibex_core::RemoteClientType::Mobile,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: auth.device_id.clone(),
            device_identity_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(device_public.as_bytes()),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(client_ephemeral_public.as_bytes()),
            identity_proof: String::new(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        let transcript = hello_transcript(
            &hello,
            &ticket.proof_challenge,
            identity.server_id(),
            gateway.status().session_epoch,
        )
        .unwrap();
        let server_public =
            decode_x25519_public_key(&identity.public_key_base64(), "test_server_key_invalid")
                .unwrap();
        let shared = device_identity.diffie_hellman(&server_public);
        let key = derive_key(
            shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )
        .unwrap();
        hello.identity_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(authentication_tag(&key, &transcript).unwrap());
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::to_string(&RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Hello(hello),
                ))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        // Read ServerInfo so the connection is fully established, then stop
        // reading/responding to simulate a frozen locked phone.
        let _server_info = tokio::time::timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(gateway.status().active_connections, 1);

        let evicted = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if gateway.status().active_connections == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await;
        assert!(
            evicted.is_ok(),
            "gateway must evict an unresponsive direct WebSocket after ws_idle_timeout_ms"
        );
        drop(socket);
        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn relay_outbound_probes_and_evicts_silent_peer_after_idle_timeout() {
        let directory = tempfile::tempdir().unwrap();
        let config = RemoteGatewayConfig {
            ws_keepalive_interval_ms: 40,
            ws_idle_timeout_ms: 140,
            ..Default::default()
        };
        let gateway = test_gateway(&directory, config);
        let database_path = directory.path().join("gateway.db");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public = PublicKey::from(&device_identity);
        let device_public_b64 =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(device_public.as_bytes());
        let auth = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(device_public_b64.clone()),
        );
        let context = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let subscriptions = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let (_sender, mut receiver, _tasks) = gateway
            .relay_outbound(&context, subscriptions.clone())
            .unwrap();
        assert_eq!(gateway.status().active_connections, 1);

        // First silent interval triggers a server-initiated Control::Ping.
        let probe = tokio::time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let nonce = match probe {
            RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::Control(RemoteControlMessageV2::Ping(ping)),
                ..
            } => ping.nonce,
            other => panic!("expected server Control::Ping probe, got {other:?}"),
        };

        // Replying with Control::Pong is accepted and refreshes liveness.
        let mut attachment_tasks = RelayAttachmentTasks::default();
        let reply = gateway
            .relay_process_json(
                &context,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(RemotePing {
                    nonce,
                    sent_at_ms: unix_timestamp_ms(),
                })),
                &subscriptions,
                Some(&auth),
                None,
                &mut attachment_tasks,
            )
            .await
            .expect("Control::Pong over Relay must be accepted");
        assert!(reply.is_empty());
        assert_eq!(gateway.status().active_connections, 1);

        // Going completely silent afterwards closes and unregisters the Relay session.
        let closed = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(frame) = receiver.recv().await {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)),
                    ..
                } = frame
                {
                    return Some(reason);
                }
            }
            None
        })
        .await
        .unwrap();
        assert!(
            closed.is_some(),
            "silent Relay peer must receive a Close frame on idle timeout"
        );

        let unregistered = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if gateway.status().active_connections == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            unregistered.is_ok(),
            "silent Relay session must be unregistered after idle timeout"
        );
    }

    fn signed_relay_hello(
        gateway: &RemoteGateway,
        context: &RelayRemoteHandshakeContext,
        auth: &RemoteAuthProof,
        device_identity: &StaticSecret,
        capabilities: Vec<String>,
    ) -> RemoteHello {
        let client_ephemeral = StaticSecret::random_from_rng(OsRng);
        let client_ephemeral_public = PublicKey::from(&client_ephemeral);
        let mut hello = RemoteHello {
            client_id: "relay-test-mobile".to_string(),
            client_type: vibex_core::RemoteClientType::Mobile,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: auth.device_id.clone(),
            device_identity_public_key: context.device_identity_public_key.clone(),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(client_ephemeral_public.as_bytes()),
            identity_proof: String::new(),
            relay_auth: Some(auth.clone()),
            transport_endpoint: Some(context.transport_endpoint.clone()),
            permission_context_hash: Some(context.permission_context_hash.clone()),
            capabilities,
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        sign_relay_hello(gateway, context, device_identity, &mut hello);
        hello
    }

    /// Recomputes a Relay hello's identity proof over its current fields.
    fn sign_relay_hello(
        gateway: &RemoteGateway,
        context: &RelayRemoteHandshakeContext,
        device_identity: &StaticSecret,
        hello: &mut RemoteHello,
    ) {
        let identity = gateway.identity().unwrap();
        let transcript = hello_transcript(
            hello,
            &context.proof_challenge,
            identity.server_id(),
            context.session_epoch,
        )
        .unwrap();
        let server_public =
            decode_x25519_public_key(&identity.public_key_base64(), "test_server_key_invalid")
                .unwrap();
        let shared = device_identity.diffie_hellman(&server_public);
        let key = derive_key(
            shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )
        .unwrap();
        hello.identity_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(authentication_tag(&key, &transcript).unwrap());
    }

    #[tokio::test]
    async fn relay_outbound_drop_unregisters_stale_session_and_routes_rpc_to_live_session() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(&directory, RemoteGatewayConfig::default());
        let database_path = directory.path().join("gateway.db");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&device_identity).as_bytes());
        let auth = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(device_public_b64.clone()),
        );

        let subscriptions_old = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let context_old = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let (_tx_old, rx_old, tasks_old) = gateway
            .relay_outbound(&context_old, subscriptions_old.clone())
            .unwrap();
        let mut attachments_old = RelayAttachmentTasks::default();
        let hello_old = signed_relay_hello(
            &gateway,
            &context_old,
            &auth,
            &device_identity,
            vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
        );
        gateway
            .relay_process_json(
                &context_old,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello_old)),
                &subscriptions_old,
                None,
                None,
                &mut attachments_old,
            )
            .await
            .unwrap();
        assert_eq!(gateway.status().active_connections, 1);

        // Mobile reconnects over Relay with a fresh handshake context, and the
        // desktop replaces/drops the superseded session.
        let subscriptions_new = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let context_new = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let (_tx_new, mut rx_new, _tasks_new) = gateway
            .relay_outbound(&context_new, subscriptions_new.clone())
            .unwrap();
        let mut attachments_new = RelayAttachmentTasks::default();
        let hello_new = signed_relay_hello(
            &gateway,
            &context_new,
            &auth,
            &device_identity,
            vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
        );
        gateway
            .relay_process_json(
                &context_new,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello_new)),
                &subscriptions_new,
                None,
                None,
                &mut attachments_new,
            )
            .await
            .unwrap();
        assert_eq!(gateway.status().active_connections, 2);

        drop(rx_old);
        drop(tasks_old);
        assert_eq!(
            gateway.status().active_connections,
            1,
            "dropping the superseded Relay session must unregister it immediately"
        );

        let request = RemoteDeviceRpcRequestV2::new("device.phone.status", None, 2_000, None);
        let req_id = request.request_id.clone();
        let gateway_for_rpc = gateway.clone();
        let device_for_rpc = auth.device_id.clone();
        let rpc_task = tokio::spawn(async move {
            gateway_for_rpc
                .call_device_rpc(&device_for_rpc, request)
                .await
        });

        let delivered = tokio::time::timeout(Duration::from_secs(1), rx_new.recv())
            .await
            .expect("RPC must arrive on the live Relay session without timing out")
            .expect("live Relay outbound receiver must remain open");
        match delivered {
            RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::DeviceRpcRequest(req),
                ..
            } => {
                assert_eq!(req.request_id, req_id);
                assert_eq!(req.method, "device.phone.status");
            }
            other => panic!("expected DeviceRpcRequest on live Relay session, got {other:?}"),
        }

        gateway
            .relay_process_json(
                &context_new,
                RemoteJsonMessageV2::DeviceRpcResponse(RemoteDeviceRpcResponseV2::success(
                    req_id,
                    Some(serde_json::json!({ "ready": true })),
                    false,
                )),
                &subscriptions_new,
                Some(&auth),
                None,
                &mut attachments_new,
            )
            .await
            .unwrap();

        let outcome = rpc_task.await.unwrap().unwrap();
        assert!(outcome.response.ok);
    }

    #[tokio::test]
    async fn relay_outbound_dropping_receiver_alone_evicts_connection() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(&directory, RemoteGatewayConfig::default());
        let database_path = directory.path().join("gateway.db");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&device_identity).as_bytes());
        let auth = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(device_public_b64.clone()),
        );
        let context = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let subscriptions = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let (_sender, receiver, _tasks) = gateway.relay_outbound(&context, subscriptions).unwrap();
        assert_eq!(gateway.status().active_connections, 1);

        drop(receiver);

        let unregistered = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if gateway.status().active_connections == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            unregistered.is_ok(),
            "dropping the Relay outbound receiver must terminate and unregister the connection"
        );
    }

    #[tokio::test]
    async fn relay_activity_and_capabilities_are_scoped_to_matching_session() {
        let directory = tempfile::tempdir().unwrap();
        let config = RemoteGatewayConfig {
            ws_keepalive_interval_ms: 80,
            ws_idle_timeout_ms: 300,
            ..Default::default()
        };
        let gateway = test_gateway(&directory, config);
        let database_path = directory.path().join("gateway.db");
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&device_identity).as_bytes());
        let auth = pair_test_device(
            &database_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(device_public_b64.clone()),
        );

        let subs_silent = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let ctx_silent = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let (_tx_silent, mut rx_silent, _tasks_silent) = gateway
            .relay_outbound(&ctx_silent, subs_silent.clone())
            .unwrap();

        let subs_active = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let ctx_active = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let (_tx_active, _rx_active, _tasks_active) = gateway
            .relay_outbound(&ctx_active, subs_active.clone())
            .unwrap();

        let mut attachments_active = RelayAttachmentTasks::default();
        let hello_active = signed_relay_hello(
            &gateway,
            &ctx_active,
            &auth,
            &device_identity,
            vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
        );
        gateway
            .relay_process_json(
                &ctx_active,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello_active)),
                &subs_active,
                None,
                None,
                &mut attachments_active,
            )
            .await
            .unwrap();

        // Hello on ctx_active must NOT copy android_vscreen.v1 onto ctx_silent.
        {
            let connections = gateway.inner.registry.connections.lock().unwrap();
            let silent_conn = connections
                .values()
                .find(|c| {
                    c.relay_session_key.as_deref() == Some(ctx_silent.proof_challenge.as_str())
                })
                .expect("silent connection registered");
            let active_conn = connections
                .values()
                .find(|c| {
                    c.relay_session_key.as_deref() == Some(ctx_active.proof_challenge.as_str())
                })
                .expect("active connection registered");
            assert!(
                silent_conn.capabilities.is_empty(),
                "sibling Relay session must not inherit capabilities from active Hello"
            );
            assert!(
                active_conn
                    .capabilities
                    .iter()
                    .any(|cap| cap == REMOTE_CAPABILITY_ANDROID_VSCREEN_V1)
            );
        }

        // Keep ctx_active alive with periodic Pongs while ctx_silent stays quiet.
        // Activity on ctx_active must NOT extend ctx_silent's idle timer.
        let keepalive_task = {
            let gateway = gateway.clone();
            let ctx_active = ctx_active.clone();
            let subs_active = subs_active.clone();
            let auth = auth.clone();
            tokio::spawn(async move {
                let mut attachments = RelayAttachmentTasks::default();
                let mut nonce = 1_u64;
                loop {
                    let _ = gateway
                        .relay_process_json(
                            &ctx_active,
                            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(
                                RemotePing {
                                    nonce,
                                    sent_at_ms: unix_timestamp_ms(),
                                },
                            )),
                            &subs_active,
                            Some(&auth),
                            None,
                            &mut attachments,
                        )
                        .await;
                    nonce = nonce.saturating_add(1);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
            })
        };

        let silent_closed = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(frame) = rx_silent.recv().await {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)),
                    ..
                } = frame
                {
                    return Some(reason);
                }
            }
            None
        })
        .await
        .unwrap();
        assert!(
            silent_closed.is_some(),
            "silent Relay session must still hit idle timeout even while a sibling session is active"
        );

        let evicted = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if gateway.status().active_connections == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        keepalive_task.abort();
        assert!(
            evicted.is_ok(),
            "only the silent Relay session should be evicted while the active session remains (active_connections={})",
            gateway.status().active_connections
        );
    }

    #[tokio::test]
    async fn connection_registry_routes_device_exec_only_to_a_compute_capable_connection() {
        let registry = ConnectionRegistry::default();
        let device = DeviceId::new();
        let worker_conn = RequestId::new();
        let plain_conn = RequestId::new();
        let (worker_tx, mut worker_rx) = mpsc::channel(4);
        let (plain_tx, mut plain_rx) = mpsc::channel(4);
        let policy = RelayLivePreviewPolicy {
            local_allowed: true,
            server_allowed: true,
        };

        // The compute connection is older and on Relay; the plain one is newer
        // and Direct. Without capability-aware selection the plain one wins.
        registry
            .register_with_outbound(
                worker_conn.clone(),
                device.clone(),
                RemoteDeviceRole::ComputeWorker,
                worker_tx,
                vec![vibex_core::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string()],
                8,
                true,
            )
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        registry
            .register_with_outbound(
                plain_conn.clone(),
                device.clone(),
                RemoteDeviceRole::ComputeWorker,
                plain_tx,
                Vec::new(),
                8,
                false,
            )
            .unwrap();

        let request = RemoteDeviceRpcRequestV2::new(
            vibex_core::REMOTE_DEVICE_RPC_EXEC_STATUS,
            None,
            5_000,
            None,
        );
        let request_id = request.request_id.clone();
        let reg_clone = registry.clone();
        let device_clone = device.clone();
        let rpc_task = tokio::spawn(async move {
            reg_clone
                .call_device_rpc(&device_clone, request, policy)
                .await
        });
        let delivered = tokio::time::timeout(Duration::from_secs(1), worker_rx.recv())
            .await
            .expect("device.exec must route to the connection carrying compute_exec.v1")
            .unwrap();
        assert!(matches!(delivered, OutboundFrame::Text(_)));
        assert!(plain_rx.try_recv().is_err());
        registry.complete_device_rpc(
            &device,
            RemoteDeviceRpcResponseV2::success(request_id, Some(serde_json::json!({})), false),
        );
        assert!(rpc_task.await.unwrap().unwrap().response.ok);

        // A phone RPC never routes to a compute worker, on any of its
        // connections, and fails at once instead of waiting for a timeout.
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            registry.call_device_rpc(
                &device,
                RemoteDeviceRpcRequestV2::new("device.phone.status", None, 5_000, None),
                policy,
            ),
        )
        .await
        .expect("a phone RPC to a worker must not wait for its timeout")
        .unwrap_err();
        assert_eq!(error.code, "remote_device_capability_unavailable");
        assert!(worker_rx.try_recv().is_err());
        assert!(plain_rx.try_recv().is_err());

        // Without any compute connection the call fails at once instead of
        // reaching a device that cannot answer it.
        registry.unregister(&worker_conn);
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            registry.call_device_rpc(
                &device,
                RemoteDeviceRpcRequestV2::new(
                    vibex_core::REMOTE_DEVICE_RPC_EXEC_STATUS,
                    None,
                    5_000,
                    None,
                ),
                policy,
            ),
        )
        .await
        .expect("an unroutable exec RPC must not wait for its timeout")
        .unwrap_err();
        assert_eq!(error.code, "remote_device_capability_unavailable");
        assert!(plain_rx.try_recv().is_err());

        registry.unregister(&plain_conn);
        let error = registry
            .call_device_rpc(
                &device,
                RemoteDeviceRpcRequestV2::new(
                    vibex_core::REMOTE_DEVICE_RPC_EXEC_STATUS,
                    None,
                    5_000,
                    None,
                ),
                policy,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "remote_device_offline");
    }

    #[tokio::test]
    async fn connection_registry_routes_by_the_role_a_connection_was_paired_with() {
        let registry = ConnectionRegistry::default();
        let phone = DeviceId::new();
        let phone_conn = RequestId::new();
        let (phone_tx, mut phone_rx) = mpsc::channel(4);
        let policy = RelayLivePreviewPolicy {
            local_allowed: true,
            server_allowed: true,
        };
        // Even a client connection that somehow carries the compute capability
        // is never handed a device.exec call.
        registry
            .register_with_outbound(
                phone_conn.clone(),
                phone.clone(),
                RemoteDeviceRole::Client,
                phone_tx,
                vec![
                    REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string(),
                    vibex_core::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
                ],
                8,
                false,
            )
            .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            registry.call_device_rpc(
                &phone,
                RemoteDeviceRpcRequestV2::new(
                    vibex_core::REMOTE_DEVICE_RPC_EXEC_STATUS,
                    None,
                    5_000,
                    None,
                ),
                policy,
            ),
        )
        .await
        .expect("an exec RPC to a client must not wait for its timeout")
        .unwrap_err();
        assert_eq!(error.code, "remote_device_capability_unavailable");
        assert!(phone_rx.try_recv().is_err());

        // Phone RPCs still reach the client.
        let request = RemoteDeviceRpcRequestV2::new("device.phone.status", None, 5_000, None);
        let request_id = request.request_id.clone();
        let reg_clone = registry.clone();
        let phone_clone = phone.clone();
        let rpc_task = tokio::spawn(async move {
            reg_clone
                .call_device_rpc(&phone_clone, request, policy)
                .await
        });
        tokio::time::timeout(Duration::from_secs(1), phone_rx.recv())
            .await
            .expect("phone RPCs route to the client")
            .unwrap();
        registry.complete_device_rpc(
            &phone,
            RemoteDeviceRpcResponseV2::success(request_id, None, false),
        );
        rpc_task.await.unwrap().unwrap();
    }

    #[test]
    fn connection_registry_ignores_phone_events_for_a_compute_worker() {
        let registry = ConnectionRegistry::default();
        let worker = DeviceId::new();
        let (worker_tx, _worker_rx) = mpsc::channel(4);
        registry
            .register_with_outbound(
                RequestId::new(),
                worker.clone(),
                RemoteDeviceRole::ComputeWorker,
                worker_tx,
                vec![vibex_core::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string()],
                8,
                false,
            )
            .unwrap();
        let mut events = registry.device_events.subscribe();
        registry.record_device_event(
            &worker,
            RemoteDeviceEventV2::new(
                "phone.readiness_changed",
                Some(serde_json::json!({ "ready": true })),
            ),
        );
        assert!(
            !registry.device_has_capability(&worker, REMOTE_CAPABILITY_ANDROID_VSCREEN_V1),
            "a worker cannot grant itself the phone capability"
        );
        assert!(
            events.try_recv().is_err(),
            "a worker's phone event is not forwarded to the runtime"
        );
    }

    #[tokio::test]
    async fn connection_registry_prefers_newest_live_connection_and_fails_rpc_on_its_disconnect() {
        let registry = ConnectionRegistry::default();
        let phone = DeviceId::new();
        let old_conn = RequestId::new();
        let new_conn = RequestId::new();
        let closed_conn = RequestId::new();

        let (old_tx, mut old_rx) = mpsc::channel(4);
        let (new_tx, mut new_rx) = mpsc::channel(4);
        let (closed_tx, closed_rx) = mpsc::channel(4);
        drop(closed_rx);

        registry
            .register_with_outbound(
                old_conn.clone(),
                phone.clone(),
                RemoteDeviceRole::Client,
                old_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                true,
            )
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        registry
            .register_with_outbound(
                new_conn.clone(),
                phone.clone(),
                RemoteDeviceRole::Client,
                new_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                true,
            )
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        registry
            .register_with_outbound(
                closed_conn,
                phone.clone(),
                RemoteDeviceRole::Client,
                closed_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                true,
            )
            .unwrap();

        let req = RemoteDeviceRpcRequestV2::new("device.phone.status", None, 5_000, None);
        let reg_clone = registry.clone();
        let phone_clone = phone.clone();
        let rpc_task = tokio::spawn(async move {
            reg_clone
                .call_device_rpc(
                    &phone_clone,
                    req,
                    RelayLivePreviewPolicy {
                        local_allowed: true,
                        server_allowed: true,
                    },
                )
                .await
        });

        let delivered = tokio::time::timeout(Duration::from_secs(1), new_rx.recv())
            .await
            .expect("RPC must route to the newest live Relay connection")
            .unwrap();
        assert!(matches!(delivered, OutboundFrame::Text(_)));
        assert!(
            old_rx.try_recv().is_err(),
            "older Relay connection must not receive RPC when a newer live one exists"
        );

        // Unregistering the connection carrying the in-flight RPC must fail it
        // immediately even while `old_conn` is still registered for the device.
        registry.unregister(&new_conn);
        let err = tokio::time::timeout(Duration::from_secs(1), rpc_task)
            .await
            .expect("in-flight RPC must fail immediately instead of timing out")
            .unwrap()
            .unwrap_err();
        assert_eq!(err.code, "remote_device_disconnected");
    }

    #[tokio::test]
    async fn relay_rpc_executes_asynchronously_without_blocking_device_rpc_and_enforces_slots() {
        struct GatedComposerSource {
            entered: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }

        #[async_trait::async_trait]
        impl crate::RemoteAgentCommandDiscoverySource for GatedComposerSource {
            async fn discover_commands(
                &self,
                _request: vibex_core::AgentCommandDiscoverRequest,
            ) -> VibexResult<vibex_core::AgentCommandDiscovery> {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(vibex_core::AgentCommandDiscovery {
                    response: vibex_core::AgentCommandDiscoverResponse {
                        entries: Vec::new(),
                        diagnostics: Vec::new(),
                    },
                    slash_commands: true,
                    skills: false,
                    quick_phrases: Vec::new(),
                    delegation_entries: Vec::new(),
                    session_entries: Vec::new(),
                })
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("gateway.db");
        let mut connection = open_migrated_database(&db_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        drop(connection);

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let source = Arc::new(GatedComposerSource {
            entered: entered.clone(),
            release: release.clone(),
        });
        let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());

        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config.service.enabled = true;
        config.max_in_flight_rpcs_per_connection = 1;
        let dispatcher = RemoteDispatcher::with_agent_manager(config.service.clone(), manager)
            .with_composer_command_source(source);
        let gateway = RemoteGateway::new(
            config,
            dispatcher,
            &db_path,
            directory.path().join("identity.json"),
        );

        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&device_identity).as_bytes());
        let auth = pair_test_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(device_public_b64.clone()),
        );

        let subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let ctx = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let (outbound_tx, mut outbound_rx, _event_tasks) =
            gateway.relay_outbound(&ctx, subs.clone()).unwrap();

        let mut attachments = RelayAttachmentTasks::default();
        let hello = signed_relay_hello(
            &gateway,
            &ctx,
            &auth,
            &device_identity,
            vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
        );
        gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)),
                &subs,
                None,
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();

        let make_discover_rpc = |request_id: RequestId| {
            let mut request = RemoteRpcRequestV2::new(
                RemoteOperationKind::AgentSession,
                Some(
                    serde_json::to_value(vibex_core::RemoteAgentRequest::DiscoverCommands(
                        vibex_core::RemoteAgentDiscoverCommandsRequest {
                            auth: auth.clone(),
                            request: vibex_core::AgentCommandDiscoverRequest {
                                agent_id: None,
                                provider_profile_id: None,
                                session_id: None,
                                workspace_id: None,
                                trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                                query: Some("/".to_string()),
                                limit: Some(5),
                            },
                        },
                    ))
                    .unwrap(),
                ),
            );
            request.request_id = request_id;
            RemoteJsonMessageV2::RpcRequest(request)
        };

        // 1. Long-running Relay RPC must return immediately from relay_process_json
        //    so the Relay peer loop is never blocked.
        let first_id = RequestId::new();
        let immediate = tokio::time::timeout(
            Duration::from_millis(500),
            gateway.relay_process_json(
                &ctx,
                make_discover_rpc(first_id.clone()),
                &subs,
                Some(&auth),
                Some(&outbound_tx),
                &mut attachments,
            ),
        )
        .await
        .expect("Relay RpcRequest must dispatch asynchronously instead of blocking")
        .unwrap();
        assert!(
            immediate.is_empty(),
            "async Relay RpcRequest sends its response on session_outbound"
        );
        tokio::time::timeout(Duration::from_secs(1), entered.notified())
            .await
            .expect("spawned Relay RPC should enter handler");

        // 2. While the single concurrency slot is held, a second RPC is rejected
        //    immediately with remote_rpc_concurrency_limit.
        let second_id = RequestId::new();
        let saturated = gateway
            .relay_process_json(
                &ctx,
                make_discover_rpc(second_id.clone()),
                &subs,
                Some(&auth),
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();
        assert_eq!(saturated.len(), 1);
        match &saturated[0] {
            RemoteJsonMessageV2::RpcResponse(resp) => {
                assert_eq!(resp.request_id, second_id);
                assert_eq!(
                    resp.error.as_ref().unwrap().error.code,
                    "remote_rpc_concurrency_limit"
                );
            }
            other => panic!("expected RpcResponse concurrency error, got {other:?}"),
        }

        // 3. While the first RPC is STILL blocked in flight, a reverse DeviceRpc
        //    round-trip on the same Relay session must complete promptly.
        let gateway_for_device_rpc = gateway.clone();
        let phone_id = auth.device_id.clone();
        let device_rpc_task = tokio::spawn(async move {
            gateway_for_device_rpc
                .call_device_rpc(
                    &phone_id,
                    RemoteDeviceRpcRequestV2::new("device.phone.status", None, 2_000, None),
                )
                .await
        });

        let device_req = tokio::time::timeout(Duration::from_secs(1), async {
            while let Some(frame) = outbound_rx.recv().await {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::DeviceRpcRequest(req),
                    ..
                } = frame
                {
                    return req;
                }
            }
            panic!("session_outbound closed before DeviceRpcRequest arrived");
        })
        .await
        .expect("DeviceRpcRequest must be delivered while an RPC is in flight");

        gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::DeviceRpcResponse(RemoteDeviceRpcResponseV2::success(
                    device_req.request_id,
                    Some(serde_json::json!({ "ready": true })),
                    false,
                )),
                &subs,
                Some(&auth),
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();

        let device_outcome = tokio::time::timeout(Duration::from_secs(1), device_rpc_task)
            .await
            .expect("reverse DeviceRpc must finish while outer RPC is blocked")
            .unwrap()
            .unwrap();
        assert_eq!(
            device_outcome.response.result,
            Some(serde_json::json!({ "ready": true }))
        );

        // 4. Release the blocked RPC and confirm its RpcResponse arrives over
        //    session_outbound.
        release.notify_one();
        let first_resp = tokio::time::timeout(Duration::from_secs(1), async {
            while let Some(frame) = outbound_rx.recv().await {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::RpcResponse(resp),
                    ..
                } = frame
                {
                    return resp;
                }
            }
            panic!("session_outbound closed before RpcResponse arrived");
        })
        .await
        .expect("completed async Relay RPC must deliver RpcResponse on session_outbound");
        assert_eq!(first_resp.request_id, first_id);
        assert!(first_resp.error.is_none());

        // 5. Legacy HTTP bridge path (session_outbound = None) stays synchronous
        //    and returns the single RpcResponse directly.
        release.notify_one();
        let bridge_id = RequestId::new();
        let sync_responses = gateway
            .relay_process_json(
                &ctx,
                make_discover_rpc(bridge_id.clone()),
                &subs,
                Some(&auth),
                None,
                &mut attachments,
            )
            .await
            .unwrap();
        assert_eq!(sync_responses.len(), 1);
        match &sync_responses[0] {
            RemoteJsonMessageV2::RpcResponse(resp) => {
                assert_eq!(resp.request_id, bridge_id);
                assert!(resp.error.is_none());
            }
            other => panic!("expected synchronous RpcResponse, got {other:?}"),
        }

        // 6. With a bulk outbound set (the desktop's paced Relay writer), a
        //    background RPC answers there, and an interactive one still
        //    answers on the session outbound, which is never throttled.
        let (bulk_tx, mut bulk_rx) = mpsc::channel(4);
        attachments.set_bulk_outbound(bulk_tx);
        release.notify_one();
        let background_id = RequestId::new();
        assert!(
            gateway
                .relay_process_json(
                    &ctx,
                    make_discover_rpc(background_id.clone()),
                    &subs,
                    Some(&auth),
                    Some(&outbound_tx),
                    &mut attachments,
                )
                .await
                .unwrap()
                .is_empty()
        );
        let background = tokio::time::timeout(Duration::from_secs(1), bulk_rx.recv())
            .await
            .expect("a background RPC answers on the bulk outbound")
            .unwrap();
        assert!(matches!(
            background,
            RelayRemoteOutbound::Json { message: RemoteJsonMessageV2::RpcResponse(ref resp), .. }
                if resp.request_id == background_id
        ));
        release.notify_one();
        let interactive_id = RequestId::new();
        let mut interactive = make_discover_rpc(interactive_id.clone());
        if let RemoteJsonMessageV2::RpcRequest(request) = &mut interactive {
            request.timeout_class = vibex_core::RemoteTimeoutClass::Interactive;
        }
        gateway
            .relay_process_json(
                &ctx,
                interactive,
                &subs,
                Some(&auth),
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();
        let interactive_resp = tokio::time::timeout(Duration::from_secs(1), async {
            while let Some(frame) = outbound_rx.recv().await {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::RpcResponse(resp),
                    ..
                } = frame
                {
                    return resp;
                }
            }
            panic!("session_outbound closed before the interactive RpcResponse arrived");
        })
        .await
        .expect("an interactive RPC answers on the session outbound");
        assert_eq!(interactive_resp.request_id, interactive_id);
        assert!(bulk_rx.try_recv().is_err());
    }

    /// A command-discovery source that parks until released and reports when
    /// its future is dropped, so a test can see an RPC being cancelled.
    struct ParkedComposerSource {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        dropped: Arc<tokio::sync::Notify>,
    }

    struct NotifyOnDrop(Arc<tokio::sync::Notify>);

    impl Drop for NotifyOnDrop {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }

    #[async_trait::async_trait]
    impl crate::RemoteAgentCommandDiscoverySource for ParkedComposerSource {
        async fn discover_commands(
            &self,
            _request: vibex_core::AgentCommandDiscoverRequest,
        ) -> VibexResult<vibex_core::AgentCommandDiscovery> {
            let _guard = NotifyOnDrop(self.dropped.clone());
            self.entered.notify_one();
            self.release.notified().await;
            Ok(vibex_core::AgentCommandDiscovery {
                response: vibex_core::AgentCommandDiscoverResponse {
                    entries: Vec::new(),
                    diagnostics: Vec::new(),
                },
                slash_commands: true,
                skills: false,
                quick_phrases: Vec::new(),
                delegation_entries: Vec::new(),
                session_entries: Vec::new(),
            })
        }
    }

    /// A Relay session to a gateway whose RPCs park in `ParkedComposerSource`.
    struct ParkedRelaySession {
        _directory: tempfile::TempDir,
        gateway: RemoteGateway,
        ctx: RelayRemoteHandshakeContext,
        auth: RemoteAuthProof,
        device_identity: StaticSecret,
        subs: Arc<Mutex<GatewaySubscriptions>>,
        outbound_tx: mpsc::Sender<RelayRemoteOutbound>,
        outbound_rx: mpsc::Receiver<RelayRemoteOutbound>,
        _event_tasks: Arc<GatewayEventTasks>,
        attachments: RelayAttachmentTasks,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        dropped: Arc<tokio::sync::Notify>,
    }

    impl ParkedRelaySession {
        async fn open(configure: impl FnOnce(&mut RemoteGatewayConfig)) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let db_path = directory.path().join("gateway.db");
            let mut connection = open_migrated_database(&db_path).unwrap();
            apply_migrations(&mut connection).unwrap();
            drop(connection);

            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let dropped = Arc::new(tokio::sync::Notify::new());
            let source = Arc::new(ParkedComposerSource {
                entered: entered.clone(),
                release: release.clone(),
                dropped: dropped.clone(),
            });
            let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
            let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
            config.service.enabled = true;
            configure(&mut config);
            let dispatcher = RemoteDispatcher::with_agent_manager(config.service.clone(), manager)
                .with_composer_command_source(source);
            let gateway = RemoteGateway::new(
                config,
                dispatcher,
                &db_path,
                directory.path().join("identity.json"),
            );

            let device_identity = StaticSecret::random_from_rng(OsRng);
            let device_public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&device_identity).as_bytes());
            let auth = pair_test_device(
                &db_path,
                RemoteDevicePermissionLevel::FullControl,
                Some(device_public_b64.clone()),
            );
            let subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
            let ctx = gateway
                .relay_handshake_context(
                    &auth.device_id,
                    &device_public_b64,
                    "https://relay.example",
                )
                .unwrap();
            let (outbound_tx, outbound_rx, event_tasks) =
                gateway.relay_outbound(&ctx, subs.clone()).unwrap();
            let mut attachments = RelayAttachmentTasks::default();
            let hello = signed_relay_hello(&gateway, &ctx, &auth, &device_identity, Vec::new());
            gateway
                .relay_process_json(
                    &ctx,
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)),
                    &subs,
                    None,
                    Some(&outbound_tx),
                    &mut attachments,
                )
                .await
                .unwrap();
            Self {
                _directory: directory,
                gateway,
                ctx,
                auth,
                device_identity,
                subs,
                outbound_tx,
                outbound_rx,
                _event_tasks: event_tasks,
                attachments,
                entered,
                release,
                dropped,
            }
        }

        fn parked_read(&self, request_id: RequestId) -> RemoteRpcRequestV2 {
            let mut request = RemoteRpcRequestV2::new(
                RemoteOperationKind::AgentSession,
                Some(
                    serde_json::to_value(vibex_core::RemoteAgentRequest::DiscoverCommands(
                        vibex_core::RemoteAgentDiscoverCommandsRequest {
                            auth: self.auth.clone(),
                            request: vibex_core::AgentCommandDiscoverRequest {
                                agent_id: None,
                                provider_profile_id: None,
                                session_id: None,
                                workspace_id: None,
                                trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                                query: Some("/".to_string()),
                                limit: Some(5),
                            },
                        },
                    ))
                    .unwrap(),
                ),
            );
            request.request_id = request_id;
            request
        }

        /// Sends one parked read and returns what the gateway answered inline.
        async fn send_read(&mut self, request_id: RequestId) -> Vec<RemoteJsonMessageV2> {
            let request = self.parked_read(request_id);
            self.send(request).await
        }

        async fn send(&mut self, request: RemoteRpcRequestV2) -> Vec<RemoteJsonMessageV2> {
            self.gateway
                .relay_process_json(
                    &self.ctx,
                    RemoteJsonMessageV2::RpcRequest(request),
                    &self.subs,
                    Some(&self.auth),
                    Some(&self.outbound_tx),
                    &mut self.attachments,
                )
                .await
                .unwrap()
        }

        async fn next_rpc_response(&mut self) -> RemoteRpcResponseV2 {
            // Longer than the 10 s interactive deadline, which a paused-clock
            // test reaches without waiting.
            tokio::time::timeout(Duration::from_secs(15), async {
                while let Some(frame) = self.outbound_rx.recv().await {
                    if let RelayRemoteOutbound::Json {
                        message: RemoteJsonMessageV2::RpcResponse(response),
                        ..
                    } = frame
                    {
                        return response;
                    }
                }
                panic!("session outbound closed before an RpcResponse arrived");
            })
            .await
            .expect("an RpcResponse must arrive")
        }

        fn available_slots(&self) -> usize {
            self.attachments.rpcs.as_ref().map_or(0, |rpcs| {
                rpcs.slots.available_permits() + rpcs.reserved.available_permits()
            })
        }
    }

    fn assert_spawned(answered: &[RemoteJsonMessageV2]) {
        assert!(
            answered.is_empty(),
            "the RPC must be admitted and run asynchronously, got {answered:?}"
        );
    }

    /// The timeout class bounds the whole RPC, not just the dispatcher call:
    /// at the deadline the client is answered, the read is cancelled and the
    /// slot is free for the next request.
    #[tokio::test(start_paused = true)]
    async fn rpc_timeout_answers_cancels_the_read_and_frees_its_slot() {
        let mut session = ParkedRelaySession::open(|config| {
            config.max_in_flight_rpcs_per_connection = 1;
        })
        .await;

        let parked_id = RequestId::new();
        let mut request = session.parked_read(parked_id.clone());
        request.timeout_class = RemoteTimeoutClass::Interactive;
        assert_spawned(&session.send(request).await);
        tokio::time::timeout(Duration::from_secs(2), session.entered.notified())
            .await
            .expect("the read must reach its handler");
        assert_eq!(session.available_slots(), 0);

        let answered = session.next_rpc_response().await;
        assert_eq!(answered.request_id, parked_id);
        assert_eq!(
            answered.error.as_ref().unwrap().error.code,
            "remote_rpc_timeout"
        );
        tokio::time::timeout(Duration::from_secs(2), session.dropped.notified())
            .await
            .expect("the deadline must cancel the parked read");
        assert_eq!(session.available_slots(), 1);

        // The freed slot admits the next RPC instead of refusing it.
        assert_spawned(&session.send_read(RequestId::new()).await);
        tokio::time::timeout(Duration::from_secs(2), session.entered.notified())
            .await
            .expect("the next read must run after the deadline freed the slot");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ending_a_relay_session_aborts_its_in_flight_rpcs() {
        let mut session = ParkedRelaySession::open(|config| {
            config.max_in_flight_rpcs_per_connection = 2;
        })
        .await;
        assert_spawned(&session.send_read(RequestId::new()).await);
        tokio::time::timeout(Duration::from_secs(2), session.entered.notified())
            .await
            .expect("the read must reach its handler");

        // The desktop drops a session's attachment tasks when the session ends.
        drop(std::mem::take(&mut session.attachments));
        tokio::time::timeout(Duration::from_secs(2), session.dropped.notified())
            .await
            .expect("ending the session must cancel its in-flight read");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn finished_rpc_frees_its_slot_while_the_outbound_queue_is_full() {
        let mut session = ParkedRelaySession::open(|config| {
            config.max_in_flight_rpcs_per_connection = 1;
            config.outbound_queue_capacity = 1;
        })
        .await;
        // Fill the session's outbound queue so the response cannot be queued.
        while session
            .outbound_tx
            .try_send(RelayRemoteOutbound::Binary(Vec::new()))
            .is_ok()
        {}

        session.release.notify_one();
        assert_spawned(&session.send_read(RequestId::new()).await);
        tokio::time::timeout(Duration::from_secs(2), async {
            while session.available_slots() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a finished RPC must release its slot before its response is queued");
        assert!(
            session.outbound_tx.capacity() == 0,
            "the queue is still full, so the response is still waiting"
        );
        assert_spawned(&session.send_read(RequestId::new()).await);
    }

    /// A peer that stops reading cannot make the connection hold an unbounded
    /// number of finished responses: once `PENDING_RPCS_PER_SLOT` times the
    /// slot count are waiting, new RPCs are refused even though execution
    /// slots are free, and admission resumes as soon as the peer reads again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_reader_bounds_pending_responses_and_refuses_new_rpcs() {
        let mut session = ParkedRelaySession::open(|config| {
            config.max_in_flight_rpcs_per_connection = 1;
            config.outbound_queue_capacity = 1;
        })
        .await;
        // The peer stops reading: the outbound queue is full from here on.
        while session
            .outbound_tx
            .try_send(RelayRemoteOutbound::Binary(Vec::new()))
            .is_ok()
        {}

        let budget = PENDING_RPCS_PER_SLOT;
        for _ in 0..budget {
            session.release.notify_one();
            assert_spawned(&session.send_read(RequestId::new()).await);
            // Wait until the read has finished and its slot is free again, so
            // its response is now parked behind the full queue.
            tokio::time::timeout(Duration::from_secs(2), async {
                while session.available_slots() == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("a finished RPC must release its execution slot");
        }
        let rpcs = session.attachments.rpcs.as_ref().unwrap();
        assert_eq!(rpcs.in_flight(), budget, "every parked response is a task");
        assert_eq!(rpcs.pending.available_permits(), 0);

        // An execution slot is free, yet the next RPC is refused inline
        // instead of becoming one more parked response.
        assert_eq!(session.available_slots(), 1);
        let refused = session.send_read(RequestId::new()).await;
        let [RemoteJsonMessageV2::RpcResponse(refused)] = refused.as_slice() else {
            panic!("a stalled connection must refuse inline, got {refused:?}");
        };
        assert_eq!(
            refused.error.as_ref().unwrap().error.code,
            "remote_rpc_concurrency_limit"
        );
        assert_eq!(
            session.attachments.rpcs.as_ref().unwrap().in_flight(),
            budget,
            "a refused RPC must not add a task"
        );

        // The peer reads again: the parked responses drain and the budget
        // comes back, so the next RPC is admitted.
        for _ in 0..budget {
            session.next_rpc_response().await;
        }
        tokio::time::timeout(Duration::from_secs(2), async {
            while session
                .attachments
                .rpcs
                .as_ref()
                .unwrap()
                .pending
                .available_permits()
                < budget
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("queued responses must return their pending permits");
        assert_spawned(&session.send_read(RequestId::new()).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn closing_a_direct_socket_aborts_its_in_flight_rpcs() {
        let session = ParkedRelaySession::open(|_| {}).await;
        let gateway = session.gateway.clone();
        let address = gateway.start().await.unwrap().unwrap();
        let origin = format!("http://{address}");
        let ticket = issue_test_ticket(&gateway, session.auth.clone()).await;
        let (mut socket, _) =
            tokio_tungstenite::connect_async(ws_request(address, &origin, &ticket.subprotocol))
                .await
                .unwrap();

        let device_public = PublicKey::from(&session.device_identity);
        let client_ephemeral = StaticSecret::random_from_rng(OsRng);
        let identity = gateway.identity().unwrap();
        let mut hello = RemoteHello {
            client_id: "socket-close-client".to_string(),
            client_type: vibex_core::RemoteClientType::Browser,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: session.auth.device_id.clone(),
            device_identity_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(device_public.as_bytes()),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&client_ephemeral).as_bytes()),
            identity_proof: String::new(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: vec!["rpc".to_string()],
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        let transcript = hello_transcript(
            &hello,
            &ticket.proof_challenge,
            identity.server_id(),
            gateway.status().session_epoch,
        )
        .unwrap();
        let server_public =
            decode_x25519_public_key(&identity.public_key_base64(), "test_server_key_invalid")
                .unwrap();
        let shared = session.device_identity.diffie_hellman(&server_public);
        let key = derive_key(
            shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )
        .unwrap();
        hello.identity_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(authentication_tag(&key, &transcript).unwrap());
        socket
            .send(ClientMessage::Text(
                serde_json::to_string(&RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Hello(hello),
                ))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        assert!(matches!(
            next_json_message(&mut socket).await,
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(_))
        ));

        let request = session.parked_read(RequestId::new());
        socket
            .send(ClientMessage::Text(
                serde_json::to_string(&RemoteJsonMessageV2::RpcRequest(request))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), session.entered.notified())
            .await
            .expect("the read must reach its handler");

        drop(socket);
        tokio::time::timeout(Duration::from_secs(2), session.dropped.notified())
            .await
            .expect("closing the socket must cancel its in-flight read");
        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn connection_rpcs_shutdown_aborts_tasks_and_frees_slots() {
        let request = RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None);
        let mut rpcs = ConnectionRpcs::new(1);
        let dropped = Arc::new(tokio::sync::Notify::new());
        let permit = rpcs.acquire(&request).unwrap();
        let guard = NotifyOnDrop(dropped.clone());
        rpcs.spawn(async move {
            let _permit = permit;
            let _guard = guard;
            std::future::pending::<()>().await;
        });
        assert_eq!(rpcs.in_flight(), 1);
        assert_eq!(
            rpcs.acquire(&request)
                .unwrap_err()
                .error
                .unwrap()
                .error
                .code,
            "remote_rpc_concurrency_limit"
        );

        // What `run_v2_socket` does once the socket has closed.
        rpcs.shutdown().await;
        tokio::time::timeout(Duration::from_secs(1), dropped.notified())
            .await
            .expect("shutdown must abort the in-flight task");
        assert_eq!(rpcs.in_flight(), 0);
        assert!(rpcs.acquire(&request).is_ok());
    }

    /// The Project Port RPCs are advertised, and classified like every other
    /// workbench request.
    #[test]
    fn project_port_rpcs_are_advertised_classified_and_idempotent() {
        use vibex_core::project_port::{
            ProjectPortChunkRequest, ProjectPortExportStartRequest, ProjectPortTransferRequest,
            REMOTE_CAPABILITY_PROJECT_PORT_V1,
        };
        use vibex_core::remote::{
            RemoteProjectPortChunkRequest, RemoteProjectPortExportStartRequest,
            RemoteProjectPortTransferRequest,
        };
        assert!(gateway_capabilities().contains(&REMOTE_CAPABILITY_PROJECT_PORT_V1.to_string()));
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "token".to_string(),
        };
        let transfer = ProjectPortTransferRequest {
            transfer_id: "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string(),
        };
        let rpc = |payload: vibex_core::RemoteWorkbenchRequest| {
            let kind = serde_json::to_value(&payload).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_string();
            (
                kind,
                RemoteRpcRequestV2::new(
                    RemoteOperationKind::WorkspaceFile,
                    Some(serde_json::to_value(payload).unwrap()),
                ),
            )
        };
        let (start_kind, start) = rpc(vibex_core::RemoteWorkbenchRequest::ProjectPortExportStart(
            RemoteProjectPortExportStartRequest {
                auth: auth.clone(),
                request: ProjectPortExportStartRequest {
                    project_id: vibex_core::ProjectId::new(),
                    selection: Default::default(),
                },
            },
        ));
        let (release_kind, release) = rpc(vibex_core::RemoteWorkbenchRequest::ProjectPortRelease(
            RemoteProjectPortTransferRequest {
                auth: auth.clone(),
                request: transfer.clone(),
            },
        ));
        let (status_kind, status) =
            rpc(vibex_core::RemoteWorkbenchRequest::ProjectPortExportStatus(
                RemoteProjectPortTransferRequest {
                    auth: auth.clone(),
                    request: transfer.clone(),
                },
            ));
        let (chunk_kind, chunk) = rpc(
            vibex_core::RemoteWorkbenchRequest::ProjectPortDownloadChunk(
                RemoteProjectPortChunkRequest {
                    auth,
                    request: ProjectPortChunkRequest {
                        transfer_id: transfer.transfer_id,
                        part_id: "manifest".to_string(),
                        chunk_index: 0,
                    },
                },
            ),
        );
        // Starting and releasing change state on the source: never cut short,
        // and a retry needs an idempotency key so it cannot start twice.
        assert!(!rpc_is_cancellable(&start));
        assert!(!rpc_is_cancellable(&release));
        assert!(mutation_requires_idempotency(&start_kind));
        assert!(mutation_requires_idempotency(&release_kind));
        // Status and chunk reads are reads.
        assert!(rpc_is_cancellable(&status));
        assert!(rpc_is_cancellable(&chunk));
        assert!(!mutation_requires_idempotency(&status_kind));
        assert!(!mutation_requires_idempotency(&chunk_kind));
        assert!(!status.is_priority() && !chunk.is_priority() && !start.is_priority());
    }

    /// Only an operation the server classifies as read-only is cancelled. A
    /// client that leaves out the mutation contract cannot make a mutating
    /// operation cancellable, and a contract makes even a read run to the end.
    #[test]
    fn rpc_cancellability_comes_from_the_operation_not_the_mutation_contract() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "token".to_string(),
        };
        let rpc = |operation, payload: serde_json::Value| {
            let request = RemoteRpcRequestV2::new(operation, Some(payload));
            assert!(request.mutation.is_none());
            request
        };
        let agent = |payload: vibex_core::RemoteAgentRequest| {
            rpc(
                RemoteOperationKind::AgentSession,
                serde_json::to_value(payload).unwrap(),
            )
        };
        let provider = |payload: vibex_core::RemoteProviderRequest| {
            rpc(
                RemoteOperationKind::ProviderSettings,
                serde_json::to_value(payload).unwrap(),
            )
        };

        // Mutations sent without a contract, as an older client might.
        let delete_session = agent(vibex_core::RemoteAgentRequest::DeleteSession(
            vibex_core::RemoteAgentSessionActionRequest {
                auth: auth.clone(),
                session_id: VibexSessionId::new(),
            },
        ));
        assert!(!rpc_is_cancellable(&delete_session));
        // Not in `RemoteProviderRequest::is_mutation`, yet it deletes a prompt.
        let delete_prompt = provider(vibex_core::RemoteProviderRequest::PromptDelete(
            vibex_core::RemoteProviderPromptDeleteRequest {
                auth: auth.clone(),
                request: vibex_core::PromptDeleteRequest {
                    prompt_id: vibex_core::PromptId::new(),
                },
            },
        ));
        assert!(!rpc_is_cancellable(&delete_prompt));

        // Reads are cancellable.
        let sidebar = agent(vibex_core::RemoteAgentRequest::GetSidebarOrganization(
            vibex_core::RemoteSidebarOrganizationRequest { auth: auth.clone() },
        ));
        assert!(rpc_is_cancellable(&sidebar));
        let prompts = provider(vibex_core::RemoteProviderRequest::PromptList(
            vibex_core::RemoteProviderPromptListRequest { auth: auth.clone() },
        ));
        assert!(rpc_is_cancellable(&prompts));

        // A contract only makes it stricter.
        let mut contracted = sidebar.clone();
        contracted.mutation = Some(RemoteMutationContract {
            idempotency_key: "sidebar-read".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        assert!(!rpc_is_cancellable(&contracted));

        // Anything the server cannot classify runs to the end.
        let undecodable = rpc(
            RemoteOperationKind::AgentSession,
            serde_json::json!({ "type": "not_an_operation", "data": {} }),
        );
        assert!(!rpc_is_cancellable(&undecodable));
        let mut missing = sidebar;
        missing.payload = None;
        assert!(!rpc_is_cancellable(&missing));
        let mut unknown = prompts;
        unknown.operation = "not_an_operation".to_string();
        assert!(!rpc_is_cancellable(&unknown));
    }

    /// Only answers to read-only requests outside device management may be
    /// deflated: every answer that carries a secret is excluded.
    #[test]
    fn only_read_only_answers_without_secrets_are_compressible() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "token".to_string(),
        };
        let rpc = |operation, payload: serde_json::Value| {
            RemoteRpcRequestV2::new(operation, Some(payload))
        };
        let agent = |payload: vibex_core::RemoteAgentRequest| {
            rpc(
                RemoteOperationKind::AgentSession,
                serde_json::to_value(payload).unwrap(),
            )
        };
        let provider = |payload: vibex_core::RemoteProviderRequest| {
            rpc(
                RemoteOperationKind::ProviderSettings,
                serde_json::to_value(payload).unwrap(),
            )
        };
        let device = |payload: RemoteDeviceRequest| {
            rpc(
                RemoteOperationKind::DeviceManagement,
                serde_json::to_value(payload).unwrap(),
            )
        };

        // Catalogue, timeline, and read-only Bot/Forge queries: the bulk of the bytes.
        let sidebar = agent(vibex_core::RemoteAgentRequest::GetSidebarOrganization(
            vibex_core::RemoteSidebarOrganizationRequest { auth: auth.clone() },
        ));
        assert!(rpc_response_compressible(&sidebar));
        let bot_statuses = agent(vibex_core::RemoteAgentRequest::BotRpc(
            vibex_core::RemoteBotRpcRequest {
                auth: auth.clone(),
                request: vibex_core::RemoteBotAction::ListBotStatuses,
            },
        ));
        assert!(rpc_is_cancellable(&bot_statuses));
        assert!(rpc_response_compressible(&bot_statuses));
        let bot_peers = agent(vibex_core::RemoteAgentRequest::BotRpc(
            vibex_core::RemoteBotRpcRequest {
                auth: auth.clone(),
                request: vibex_core::RemoteBotAction::ListPeerInstances,
            },
        ));
        assert!(!rpc_is_cancellable(&bot_peers));
        assert!(!rpc_response_compressible(&bot_peers));
        let forge_read = agent(vibex_core::RemoteAgentRequest::ForgeRpc(
            vibex_core::RemoteForgeRpcRequest {
                auth: auth.clone(),
                request: vibex_core::RemoteForgeAction::ListPendingCleanupOffers,
            },
        ));
        assert!(rpc_is_cancellable(&forge_read));
        assert!(rpc_response_compressible(&forge_read));
        let prompts = provider(vibex_core::RemoteProviderRequest::PromptList(
            vibex_core::RemoteProviderPromptListRequest { auth: auth.clone() },
        ));
        assert!(rpc_response_compressible(&prompts));

        // Answers that carry a secret.
        let credential = provider(
            vibex_core::RemoteProviderRequest::GetProviderCredentialSecret(
                vibex_core::RemoteProviderCredentialSecretGetRequest {
                    auth: auth.clone(),
                    request: vibex_core::ModelProviderCredentialSecretRequest {
                        model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
                        credential_id: RequestId::new(),
                    },
                },
            ),
        );
        assert!(!rpc_response_compressible(&credential));
        let token = provider(
            vibex_core::RemoteProviderRequest::RevealOperatorTokenSecret(
                vibex_core::RemoteOperatorRevealTokenSecretRequest {
                    auth: auth.clone(),
                    principal_id: vibex_core::OperatorPrincipalId::new(),
                },
            ),
        );
        assert!(!rpc_response_compressible(&token));
        // Device management, read-only or not: pairing offers and codes.
        let lan_status = device(RemoteDeviceRequest::LanPairingStatus(
            vibex_core::RemoteDeviceLanPairingStatusRequest { auth: auth.clone() },
        ));
        assert!(rpc_is_cancellable(&lan_status));
        assert!(!rpc_response_compressible(&lan_status));
        let devices = device(RemoteDeviceRequest::ListDevices(
            vibex_core::RemoteDeviceListRequest { auth: auth.clone() },
        ));
        assert!(!rpc_response_compressible(&devices));

        // Mutations and anything the server cannot classify.
        let delete_session = agent(vibex_core::RemoteAgentRequest::DeleteSession(
            vibex_core::RemoteAgentSessionActionRequest {
                auth,
                session_id: VibexSessionId::new(),
            },
        ));
        assert!(!rpc_response_compressible(&delete_session));
        let mut unknown = sidebar;
        unknown.operation = "not_an_operation".to_string();
        assert!(!rpc_response_compressible(&unknown));
    }

    /// The Direct writer deflates only frames marked compressible, only once
    /// the client negotiated `frame_deflate_v1`, and only when that is
    /// smaller.
    #[test]
    fn direct_frames_deflate_only_when_negotiated_and_smaller() {
        let large = serde_json::to_string(&serde_json::json!({
            "kind": "event",
            "body": { "items": vec!["the same timeline text again"; 64] },
        }))
        .unwrap();
        let Message::Binary(frame) = direct_json_message(large.clone(), true, true) else {
            panic!("a large compressible frame is deflated");
        };
        assert!(frame.len() * 4 < large.len());
        assert_eq!(
            inflate_direct_frame(&frame).as_deref(),
            Some(large.as_str())
        );
        // Not negotiated, or not compressible (a credential may be inside).
        assert!(matches!(
            direct_json_message(large.clone(), true, false),
            Message::Text(_)
        ));
        assert!(matches!(
            direct_json_message(large, false, true),
            Message::Text(_)
        ));
        // Under the threshold.
        let small = "x".repeat(REMOTE_FRAME_DEFLATE_MIN_BYTES - 1);
        assert!(matches!(
            direct_json_message(small, true, true),
            Message::Text(_)
        ));

        // Inflation is bounded by the WebSocket message limit.
        let bomb =
            vibex_relay::deflate_frame(&vec![b' '; REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES + 1], 0)
                .unwrap();
        assert!(bomb.len() * 64 < REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES);
        assert_eq!(inflate_direct_frame(&bomb), None);
        assert_eq!(
            inflate_direct_frame(&[vibex_relay::DEFLATE_FRAME_MAGIC, 0xff]),
            None
        );
    }

    #[test]
    fn frame_deflate_is_a_direct_capability_and_binary_a_relay_one() {
        let frame_deflate = REMOTE_CAPABILITY_FRAME_DEFLATE_V1.to_string();
        let relay_binary = vibex_relay::RELAY_CAPABILITY_BINARY_V1.to_string();
        assert!(direct_gateway_capabilities().contains(&frame_deflate));
        assert!(!direct_gateway_capabilities().contains(&relay_binary));
        assert!(relay_gateway_capabilities().contains(&relay_binary));
        assert!(!relay_gateway_capabilities().contains(&frame_deflate));
    }

    #[test]
    fn p4b_capabilities_are_advertised_on_both_routes() {
        for capabilities in [direct_gateway_capabilities(), relay_gateway_capabilities()] {
            for capability in [
                REMOTE_CAPABILITY_CONNECTION_AUTH_V1,
                REMOTE_CAPABILITY_EVENT_BATCH_V1,
                REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1,
            ] {
                assert!(
                    capabilities.contains(&capability.to_string()),
                    "{capability}"
                );
            }
        }
        let mut subscriptions = GatewaySubscriptions::default();
        assert!(!subscriptions.event_batches() && !subscriptions.chunked_responses());
        subscriptions.apply_hello_capabilities(&[
            REMOTE_CAPABILITY_EVENT_BATCH_V1.to_string(),
            REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1.to_string(),
        ]);
        assert!(subscriptions.event_batches() && subscriptions.chunked_responses());
    }

    fn outbound_event(sequence: u64) -> String {
        serde_json::to_string(&RemoteEventV2 {
            event_id: EventId::new(),
            channel: "agent_session".to_string(),
            generation: 1,
            sequence,
            correlation_id: None,
            payload: Some(serde_json::json!({ "text": "a streamed delta" })),
            emitted_at_ms: 0,
        })
        .unwrap()
    }

    fn batch_sequences(text: &str) -> Vec<u64> {
        match serde_json::from_str::<RemoteJsonMessageV2>(text).unwrap() {
            RemoteJsonMessageV2::Event(event) => vec![event.sequence],
            RemoteJsonMessageV2::EventBatch(batch) => {
                batch.events.iter().map(|event| event.sequence).collect()
            }
            other => panic!("expected events, got {other:?}"),
        }
    }

    /// The Direct writer's batching: what is queued right behind an event
    /// joins it, in order; the first frame that is not an event ends the
    /// batch at once and goes next; the window bounds how long a lone event
    /// waits; the count and byte limits bound a batch.
    #[tokio::test(start_paused = true)]
    async fn direct_event_batches_keep_order_and_never_hold_other_frames() {
        let (sender, mut receiver) = mpsc::channel(256);
        for sequence in 2..=4 {
            sender
                .send(OutboundFrame::Event(outbound_event(sequence)))
                .await
                .unwrap();
        }
        sender
            .send(OutboundFrame::Compressible(
                "{\"control\":true}".to_string(),
            ))
            .await
            .unwrap();
        sender
            .send(OutboundFrame::Event(outbound_event(5)))
            .await
            .unwrap();
        let started = tokio::time::Instant::now();
        let (batch, next) = gather_event_batch(outbound_event(1), &mut receiver).await;
        assert_eq!(
            started.elapsed(),
            Duration::ZERO,
            "a control frame ends the wait"
        );
        assert_eq!(batch_sequences(&batch.into_text()), vec![1, 2, 3, 4]);
        assert!(matches!(next, Some(OutboundFrame::Compressible(_))));
        // The event behind the control frame starts the next batch.
        let Some(OutboundFrame::Event(after)) = receiver.recv().await else {
            panic!("the event after the control frame is still queued");
        };
        assert_eq!(batch_sequences(&event_frame_text(&after)), vec![5]);

        // A lone event waits out the window, then goes as a plain `event`.
        let (_idle_sender, mut idle) = mpsc::channel::<OutboundFrame>(1);
        let started = tokio::time::Instant::now();
        let (batch, next) = gather_event_batch(outbound_event(6), &mut idle).await;
        assert_eq!(
            started.elapsed(),
            Duration::from_millis(REMOTE_EVENT_BATCH_WINDOW_MS)
        );
        assert!(next.is_none());
        let text = batch.into_text();
        assert!(text.starts_with(r#"{"kind":"event","body":"#));
        assert_eq!(batch_sequences(&text), vec![6]);

        // At most `REMOTE_EVENT_BATCH_MAX_EVENTS` events in one batch.
        for sequence in 0..REMOTE_EVENT_BATCH_MAX_EVENTS as u64 + 5 {
            sender
                .send(OutboundFrame::Event(outbound_event(100 + sequence)))
                .await
                .unwrap();
        }
        let Some(OutboundFrame::Event(first)) = receiver.recv().await else {
            panic!("an event");
        };
        let (batch, next) = gather_event_batch(first, &mut receiver).await;
        assert!(next.is_none());
        assert_eq!(
            batch_sequences(&batch.into_text()),
            (100..100 + REMOTE_EVENT_BATCH_MAX_EVENTS as u64).collect::<Vec<_>>()
        );

        // An event that would take a batch past its byte limit is handed back
        // to go first in the next frame.
        let mut batch = EventBatch::new("x".repeat(REMOTE_EVENT_BATCH_MAX_BYTES - 10));
        assert_eq!(batch.push("y".repeat(11)), Err("y".repeat(11)));
        assert!(batch.push("z".repeat(10)).is_ok());
        assert!(batch.is_full());
    }

    /// Over a real socket: a burst of events reaches a client that advertised
    /// `event_batch_v1` in fewer frames, and one without it event by event;
    /// both see the same events in the same order.
    #[tokio::test]
    async fn direct_events_are_batched_only_for_clients_that_negotiate_it() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let address = gateway.start().await.unwrap().unwrap();
        let mut old_client =
            topic_subscriber(&gateway, &database_path, address, Vec::new(), "provider").await;
        let mut new_client = topic_subscriber(
            &gateway,
            &database_path,
            address,
            vec![REMOTE_CAPABILITY_EVENT_BATCH_V1.to_string()],
            "provider",
        )
        .await;
        const EVENTS: usize = 40;
        for _ in 0..EVENTS {
            gateway.publish_provider_invalidation().unwrap();
        }
        /// The sequences of the next `EVENTS` provider events, and how many
        /// frames carried them.
        async fn provider_events<S>(
            socket: &mut tokio_tungstenite::WebSocketStream<S>,
        ) -> (Vec<u64>, usize)
        where
            S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        {
            let mut sequences = Vec::new();
            let mut frames = 0;
            while sequences.len() < EVENTS {
                let events = match next_json_message(socket).await {
                    RemoteJsonMessageV2::Event(event) => vec![event],
                    RemoteJsonMessageV2::EventBatch(batch) => batch.events,
                    _ => continue,
                };
                frames += 1;
                for event in events {
                    assert_eq!(event.channel, "provider");
                    sequences.push(event.sequence);
                }
            }
            (sequences, frames)
        }
        let (old_sequences, old_frames) = provider_events(&mut old_client).await;
        let (new_sequences, new_frames) = provider_events(&mut new_client).await;
        assert_eq!(old_frames, EVENTS, "no batches without event_batch_v1");
        assert!(new_frames < EVENTS, "batched into {new_frames} frames");
        assert_eq!(old_sequences, new_sequences);
        assert!(old_sequences.windows(2).all(|pair| pair[0] < pair[1]));
        gateway.stop().await.unwrap();
    }

    /// A runtime selection that changed outside any client request, such as
    /// an Agent switching its own mode, reaches a client subscribed to the
    /// `runtime` topic as an invalidation it refetches on.
    #[tokio::test]
    async fn a_runtime_invalidation_reaches_runtime_subscribers() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let address = gateway.start().await.unwrap().unwrap();
        let mut client =
            topic_subscriber(&gateway, &database_path, address, Vec::new(), "runtime").await;
        gateway.publish_runtime_invalidation().unwrap();
        let event = loop {
            match next_json_message(&mut client).await {
                RemoteJsonMessageV2::Event(event) => break event,
                RemoteJsonMessageV2::EventBatch(mut batch) => break batch.events.remove(0),
                _ => continue,
            }
        };
        assert_eq!(event.channel, "runtime");
        assert!(event.payload.is_none());
        gateway.stop().await.unwrap();
    }

    fn long_answer(request_id: RequestId, bytes: usize) -> RemoteRpcResponseV2 {
        // Varied text, so the chunks are not trivially compressible.
        let text: String = (0..bytes / 8)
            .map(|index| format!("{:07x}\"", index * 7919))
            .collect();
        RemoteRpcResponseV2 {
            request_id,
            correlation_id: None,
            payload: Some(serde_json::json!({ "changes": text })),
            error: None,
            metadata: RemoteRpcResultMetadata::default(),
            completed_at_ms: 0,
        }
    }

    fn reassemble(chunks: &[RemoteRpcResponseChunkV2]) -> RemoteRpcResponseV2 {
        let mut text = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            assert_eq!(chunk.index as usize, index);
            assert_eq!(chunk.count as usize, chunks.len());
            assert!(chunk.data.len() <= REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES);
            text.push_str(&chunk.data);
        }
        assert_eq!(text.len() as u64, chunks[0].total_bytes);
        match serde_json::from_str(&text).unwrap() {
            RemoteJsonMessageV2::RpcResponse(response) => response,
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    /// A long answer goes in chunks of at most
    /// `REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES`, keeping the answer's
    /// compressibility, only to a client that reassembles them; one past the
    /// reassembly limit becomes an error; a short one always goes whole.
    #[tokio::test]
    async fn long_answers_go_in_chunks_only_to_clients_that_reassemble_them() {
        let request_id = RequestId::new();
        let answer = long_answer(request_id.clone(), 3 * REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES);
        let whole =
            serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(answer.clone())).unwrap();

        for compressible in [true, false] {
            let (sender, mut receiver) = mpsc::channel(64);
            send_rpc_response(&sender, answer.clone(), compressible, true)
                .await
                .unwrap();
            drop(sender);
            let mut chunks = Vec::new();
            while let Some(frame) = receiver.recv().await {
                let text = match frame {
                    OutboundFrame::Compressible(text) if compressible => text,
                    OutboundFrame::Text(text) if !compressible => text,
                    other => panic!("unexpected frame {other:?}"),
                };
                let RemoteJsonMessageV2::RpcResponseChunk(chunk) =
                    serde_json::from_str(&text).unwrap()
                else {
                    panic!("expected a chunk");
                };
                assert_eq!(chunk.request_id, request_id);
                chunks.push(chunk);
            }
            assert_eq!(
                chunks.len(),
                whole.len().div_ceil(REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES)
            );
            assert_eq!(reassemble(&chunks), answer);
        }

        // A client that does not reassemble gets it whole, as before.
        let (sender, mut receiver) = mpsc::channel(4);
        send_rpc_response(&sender, answer.clone(), true, false)
            .await
            .unwrap();
        drop(sender);
        let Some(OutboundFrame::Compressible(text)) = receiver.recv().await else {
            panic!("one whole answer");
        };
        assert_eq!(text, whole);
        assert!(receiver.recv().await.is_none());

        // A short answer is never chunked.
        let short = long_answer(RequestId::new(), 1024);
        let RpcResponseFrames::Whole(_) = rpc_response_frames(short.clone(), true).unwrap() else {
            panic!("a short answer goes whole");
        };
        assert_eq!(rpc_response_messages(short.clone(), true).len(), 1);

        // Past the reassembly limit (small limits stand in for the real ones).
        let RpcResponseFrames::Whole(text) =
            chunk_rpc_response(answer.clone(), 64 * 1024, 1024 * 1024).unwrap()
        else {
            panic!("an answer past the limit is not chunked");
        };
        let RemoteJsonMessageV2::RpcResponse(error) = serde_json::from_str(&text).unwrap() else {
            panic!("an answer");
        };
        assert_eq!(error.request_id, request_id);
        assert_eq!(error.error.unwrap().error.code, "remote_response_too_large");

        // The Relay form: the same chunks, as messages.
        let messages = rpc_response_messages(answer.clone(), true);
        let chunks: Vec<RemoteRpcResponseChunkV2> = messages
            .into_iter()
            .map(|message| match message {
                RemoteJsonMessageV2::RpcResponseChunk(chunk) => chunk,
                other => panic!("expected a chunk, got {other:?}"),
            })
            .collect();
        assert_eq!(reassemble(&chunks), answer);
        assert!(matches!(
            rpc_response_messages(answer, false).as_slice(),
            [RemoteJsonMessageV2::RpcResponse(_)]
        ));
    }

    /// What a Relay session's writer is told it may compress: the same rule
    /// as a Direct socket's.
    #[test]
    fn relay_frames_carry_the_direct_compression_rule() {
        let event = RemoteEventV2 {
            event_id: EventId::new(),
            channel: "provider".to_string(),
            generation: 1,
            sequence: 1,
            correlation_id: None,
            payload: None,
            emitted_at_ms: 0,
        };
        let body = serde_json::to_string(&event).unwrap();
        let frame = relay_outbound_frame(OutboundFrame::Event(body)).unwrap();
        assert!(frame.is_compressible());
        assert!(matches!(
            frame.json_message(),
            Some(RemoteJsonMessageV2::Event(relayed)) if relayed == &event
        ));
        let text = serde_json::to_string(&RemoteJsonMessageV2::Event(event)).unwrap();
        assert!(
            !relay_outbound_frame(OutboundFrame::Text(text.clone()))
                .unwrap()
                .is_compressible()
        );
        assert!(
            relay_outbound_frame(OutboundFrame::Compressible(text))
                .unwrap()
                .is_compressible()
        );
        assert!(relay_outbound_frame(OutboundFrame::Ping(Vec::new())).is_none());
        let close =
            relay_outbound_frame(OutboundFrame::Close(relay_close_reason("a", "b"))).unwrap();
        assert!(close.is_compressible());

        // Control answers compress, except `ServerInfo`; RPC answers that
        // `relay_process_json` returns (refusals, the legacy bridge) do not.
        let pong = RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(RemotePing {
            nonce: 1,
            sent_at_ms: 0,
        }));
        assert!(RelayRemoteOutbound::reply(pong).is_compressible());
        let refusal = RemoteJsonMessageV2::RpcResponse(long_answer(RequestId::new(), 8));
        assert!(!RelayRemoteOutbound::reply(refusal).is_compressible());
        assert!(!RelayRemoteOutbound::json(RemoteJsonMessageV2::Unknown).is_compressible());
    }

    /// A Relay session whose RPCs answer with `diagnostics` of `bytes`, and
    /// whose device advertised `capabilities`.
    struct LongAnswerSource {
        bytes: usize,
    }

    #[async_trait::async_trait]
    impl crate::RemoteAgentCommandDiscoverySource for LongAnswerSource {
        async fn discover_commands(
            &self,
            _request: vibex_core::AgentCommandDiscoverRequest,
        ) -> VibexResult<vibex_core::AgentCommandDiscovery> {
            let diagnostics = (0..self.bytes / 64)
                .map(|index| vibex_core::ProviderBindingMetadata {
                    key: format!("diagnostic-{index}"),
                    value: format!("{:040x}", index * 104_729),
                })
                .collect();
            Ok(vibex_core::AgentCommandDiscovery {
                response: vibex_core::AgentCommandDiscoverResponse {
                    entries: Vec::new(),
                    diagnostics,
                },
                slash_commands: true,
                skills: false,
                quick_phrases: Vec::new(),
                delegation_entries: Vec::new(),
                session_entries: Vec::new(),
            })
        }
    }

    /// Over a Relay session: a request without its own proof is answered
    /// under the session's (`connection_auth_v1`); a long read-only answer
    /// reaches a device that reassembles chunks in compressible chunks; the
    /// answer to a mutation is marked never to be compressed.
    #[tokio::test]
    async fn relay_answers_keep_their_compressibility_and_chunk_when_long() {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("gateway.db");
        let mut connection = open_migrated_database(&db_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        drop(connection);
        let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config.service.enabled = true;
        let dispatcher = RemoteDispatcher::with_agent_manager(config.service.clone(), manager)
            .with_composer_command_source(Arc::new(LongAnswerSource {
                bytes: 3 * REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES,
            }));
        let gateway = RemoteGateway::new(
            config,
            dispatcher,
            &db_path,
            directory.path().join("identity.json"),
        );
        let device_identity = StaticSecret::random_from_rng(OsRng);
        let device_public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&device_identity).as_bytes());
        let auth = pair_test_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(device_public_b64.clone()),
        );
        let subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let ctx = gateway
            .relay_handshake_context(&auth.device_id, &device_public_b64, "https://relay.example")
            .unwrap();
        let (outbound_tx, mut outbound_rx, _event_tasks) =
            gateway.relay_outbound(&ctx, subs.clone()).unwrap();
        let mut attachments = RelayAttachmentTasks::default();
        let hello = signed_relay_hello(
            &gateway,
            &ctx,
            &auth,
            &device_identity,
            vec![REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1.to_string()],
        );
        let answers = gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)),
                &subs,
                None,
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();
        let [RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(info))] =
            answers.as_slice()
        else {
            panic!("expected ServerInfo");
        };
        assert!(
            info.capabilities
                .contains(&REMOTE_CAPABILITY_CONNECTION_AUTH_V1.to_string())
        );

        // A read without its proof, as a `connection_auth_v1` client sends it.
        let mut read = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(vibex_core::RemoteAgentRequest::DiscoverCommands(
                    vibex_core::RemoteAgentDiscoverCommandsRequest {
                        auth: auth.clone(),
                        request: vibex_core::AgentCommandDiscoverRequest {
                            agent_id: None,
                            provider_profile_id: None,
                            session_id: None,
                            workspace_id: None,
                            trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                            query: Some("/".to_string()),
                            limit: Some(5),
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(read.strip_auth());
        let read_id = read.request_id.clone();
        assert!(
            gateway
                .relay_process_json(
                    &ctx,
                    RemoteJsonMessageV2::RpcRequest(read),
                    &subs,
                    Some(&auth),
                    Some(&outbound_tx),
                    &mut attachments,
                )
                .await
                .unwrap()
                .is_empty()
        );
        let chunks = tokio::time::timeout(Duration::from_secs(10), async {
            let mut chunks = Vec::new();
            while let Some(frame) = outbound_rx.recv().await {
                match frame {
                    RelayRemoteOutbound::Json {
                        message: RemoteJsonMessageV2::RpcResponseChunk(chunk),
                        compressible,
                    } => {
                        assert!(compressible, "a read-only answer is compressible");
                        assert_eq!(chunk.request_id, read_id);
                        let last = chunk.index + 1 == chunk.count;
                        chunks.push(chunk);
                        if last {
                            return chunks;
                        }
                    }
                    RelayRemoteOutbound::Json {
                        message: RemoteJsonMessageV2::RpcResponse(response),
                        ..
                    } => panic!("expected chunks, got a whole answer: {:?}", response.error),
                    _ => {}
                }
            }
            panic!("the session closed before the answer arrived");
        })
        .await
        .expect("the chunked answer arrives");
        assert!(chunks.len() >= 3, "{} chunks", chunks.len());
        let answer = reassemble(&chunks);
        assert!(answer.error.is_none(), "{:?}", answer.error);
        let payload = answer.payload.unwrap().to_string();
        assert!(payload.len() > 2 * REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES);
        assert!(payload.contains("diagnostic-1000"));

        // The answer to a mutation is never marked compressible.
        let mut delete = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(vibex_core::RemoteAgentRequest::DeleteSession(
                    vibex_core::RemoteAgentSessionActionRequest {
                        auth: auth.clone(),
                        session_id: VibexSessionId::new(),
                    },
                ))
                .unwrap(),
            ),
        );
        delete.mutation = Some(vibex_core::RemoteMutationContract {
            idempotency_key: "delete-once".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        let delete_id = delete.request_id.clone();
        gateway
            .relay_process_json(
                &ctx,
                RemoteJsonMessageV2::RpcRequest(delete),
                &subs,
                Some(&auth),
                Some(&outbound_tx),
                &mut attachments,
            )
            .await
            .unwrap();
        let compressible = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(frame) = outbound_rx.recv().await {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::RpcResponse(response),
                    compressible,
                } = frame
                    && response.request_id == delete_id
                {
                    return compressible;
                }
            }
            panic!("the session closed before the answer arrived");
        })
        .await
        .unwrap();
        assert!(!compressible);
    }

    #[test]
    fn rpc_timeout_follows_the_timeout_class() {
        assert_eq!(
            rpc_timeout(RemoteTimeoutClass::Interactive),
            Duration::from_secs(10)
        );
        assert_eq!(
            rpc_timeout(RemoteTimeoutClass::Standard),
            Duration::from_secs(30)
        );
        assert_eq!(
            rpc_timeout(RemoteTimeoutClass::LongRunning),
            Duration::from_secs(120)
        );
    }

    #[test]
    fn priority_rpcs_keep_reserved_slots_when_ordinary_reads_fill_the_rest() {
        let rpcs = ConnectionRpcs::new(DEFAULT_MAX_IN_FLIGHT_RPCS_PER_CONNECTION);
        let read = RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None);
        let catalog = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(serde_json::json!({ "type": "list_sessions", "data": {} })),
        );
        let mut interactive = read.clone();
        interactive.timeout_class = RemoteTimeoutClass::Interactive;

        let mut held = Vec::new();
        while let Ok(permit) = rpcs.acquire(&read) {
            held.push(permit);
        }
        assert_eq!(
            held.len(),
            DEFAULT_MAX_IN_FLIGHT_RPCS_PER_CONNECTION - MAX_PRIORITY_RESERVED_RPCS_PER_CONNECTION
        );
        held.push(
            rpcs.acquire(&catalog)
                .expect("catalogue read uses the reserve"),
        );
        held.push(
            rpcs.acquire(&interactive)
                .expect("interactive RPC uses the reserve"),
        );
        while let Ok(permit) = rpcs.acquire(&catalog) {
            held.push(permit);
        }
        assert_eq!(held.len(), DEFAULT_MAX_IN_FLIGHT_RPCS_PER_CONNECTION);
        assert_eq!(
            rpcs.acquire(&interactive)
                .unwrap_err()
                .error
                .unwrap()
                .error
                .code,
            "remote_rpc_concurrency_limit"
        );
        // A tiny limit keeps every slot general.
        assert_eq!(ConnectionRpcs::new(1).reserved.available_permits(), 0);
    }

    fn remote_audits_for_test(db_path: &FsPath) -> Vec<vibex_core::RemoteAuditRecord> {
        let connection = open_migrated_database(db_path).unwrap();
        vibex_db::RemoteAuditRepository::list(
            &connection,
            &vibex_core::RemoteAuditListRequest {
                device_id: None,
                limit: Some(500),
            },
        )
        .unwrap()
    }

    /// Aggregated `ReadDeviceManagement` rows: allowed, and tied to no request.
    fn aggregated_device_reads(db_path: &FsPath) -> Vec<vibex_core::RemoteAuditRecord> {
        remote_audits_for_test(db_path)
            .into_iter()
            .filter(|row| {
                row.action == vibex_core::RemoteAuditAction::PermissionAllowed
                    && row.request_id.is_none()
                    && row.target_id.as_deref() == Some("ReadDeviceManagement")
            })
            .collect()
    }

    /// Waits for a connection that is closing to write its read counts.
    async fn wait_for_device_reads(db_path: &FsPath, expected: u32) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let total = aggregated_device_reads(db_path)
                .iter()
                .map(|row| row.event_count)
                .sum::<u32>();
            if total == expected {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected {expected} aggregated reads, found {total}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn list_devices_rpc(auth: &RemoteAuthProof) -> RemoteRpcRequestV2 {
        RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::ListDevices(RemoteDeviceListRequest {
                    auth: auth.clone(),
                }))
                .unwrap(),
            ),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connection_rpcs_audit_reads_in_aggregate_and_mutations_per_call() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("connection-audit.db");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            &db_path,
            dir.path().join("identity.json"),
        );
        let admin = pair_test_device(&db_path, RemoteDevicePermissionLevel::FullControl, None);
        let target = pair_test_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, None);
        let state = gateway_state_for_test(&gateway);
        let connection_auth = {
            let connection = open_migrated_database(&db_path).unwrap();
            ConnectionAuth::establish(&connection, &db_path, &admin).unwrap()
        };

        const READS: u32 = 20;
        let mut read_ids = Vec::new();
        for _ in 0..READS {
            let request = list_devices_rpc(&admin);
            read_ids.push(request.request_id.clone());
            let response = run_rpc_isolated(
                state.clone(),
                admin.clone(),
                RemoteDeviceRole::Client,
                request,
                Some(connection_auth.clone()),
            )
            .await;
            assert!(response.error.is_none(), "{:?}", response.error);
        }
        // No read wrote a row of its own: no permission decision and no
        // per-request authentication.
        let rows = remote_audits_for_test(&db_path);
        assert!(rows.iter().all(|row| {
            row.request_id
                .as_ref()
                .is_none_or(|request_id| !read_ids.contains(request_id))
        }));
        assert!(
            rows.iter()
                .all(|row| row.action != vibex_core::RemoteAuditAction::DeviceAuthenticated)
        );

        // A mutation on the same connection is audited per call.
        let rename = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::RenameDevice(
                    vibex_core::RemoteDeviceRenameRequest {
                        auth: admin.clone(),
                        request: vibex_core::RemoteRenameDeviceRequest {
                            device_id: target.device_id.clone(),
                            display_name: "Kitchen tablet".to_string(),
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        let rename_id = rename.request_id.clone();
        let response = run_rpc_isolated(
            state.clone(),
            admin.clone(),
            RemoteDeviceRole::Client,
            rename,
            Some(connection_auth.clone()),
        )
        .await;
        assert!(response.error.is_none(), "{:?}", response.error);
        let rows = remote_audits_for_test(&db_path);
        let decision = rows
            .iter()
            .find(|row| row.request_id.as_ref() == Some(&rename_id))
            .expect("the mutation's permission decision is written per call");
        assert_eq!(
            decision.action,
            vibex_core::RemoteAuditAction::PermissionAllowed
        );
        assert_eq!(
            decision.target_id.as_deref(),
            Some("MutateDeviceManagement")
        );
        assert_eq!(decision.event_count, 1);
        assert!(
            rows.iter()
                .any(|row| row.action == vibex_core::RemoteAuditAction::DeviceRenamed)
        );

        // Closing writes the reads: one row per minute, every read counted.
        connection_auth.flush().unwrap();
        let aggregated = aggregated_device_reads(&db_path);
        assert!(
            (1..=2).contains(&aggregated.len()),
            "the reads span at most a minute boundary: {aggregated:?}"
        );
        assert_eq!(
            aggregated.iter().map(|row| row.event_count).sum::<u32>(),
            READS
        );

        // Revoking the device refuses the connection's next RPC before it runs.
        {
            let connection = open_migrated_database(&db_path).unwrap();
            RemoteTrustService::revoke_device(
                &connection,
                RemoteRevokeDeviceRequest {
                    device_id: admin.device_id.clone(),
                    reason: None,
                },
            )
            .unwrap();
        }
        let response = run_rpc_isolated(
            state,
            admin.clone(),
            RemoteDeviceRole::Client,
            list_devices_rpc(&admin),
            Some(connection_auth),
        )
        .await;
        assert_eq!(response.error.unwrap().error.code, "remote_device_revoked");
    }

    /// Opens a Direct socket for `auth` and completes its hello.
    async fn connect_test_socket(
        gateway: &RemoteGateway,
        address: SocketAddr,
        auth: &RemoteAuthProof,
        device_identity: &StaticSecret,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        let origin = format!("http://{address}");
        let ticket = issue_test_ticket(gateway, auth.clone()).await;
        let (mut socket, _) =
            tokio_tungstenite::connect_async(ws_request(address, &origin, &ticket.subprotocol))
                .await
                .unwrap();
        let device_public = PublicKey::from(device_identity);
        let client_ephemeral = StaticSecret::random_from_rng(OsRng);
        let identity = gateway.identity().unwrap();
        let mut hello = RemoteHello {
            client_id: "connection-auth-client".to_string(),
            client_type: vibex_core::RemoteClientType::Browser,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: auth.device_id.clone(),
            device_identity_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(device_public.as_bytes()),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&client_ephemeral).as_bytes()),
            identity_proof: String::new(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: vec!["rpc".to_string()],
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        let transcript = hello_transcript(
            &hello,
            &ticket.proof_challenge,
            identity.server_id(),
            gateway.status().session_epoch,
        )
        .unwrap();
        let server_public =
            decode_x25519_public_key(&identity.public_key_base64(), "test_server_key_invalid")
                .unwrap();
        let shared = device_identity.diffie_hellman(&server_public);
        let key = derive_key(
            shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )
        .unwrap();
        hello.identity_proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(authentication_tag(&key, &transcript).unwrap());
        socket
            .send(ClientMessage::Text(
                serde_json::to_string(&RemoteJsonMessageV2::Control(
                    RemoteControlMessageV2::Hello(hello),
                ))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        assert!(matches!(
            next_json_message(&mut socket).await,
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(_))
        ));
        socket
    }

    async fn send_test_rpc<S>(
        socket: &mut tokio_tungstenite::WebSocketStream<S>,
        request: RemoteRpcRequestV2,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        socket
            .send(ClientMessage::Text(
                serde_json::to_string(&RemoteJsonMessageV2::RpcRequest(request))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
    }

    fn paired_identity(db_path: &FsPath) -> (RemoteAuthProof, StaticSecret) {
        let identity = StaticSecret::random_from_rng(OsRng);
        let auth = pair_test_device(
            db_path,
            RemoteDevicePermissionLevel::FullControl,
            Some(
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .encode(PublicKey::from(&identity).as_bytes()),
            ),
        );
        (auth, identity)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_socket_closes_on_revocation_and_writes_its_reads_on_close() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let (auth, identity) = paired_identity(&database_path);
        let address = gateway.start().await.unwrap().unwrap();
        let mut socket = connect_test_socket(&gateway, address, &auth, &identity).await;

        for _ in 0..3 {
            let request = list_devices_rpc(&auth);
            let request_id = request.request_id.clone();
            send_test_rpc(&mut socket, request).await;
            match next_json_message(&mut socket).await {
                RemoteJsonMessageV2::RpcResponse(response) => {
                    assert_eq!(response.request_id, request_id);
                    assert!(response.error.is_none(), "{:?}", response.error);
                }
                other => panic!("expected an RPC response, got {other:?}"),
            }
        }

        // Revoked through the trust service with no explicit disconnect: the
        // socket's epoch watch closes it without waiting for a request.
        {
            let connection = open_migrated_database(&database_path).unwrap();
            RemoteTrustService::revoke_device(
                &connection,
                RemoteRevokeDeviceRequest {
                    device_id: auth.device_id.clone(),
                    reason: None,
                },
            )
            .unwrap();
        }
        match next_json_message(&mut socket).await {
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) => {
                assert_eq!(reason.code, RemoteCloseCode::DeviceRevoked);
                assert_eq!(reason.retry, RemoteRetryClass::Never);
            }
            other => panic!("expected the socket to close, got {other:?}"),
        }
        // The socket wrote its reads when it closed, not a row per read.
        wait_for_device_reads(&database_path, 3).await;
        gateway.stop().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_rpc_after_an_out_of_process_revocation_is_refused_and_closes_the_socket() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(
            &directory,
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
        );
        let database_path = directory.path().join("gateway.db");
        let (auth, identity) = paired_identity(&database_path);
        let address = gateway.start().await.unwrap().unwrap();
        let mut socket = connect_test_socket(&gateway, address, &auth, &identity).await;

        // Another process revokes the row directly; nothing in this process is
        // told.
        {
            let connection = open_migrated_database(&database_path).unwrap();
            RemoteDeviceRepository::revoke(&connection, &auth.device_id, unix_timestamp_ms())
                .unwrap();
        }
        let request = list_devices_rpc(&auth);
        let request_id = request.request_id.clone();
        send_test_rpc(&mut socket, request).await;
        let mut refused = false;
        let mut closed = false;
        while !(refused && closed) {
            match next_json_message(&mut socket).await {
                RemoteJsonMessageV2::RpcResponse(response) => {
                    assert_eq!(response.request_id, request_id);
                    assert_eq!(response.error.unwrap().error.code, "remote_device_revoked");
                    refused = true;
                }
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) => {
                    assert_eq!(reason.code, RemoteCloseCode::DeviceRevoked);
                    closed = true;
                    // The close may overtake the refused response.
                    if !refused {
                        break;
                    }
                }
                other => panic!("unexpected frame {other:?}"),
            }
        }
        assert!(closed);
        let failures = remote_audits_for_test(&database_path)
            .into_iter()
            .filter(|row| {
                row.action == vibex_core::RemoteAuditAction::DeviceAuthFailed
                    && row.device_id.as_ref() == Some(&auth.device_id)
            })
            .count();
        // Read as soon as the close arrived: the failure is written before the
        // socket is told to close, so it is already there.
        assert!(failures >= 1, "the close overtook its auth-failure audit");
        gateway.stop().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relay_session_audits_reads_in_aggregate_and_writes_them_when_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let gateway = test_gateway(&directory, RemoteGatewayConfig::default());
        let database_path = directory.path().join("gateway.db");
        let (auth, identity) = paired_identity(&database_path);
        let public = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(PublicKey::from(&identity).as_bytes());
        let context = gateway
            .relay_handshake_context(&auth.device_id, &public, "https://relay.example")
            .unwrap();
        let subscriptions = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let (outbound, mut inbound, _tasks) = gateway
            .relay_outbound(&context, subscriptions.clone())
            .unwrap();
        let mut attachments = RelayAttachmentTasks::default();
        let hello = signed_relay_hello(&gateway, &context, &auth, &identity, Vec::new());
        gateway
            .relay_process_json(
                &context,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(hello)),
                &subscriptions,
                None,
                Some(&outbound),
                &mut attachments,
            )
            .await
            .unwrap();

        let mut read_ids = Vec::new();
        for _ in 0..5 {
            let request = list_devices_rpc(&auth);
            read_ids.push(request.request_id.clone());
            gateway
                .relay_process_json(
                    &context,
                    RemoteJsonMessageV2::RpcRequest(request),
                    &subscriptions,
                    Some(&auth),
                    Some(&outbound),
                    &mut attachments,
                )
                .await
                .unwrap();
        }
        let mut answered = 0;
        while answered < read_ids.len() {
            let frame = tokio::time::timeout(Duration::from_secs(5), inbound.recv())
                .await
                .unwrap()
                .unwrap();
            if let RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::RpcResponse(response),
                ..
            } = frame
            {
                assert!(read_ids.contains(&response.request_id));
                assert!(response.error.is_none(), "{:?}", response.error);
                answered += 1;
            }
        }
        assert!(remote_audits_for_test(&database_path).iter().all(|row| {
            row.request_id
                .as_ref()
                .is_none_or(|request_id| !read_ids.contains(request_id))
        }));

        // Dropping the session writes its reads.
        drop(attachments);
        wait_for_device_reads(&database_path, 5).await;
    }

    /// A gateway over a real agent store, one Relay connection with live
    /// pumps, and one root session holding `items` stored timeline rows.
    struct ReplayFixture {
        _directory: tempfile::TempDir,
        gateway: RemoteGateway,
        db_path: PathBuf,
        ctx: RelayRemoteHandshakeContext,
        client: RemoteAuthProof,
        subs: Arc<Mutex<GatewaySubscriptions>>,
        outbound: mpsc::Sender<RelayRemoteOutbound>,
        frames: mpsc::Receiver<RelayRemoteOutbound>,
        _tasks: Arc<GatewayEventTasks>,
        session: VibexSessionId,
    }

    impl ReplayFixture {
        async fn new(items: usize, bytes: usize) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let db_path = directory.path().join("gateway.db");
            let mut connection = open_migrated_database(&db_path).unwrap();
            apply_migrations(&mut connection).unwrap();
            let root = directory.path().join("workspace");
            std::fs::create_dir_all(&root).unwrap();
            let (project, workspace) = vibex_db::WorkspaceRepository::ensure(
                &connection,
                root.to_str().unwrap(),
                vibex_core::WorkspaceMode::CurrentCheckout,
            )
            .unwrap();
            let session = vibex_core::AgentSession {
                id: VibexSessionId::new(),
                title: "replay".to_string(),
                project_id: project.id,
                workspace_id: workspace.id,
                workspace_root: workspace.root_path,
                workspace_mode: workspace.mode,
                agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                state: vibex_core::AgentSessionState::Idle,
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 1,
                updated_at_ms: 1,
                last_message_at_ms: 1,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: vibex_core::SessionTransport::Acp,
                terminal: None,
            };
            vibex_db::SessionRepository::insert(&connection, &session).unwrap();
            for index in 0..items {
                vibex_db::TimelineRepository::append(
                    &mut connection,
                    &session.id,
                    vibex_core::TimelineSource::Agent,
                    vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                        text: format!("{index:04}{}", "x".repeat(bytes)),
                        is_final: true,
                    }),
                    None,
                    None,
                    vibex_core::TimelineRedactionState::None,
                )
                .unwrap();
            }
            drop(connection);
            let manager = Arc::new(vibex_agent::AgentManager::new(&db_path).unwrap());
            let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
            config.service.enabled = true;
            let dispatcher = RemoteDispatcher::with_agent_manager(config.service.clone(), manager);
            let gateway = RemoteGateway::new(
                config,
                dispatcher,
                &db_path,
                directory.path().join("identity.json"),
            );
            let public = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(PublicKey::from(&StaticSecret::random_from_rng(OsRng)).as_bytes());
            let client = pair_test_device(
                &db_path,
                RemoteDevicePermissionLevel::FullControl,
                Some(public.clone()),
            );
            let ctx = gateway
                .relay_handshake_context(&client.device_id, &public, "https://relay.example")
                .unwrap();
            let subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
            let (outbound, frames, tasks) = gateway.relay_outbound(&ctx, subs.clone()).unwrap();
            Self {
                _directory: directory,
                gateway,
                db_path,
                ctx,
                client,
                subs,
                outbound,
                frames,
                _tasks: tasks,
                session: session.id,
            }
        }

        async fn subscribe(
            &mut self,
            cursors: Vec<vibex_core::RemoteStreamCursor>,
            replay: Option<vibex_core::RemoteReplayCursors>,
        ) -> RemoteSubscriptionAcceptedV2 {
            let answer = self
                .gateway
                .relay_process_json(
                    &self.ctx,
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(
                        RemoteSubscribeRequestV2 {
                            subscription_id: "replay".to_string(),
                            topics: vec!["agent_session".to_string(), "sidebar".to_string()],
                            session_ids: None,
                            cursors,
                            replay,
                        },
                    )),
                    &self.subs,
                    Some(&self.client),
                    Some(&self.outbound),
                    &mut RelayAttachmentTasks::default(),
                )
                .await
                .unwrap();
            match answer.as_slice() {
                [RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribed(accepted))] => {
                    accepted.clone()
                }
                // A replaying answer is queued on the session's outbound
                // queue, and nothing of the replay may come before it.
                [] => loop {
                    let frame = tokio::time::timeout(Duration::from_secs(5), self.frames.recv())
                        .await
                        .expect("the subscription answer is queued")
                        .unwrap();
                    match frame {
                        RelayRemoteOutbound::Json {
                            message:
                                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribed(
                                    accepted,
                                )),
                            ..
                        } => break accepted,
                        RelayRemoteOutbound::Json {
                            message: RemoteJsonMessageV2::Event(event),
                            ..
                        } => {
                            assert_ne!(event.channel, "agent_session", "replay before the answer");
                        }
                        _ => {}
                    }
                },
                other => panic!("expected a subscription answer, got {other:?}"),
            }
        }

        fn live_item(&self, sequence: i64, text: &str) -> vibex_core::TimelineItem {
            let payload =
                vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: text.to_string(),
                    is_final: false,
                });
            vibex_core::TimelineItem {
                id: vibex_core::TimelineItemId::new(),
                session_id: self.session.clone(),
                sequence,
                timestamp_ms: 1,
                source: vibex_core::TimelineSource::Agent,
                kind: payload.kind(),
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: vibex_core::TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: Default::default(),
                payload,
            }
        }

        /// The timeline sequences this connection was sent, in order, until
        /// the stream stays quiet.
        async fn replayed(&mut self) -> Vec<i64> {
            let mut sequences = Vec::new();
            while let Ok(Some(frame)) =
                tokio::time::timeout(Duration::from_millis(300), self.frames.recv()).await
            {
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Event(event),
                    ..
                } = frame
                    && event.channel == "agent_session"
                {
                    let live: TimelineLiveEvent =
                        serde_json::from_value(event.payload.unwrap()).unwrap();
                    assert_eq!(live.session_id, self.session);
                    sequences.push(live.sequence);
                }
            }
            sequences
        }

        fn timeline_replay(&self, after_sequence: i64) -> vibex_core::RemoteReplayCursors {
            vibex_core::RemoteReplayCursors {
                timelines: vec![vibex_core::RemoteAgentTimelineCursor {
                    session_id: self.session.clone(),
                    after_sequence,
                }],
                catalog: None,
            }
        }
    }

    fn handoff_cursors(generation: u64) -> Vec<vibex_core::RemoteStreamCursor> {
        ["agent_session", "sidebar"]
            .into_iter()
            .map(|domain| vibex_core::RemoteStreamCursor {
                domain: domain.to_string(),
                generation,
                cursor: 7,
            })
            .collect()
    }

    fn resync_reasons(accepted: &RemoteSubscriptionAcceptedV2) -> Vec<(String, String)> {
        accepted
            .resync_required
            .iter()
            .map(|resync| (resync.domain.clone(), resync.reason.clone()))
            .collect()
    }

    /// A resubscription that says where it stopped gets the items it missed
    /// as live events instead of a resync; one that does not (an older
    /// client) is answered exactly as before.
    #[tokio::test]
    async fn a_resubscription_in_range_is_replayed_instead_of_resynced() {
        let mut fixture = ReplayFixture::new(5, 64).await;
        assert!(gateway_capabilities().contains(&REMOTE_CAPABILITY_EVENT_REPLAY_V1.to_string()));

        // An older client: handoff cursors, no replay.
        let old = fixture.subscribe(handoff_cursors(3), None).await;
        let reasons = resync_reasons(&old);
        assert!(reasons.iter().any(|(domain, _)| domain == "agent_session"));
        assert!(reasons.iter().any(|(domain, _)| domain == "sidebar"));
        assert!(fixture.replayed().await.is_empty());

        // A replaying client in range: no timeline resync, the missed items
        // arrive in order on the live stream.
        let catalog = fixture.gateway.inner.catalog.clone();
        let mut replay = fixture.timeline_replay(2);
        replay.catalog = Some(vibex_core::RemoteCatalogCursor {
            catalog_epoch: catalog.epoch(),
            revision: catalog.revision(),
        });
        let accepted = fixture.subscribe(handoff_cursors(3), Some(replay)).await;
        assert!(accepted.resync_required.is_empty(), "{:?}", accepted);
        assert_eq!(fixture.replayed().await, vec![3, 4, 5]);

        // Nothing missed: nothing sent, nothing resynced.
        let accepted = fixture
            .subscribe(Vec::new(), Some(fixture.timeline_replay(5)))
            .await;
        assert!(accepted.resync_required.is_empty());
        assert!(fixture.replayed().await.is_empty());
        let _ = &fixture.db_path;
    }

    /// A replay that names no timeline keeps the `agent_session` handoff
    /// resync (nothing else would tell the client it missed something), and a
    /// catalogue position behind the current revision keeps the `sidebar` one
    /// (a client whose route changed under it reads the delta on that cue).
    #[tokio::test]
    async fn a_replay_that_names_nothing_keeps_the_handoff_resyncs() {
        let mut fixture = ReplayFixture::new(2, 64).await;
        let catalog = fixture.gateway.inner.catalog.clone();
        let cursor = |revision| vibex_core::RemoteCatalogCursor {
            catalog_epoch: catalog.epoch(),
            revision,
        };
        let current = vibex_core::RemoteReplayCursors {
            timelines: Vec::new(),
            catalog: Some(cursor(catalog.revision())),
        };
        let accepted = fixture.subscribe(handoff_cursors(3), Some(current)).await;
        assert_eq!(
            resync_reasons(&accepted)
                .into_iter()
                .map(|(domain, _)| domain)
                .collect::<Vec<_>>(),
            vec!["agent_session".to_string()],
            "the current catalogue needs no resync; the timeline does"
        );

        let held = catalog.revision();
        fixture.gateway.publish_workspaces_changed().unwrap();
        let behind = vibex_core::RemoteReplayCursors {
            timelines: fixture.timeline_replay(2).timelines,
            catalog: Some(cursor(held)),
        };
        let accepted = fixture.subscribe(handoff_cursors(3), Some(behind)).await;
        let reasons = resync_reasons(&accepted);
        assert_eq!(reasons.len(), 1, "{reasons:?}");
        assert_eq!(reasons[0].0, "sidebar");
        assert_ne!(reasons[0].1, vibex_core::REMOTE_REPLAY_OUT_OF_RANGE);
    }

    /// Live events of a session being replayed wait for the replay: the
    /// client sees the replayed rows, then the held ones newer than (or
    /// replacing) the newest replayed row, never a jump ahead of them.
    #[tokio::test]
    async fn live_events_of_a_replayed_session_wait_for_the_replay() {
        let mut fixture = ReplayFixture::new(5, 64).await;
        let accepted = fixture.subscribe(Vec::new(), None).await;
        assert!(accepted.resync_required.is_empty());
        let manager = fixture
            .gateway
            .inner
            .dispatcher
            .state
            .agent_manager
            .clone()
            .unwrap();
        let pump = {
            let mut subs = fixture.subs.lock().unwrap();
            subs.replay_hold = Some(ReplayHold {
                id: 7,
                sessions: [fixture.session.clone()].into_iter().collect(),
                held: Vec::new(),
                lagged: false,
            });
            subs.timeline_replay.clone().unwrap()
        };
        // Arrive while the replay is read: an older row, the newest row
        // changed in place, and a new row.
        for (sequence, text) in [(3, "old"), (5, "tail, newer"), (6, "new")] {
            manager
                .publish_external_timeline_item(fixture.live_item(sequence, text))
                .unwrap();
        }
        assert!(fixture.replayed().await.is_empty(), "held until released");
        let replayed = (3..=5)
            .map(|sequence| TimelineLiveEvent {
                session_id: fixture.session.clone(),
                sequence,
                item: fixture.live_item(sequence, "replayed"),
            })
            .collect();
        // An earlier replay this hold was joined to ends nothing.
        PendingReplay {
            pump: pump.clone(),
            id: 6,
            events: Vec::new(),
        }
        .release();
        assert!(
            fixture.replayed().await.is_empty(),
            "held until its own batch"
        );
        assert!(fixture.subs.lock().unwrap().replay_hold.is_some());
        PendingReplay {
            pump,
            id: 7,
            events: replayed,
        }
        .release();
        assert_eq!(fixture.replayed().await, vec![3, 4, 5, 5, 6]);
        assert!(fixture.subs.lock().unwrap().replay_hold.is_none());
    }

    /// Of the held rows, only the last version of each goes after the replay,
    /// and a newest replayed row that did not change is not sent again.
    #[tokio::test]
    async fn held_rows_after_a_replay_are_deduplicated() {
        let fixture = ReplayFixture::new(0, 64).await;
        let event = |item: vibex_core::TimelineItem| TimelineLiveEvent {
            session_id: item.session_id.clone(),
            sequence: item.sequence,
            item,
        };
        let tail = fixture.live_item(5, "tail");
        let mut tail_newer = tail.clone();
        tail_newer.payload =
            vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "tail, newer".to_string(),
                is_final: false,
            });
        let batch = vec![event(fixture.live_item(4, "row")), event(tail.clone())];

        // The tail changed after the read, then back: its last version is
        // what the replay already carries.
        let held = vec![
            event(fixture.live_item(3, "old")),
            event(tail_newer.clone()),
            event(tail.clone()),
            event(fixture.live_item(6, "new")),
        ];
        let kept = held_after_replay(&batch, held);
        assert_eq!(
            kept.iter().map(|event| event.sequence).collect::<Vec<_>>(),
            vec![6]
        );

        // The tail changed after the read: only its newest version follows.
        let held = vec![event(tail.clone()), event(tail_newer.clone())];
        let kept = held_after_replay(&batch, held);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].item, tail_newer);

        // A session the replay did not carry keeps all of its rows.
        assert_eq!(held_after_replay(&[], vec![event(tail.clone())]).len(), 1);
    }

    /// A position the server cannot answer whole is resynced, with the
    /// out-of-range reason, in the subscription answer itself.
    #[tokio::test]
    async fn a_resubscription_out_of_range_is_resynced() {
        let mut fixture = ReplayFixture::new(8, 40 * 1024).await;
        let out_of_range = (
            "agent_session".to_string(),
            vibex_core::REMOTE_REPLAY_OUT_OF_RANGE.to_string(),
        );

        // Too large to replay whole: nothing is sent.
        let accepted = fixture
            .subscribe(Vec::new(), Some(fixture.timeline_replay(0)))
            .await;
        assert_eq!(resync_reasons(&accepted), vec![out_of_range.clone()]);
        assert!(fixture.replayed().await.is_empty());

        // Past the stored end (the history was rewritten).
        let accepted = fixture
            .subscribe(Vec::new(), Some(fixture.timeline_replay(40)))
            .await;
        assert_eq!(resync_reasons(&accepted), vec![out_of_range]);

        // A catalogue position from another epoch is resynced too.
        let replay = vibex_core::RemoteReplayCursors {
            timelines: Vec::new(),
            catalog: Some(vibex_core::RemoteCatalogCursor {
                catalog_epoch: fixture.gateway.inner.catalog.epoch().wrapping_add(1),
                revision: 0,
            }),
        };
        let accepted = fixture.subscribe(Vec::new(), Some(replay)).await;
        assert_eq!(
            resync_reasons(&accepted),
            vec![(
                "sidebar".to_string(),
                vibex_core::REMOTE_REPLAY_OUT_OF_RANGE.to_string()
            )]
        );

        // A session outside the subscription's scope is not replayed.
        let accepted = fixture
            .gateway
            .relay_process_json(
                &fixture.ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(
                    RemoteSubscribeRequestV2 {
                        subscription_id: "scoped".to_string(),
                        topics: vec!["agent_session".to_string()],
                        session_ids: Some(Vec::new()),
                        cursors: Vec::new(),
                        replay: Some(fixture.timeline_replay(6)),
                    },
                )),
                &fixture.subs,
                Some(&fixture.client),
                Some(&fixture.outbound),
                &mut RelayAttachmentTasks::default(),
            )
            .await
            .unwrap();
        // The answer went to the session's outbound queue, ahead of anything
        // the (empty) replay could have sent.
        assert!(accepted.is_empty());
        let answer = tokio::time::timeout(Duration::from_secs(5), fixture.frames.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            answer,
            RelayRemoteOutbound::Json { message: RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Subscribed(accepted)
            ), .. } if accepted.resync_required.is_empty()
        ));
        assert!(fixture.replayed().await.is_empty());
    }

    #[tokio::test]
    async fn bot_events_channel_delivers_only_when_bot_events_v1_capability_negotiated() {
        let mut fixture = ReplayFixture::new(0, 0).await;

        // Subscribe to the "bot" topic without advertising bot_events.v1 in hello.
        let answer = fixture
            .gateway
            .relay_process_json(
                &fixture.ctx,
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(
                    RemoteSubscribeRequestV2 {
                        subscription_id: "bot-sub".to_string(),
                        topics: vec!["bot".to_string()],
                        session_ids: None,
                        cursors: Vec::new(),
                        replay: None,
                    },
                )),
                &fixture.subs,
                Some(&fixture.client),
                Some(&fixture.outbound),
                &mut RelayAttachmentTasks::default(),
            )
            .await
            .unwrap();
        assert!(matches!(
            answer.as_slice(),
            [RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Subscribed(accepted)
            )] if accepted.topics.iter().any(|t| t == "bot")
        ));

        let sample_event = vibex_core::BotEvent::NeedsYouUpdated {
            bot_id: vibex_core::BotId::parse("bot_test_1").unwrap(),
            pending_count: 2,
        };
        fixture.gateway.publish_bot_event(&sample_event).unwrap();

        // Without bot_events.v1 capability, no "bot" channel frame should arrive.
        let unexpected =
            tokio::time::timeout(Duration::from_millis(120), fixture.frames.recv()).await;
        assert!(
            unexpected.is_err(),
            "connection without bot_events.v1 must not receive bot events"
        );

        // Now advertise bot_events.v1 and publish again -> event must arrive and decode cleanly.
        fixture
            .subs
            .lock()
            .unwrap()
            .apply_hello_capabilities(&[REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string()]);
        fixture.gateway.publish_bot_event(&sample_event).unwrap();

        let delivered = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let frame = fixture.frames.recv().await.expect("outbound open");
                if let RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Event(event),
                    ..
                } = frame
                    && event.channel == "bot"
                {
                    break event;
                }
            }
        })
        .await
        .expect("bot event should be delivered once bot_events.v1 is negotiated");

        let decoded: vibex_core::BotEvent = serde_json::from_value(
            delivered
                .payload
                .expect("bot event must carry serialized BotEvent payload"),
        )
        .expect("decode BotEvent");
        assert!(matches!(
            decoded,
            vibex_core::BotEvent::NeedsYouUpdated { ref bot_id, pending_count: 2 }
                if bot_id.as_str() == "bot_test_1"
        ));
    }

    #[tokio::test]
    async fn peer_bot_only_enforces_topic_restriction_and_bot_event_tenant_isolation() {
        // 1. Topic gating: PeerBotOnly PeerInstance can subscribe ONLY to "bot".
        assert!(subscription_topic_permitted(
            RemoteDeviceRole::PeerInstance,
            RemoteDevicePermissionLevel::PeerBotOnly,
            "bot",
        ));
        for forbidden in [
            "agent_session",
            "agent_notification",
            "runtime",
            "sidebar",
            "terminal",
            "file",
            "git",
            "provider",
            "scheduled",
            "automation",
            "device",
        ] {
            assert!(
                !subscription_topic_permitted(
                    RemoteDeviceRole::PeerInstance,
                    RemoteDevicePermissionLevel::PeerBotOnly,
                    forbidden,
                ),
                "PeerBotOnly must deny subscribing to topic '{forbidden}'"
            );
        }

        // 2. Live domain-event tenant filter: PeerBotOnly connection receives ONLY
        //    PeerCollaborationUpdated addressed to its verified peer origin.
        let fixture = ReplayFixture::new(0, 0).await;
        let peer_device_id = DeviceId::new();
        let peer_origin = format!("peer:device:{}", peer_device_id.as_str());
        let peer_auth = RemoteAuthContext {
            device_id: peer_device_id,
            display_name: "Colleague Wang".to_string(),
            permission_level: RemoteDevicePermissionLevel::PeerBotOnly,
            device_role: RemoteDeviceRole::PeerInstance,
            authenticated_at_ms: 0,
        };
        let peer_subs = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        peer_subs
            .lock()
            .unwrap()
            .apply_hello_capabilities(&[REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string()]);
        let accepted = update_device_subscriptions(
            &peer_subs,
            RemoteSubscribeRequestV2 {
                subscription_id: "peer-sub".to_string(),
                topics: vec![
                    "bot".to_string(),
                    "agent_session".to_string(),
                    "file".to_string(),
                    "sidebar".to_string(),
                ],
                session_ids: None,
                cursors: Vec::new(),
                replay: None,
            },
            &peer_auth,
        );
        assert_eq!(accepted.topics, vec!["bot".to_string()]);

        let (tx, mut rx) = mpsc::channel::<OutboundFrame>(16);
        let state = gateway_state_for_test(&fixture.gateway);
        let tasks = spawn_gateway_events(&state, tx, peer_subs, &peer_auth);

        // Publish private local Bot event + Cloud Assistant event + another colleague's event -> MUST BE DROPPED.
        fixture
            .gateway
            .publish_bot_event(&vibex_core::BotEvent::NeedsYouUpdated {
                bot_id: vibex_core::BotId::parse("bot_private_1").unwrap(),
                pending_count: 3,
            })
            .unwrap();
        fixture
            .gateway
            .publish_bot_event(&vibex_core::BotEvent::CloudAssistantProactiveMessage {
                account_id: vibex_core::CloudAssistantAccountId::new(),
                bot_id: vibex_core::BotId::parse("bot_cloud_private_1").unwrap(),
                session_id: vibex_core::VibexSessionId::new(),
                preview: "Private cloud assistant update".to_string(),
            })
            .unwrap();
        fixture
            .gateway
            .publish_bot_event(&vibex_core::BotEvent::PeerCollaborationUpdated {
                event: Box::new(vibex_core::PeerCollaborationUpdatedEvent {
                    target_origin_instance_id: "peer:device:someone-else".to_string(),
                    trace_id: "trace-other".to_string(),
                    idempotency_key: "idem-other".to_string(),
                    from_bot_id: vibex_core::BotId::parse("bot_local_1").unwrap(),
                    phase: vibex_core::PeerCollaborationPhase::Completed,
                    round_index: 1,
                    latest_turn: None,
                    consensus: None,
                    summary: Some("Confidential to someone else".to_string()),
                    linked_pr_url: None,
                    owner_confirmed: true,
                    updated_at_ms: 100,
                }),
            })
            .unwrap();

        // Publish event targeted specifically to this colleague -> MUST ARRIVE.
        fixture
            .gateway
            .publish_bot_event(&vibex_core::BotEvent::PeerCollaborationUpdated {
                event: Box::new(vibex_core::PeerCollaborationUpdatedEvent {
                    target_origin_instance_id: peer_origin.clone(),
                    trace_id: "trace-for-wang".to_string(),
                    idempotency_key: "idem-for-wang".to_string(),
                    from_bot_id: vibex_core::BotId::parse("bot_local_1").unwrap(),
                    phase: vibex_core::PeerCollaborationPhase::AwaitingOwnerReply,
                    round_index: 1,
                    latest_turn: None,
                    consensus: None,
                    summary: Some("Forwarded to owner".to_string()),
                    linked_pr_url: None,
                    owner_confirmed: false,
                    updated_at_ms: 200,
                }),
            })
            .unwrap();

        let first = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("peer collaboration event should arrive")
            .expect("channel open");
        let frame_json = first.into_json_text().expect("expected JSON event frame");
        let parsed: RemoteJsonMessageV2 = serde_json::from_str(&frame_json).unwrap();
        match parsed {
            RemoteJsonMessageV2::Event(ev) => {
                assert_eq!(ev.channel, "bot");
                let decoded: vibex_core::BotEvent =
                    serde_json::from_value(ev.payload.expect("payload")).unwrap();
                match decoded {
                    vibex_core::BotEvent::PeerCollaborationUpdated { event } => {
                        assert_eq!(event.target_origin_instance_id, peer_origin);
                        assert_eq!(event.trace_id, "trace-for-wang");
                    }
                    other => panic!("unexpected private event leaked to colleague: {other:?}"),
                }
            }
            other => panic!("unexpected frame: {other:?}"),
        }

        // No additional frames should have leaked.
        assert!(
            tokio::time::timeout(Duration::from_millis(80), rx.recv())
                .await
                .is_err()
        );
        tasks.abort();
    }

    #[test]
    fn gateway_domain_events_prune_stale_generations_cap_keys_and_recover_from_poison() {
        let events = GatewayDomainEvents::default();

        // Publish across multiple channels in generation 1.
        events.publish("chan_a", 1, None).unwrap();
        events.publish("chan_a", 1, None).unwrap();
        events.publish("chan_b", 1, None).unwrap();
        assert_eq!(events.sequences.lock().unwrap().len(), 2);

        // Advancing to generation 2 prunes all generation 1 entries.
        events.publish("chan_c", 2, None).unwrap();
        {
            let map = events.sequences.lock().unwrap();
            assert_eq!(map.len(), 1);
            assert_eq!(map.get(&(2, "chan_c".to_string())), Some(&1));
        }

        // Fill up to MAX_DOMAIN_EVENT_SEQUENCE_KEYS in generation 2, making "chan_hot" higher seq.
        events.publish("chan_hot", 2, None).unwrap();
        events.publish("chan_hot", 2, None).unwrap();
        events.publish("chan_hot", 2, None).unwrap();
        for i in 0..(MAX_DOMAIN_EVENT_SEQUENCE_KEYS + 16) {
            events.publish(&format!("chan_{i:04}"), 2, None).unwrap();
            let len = events.sequences.lock().unwrap().len();
            assert!(
                len <= MAX_DOMAIN_EVENT_SEQUENCE_KEYS,
                "domain event sequence map exceeded cap: {len}"
            );
        }
        {
            let map = events.sequences.lock().unwrap();
            assert_eq!(map.len(), MAX_DOMAIN_EVENT_SEQUENCE_KEYS);
            assert_eq!(
                map.get(&(2, "chan_hot".to_string())),
                Some(&3),
                "higher-sequence channel should survive eviction of lower-sequence entries"
            );
            assert!(
                !map.contains_key(&(2, "chan_0000".to_string())),
                "lowest (gen, seq, chan) entry should be evicted first"
            );
        }

        // Subscribe freshly, poison the sequences mutex, and verify publishing recovers.
        let mut rx = events.subscribe();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = events.sequences.lock().unwrap();
            panic!("poison domain event sequences");
        }));
        assert!(events.sequences.is_poisoned());

        events.publish("chan_hot", 2, None).unwrap();
        let recovered = rx.try_recv().unwrap();
        assert_eq!(recovered.channel, "chan_hot");
        assert_eq!(recovered.generation, 2);
        assert_eq!(recovered.sequence, 4);
    }

    #[tokio::test]
    async fn gateway_sidebar_invalidation_and_local_lan_info_recover_from_poisoned_mutexes() {
        let dir = tempfile::tempdir().unwrap();
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            dir.path().join("poison-recovery.db"),
            dir.path().join("identity.json"),
        );
        let mut events = gateway.inner.domain_events.subscribe();

        // Poison sidebar_invalidation mutex and verify both leading and trailing coalesced emits recover.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = gateway.inner.sidebar_invalidation.lock().unwrap();
            panic!("poison sidebar invalidation");
        }));
        assert!(gateway.inner.sidebar_invalidation.is_poisoned());

        gateway.publish_sidebar_invalidation().unwrap();
        gateway.publish_sidebar_invalidation().unwrap();
        let leading = events.try_recv().unwrap();
        assert_eq!(leading.channel, "sidebar");
        assert_eq!(leading.sequence, 1);

        let trailing = tokio::time::timeout(
            SIDEBAR_INVALIDATION_COALESCE_WINDOW + Duration::from_millis(250),
            events.recv(),
        )
        .await
        .expect("trailing sidebar event must still fire after mutex poisoning")
        .unwrap();
        assert_eq!(trailing.channel, "sidebar");
        assert_eq!(trailing.sequence, 2);

        // Poison lifecycle mutex while a live local LAN task & info are recorded, and verify lookup recovers.
        let expected_info = LocalLanGatewayInfo {
            bound_addr: "127.0.0.1:4443".parse().unwrap(),
            tls_certificate_base64: "dGVzdC1jZXJ0".to_string(),
        };
        let keep_running = tokio::spawn(async {
            std::future::pending::<()>().await;
        });
        {
            let mut lifecycle = gateway.inner.lifecycle.lock().unwrap();
            lifecycle.local_lan_info = Some(expected_info.clone());
            lifecycle.local_lan_task = Some(keep_running);
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = gateway.inner.lifecycle.lock().unwrap();
            panic!("poison lifecycle");
        }));
        assert!(gateway.inner.lifecycle.is_poisoned());

        let recovered_info = gateway
            .local_lan_gateway_info()
            .expect("local_lan_gateway_info must recover from poisoned lifecycle mutex");
        assert_eq!(recovered_info.bound_addr, expected_info.bound_addr);
        assert_eq!(
            recovered_info.tls_certificate_base64,
            expected_info.tls_certificate_base64
        );

        let task = gateway
            .inner
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .local_lan_task
            .take();
        if let Some(task) = task {
            task.abort();
        }
    }

    #[test]
    fn tls_identity_from_pem_files_bounds_reads_rejects_non_regular_and_allows_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let valid_cert = b"-----BEGIN CERTIFICATE-----\nMIIBtest\n-----END CERTIFICATE-----\n";
        let valid_key = b"-----BEGIN PRIVATE KEY-----\nMIIEtest\n-----END PRIVATE KEY-----\n";

        let cert_path = dir.path().join("fullchain.pem");
        let key_path = dir.path().join("privkey.pem");
        std::fs::write(&cert_path, valid_cert).expect("write cert");
        std::fs::write(&key_path, valid_key).expect("write key");

        let loaded = RemoteGatewayTlsIdentity::from_pem_files(&cert_path, &key_path)
            .expect("valid regular PEM files must load");
        assert_eq!(loaded.certificate_chain_pem, valid_cert);
        assert_eq!(loaded.private_key_pem, valid_key);

        // Oversized PEM (> MAX_PEM_BYTES) returns remote_gateway_tls_identity_invalid while
        // streaming only up to MAX_PEM_BYTES + 1 bytes.
        let mut oversized_cert = b"-----BEGIN CERTIFICATE-----\n".to_vec();
        oversized_cert.resize(RemoteGatewayTlsIdentity::MAX_PEM_BYTES + 64 * 1024, b'A');
        oversized_cert.extend_from_slice(b"\n-----END CERTIFICATE-----\n");
        let oversized_cert_path = dir.path().join("oversized-cert.pem");
        std::fs::write(&oversized_cert_path, &oversized_cert).expect("write oversized cert");

        let oversized_err =
            RemoteGatewayTlsIdentity::from_pem_files(&oversized_cert_path, &key_path)
                .expect_err("oversized cert PEM must be rejected");
        assert_eq!(oversized_err.code, "remote_gateway_tls_identity_invalid");

        let mut oversized_key = b"-----BEGIN PRIVATE KEY-----\n".to_vec();
        oversized_key.resize(RemoteGatewayTlsIdentity::MAX_PEM_BYTES + 64 * 1024, b'B');
        oversized_key.extend_from_slice(b"\n-----END PRIVATE KEY-----\n");
        let oversized_key_path = dir.path().join("oversized-key.pem");
        std::fs::write(&oversized_key_path, &oversized_key).expect("write oversized key");

        let oversized_key_err =
            RemoteGatewayTlsIdentity::from_pem_files(&cert_path, &oversized_key_path)
                .expect_err("oversized key PEM must be rejected");
        assert_eq!(
            oversized_key_err.code,
            "remote_gateway_tls_identity_invalid"
        );

        // Non-regular directory path returns remote_gateway_tls_identity_unreadable.
        let subdir = dir.path().join("not-a-file");
        std::fs::create_dir(&subdir).expect("create subdir");
        let dir_err = RemoteGatewayTlsIdentity::from_pem_files(&subdir, &key_path)
            .expect_err("directory path must fail as unreadable");
        assert_eq!(dir_err.code, "remote_gateway_tls_identity_unreadable");

        let missing_err =
            RemoteGatewayTlsIdentity::from_pem_files(dir.path().join("missing.pem"), &key_path)
                .expect_err("missing PEM must fail as unreadable");
        assert_eq!(missing_err.code, "remote_gateway_tls_identity_unreadable");

        // Symlinks resolving to regular files (such as Let's Encrypt / certbot live links)
        // must succeed.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let live_dir = dir.path().join("live");
            std::fs::create_dir(&live_dir).expect("create live dir");
            let cert_link = live_dir.join("fullchain.pem");
            let key_link = live_dir.join("privkey.pem");
            symlink(&cert_path, &cert_link).expect("symlink cert");
            symlink(&key_path, &key_link).expect("symlink key");

            let symlink_loaded = RemoteGatewayTlsIdentity::from_pem_files(&cert_link, &key_link)
                .expect("symlinked regular PEM files must succeed");
            assert_eq!(symlink_loaded.certificate_chain_pem, valid_cert);
            assert_eq!(symlink_loaded.private_key_pem, valid_key);
        }
    }

    #[tokio::test]
    async fn gateway_connections_pending_rpcs_subscriptions_and_zero_config_sessions_recover_from_poison()
     {
        // 1. ConnectionRegistry: connections + pending_device_rpcs poison recovery on disconnect
        // cleanup and subsequent RPC completion.
        let registry = ConnectionRegistry::default();
        let conn_id = RequestId::new();
        let device_id = DeviceId::new();
        let (outbound_tx, _outbound_rx) = mpsc::channel(4);
        let disconnect_rx = registry
            .register_connection(
                conn_id.clone(),
                device_id.clone(),
                RemoteDeviceRole::Client,
                outbound_tx,
                vec![REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()],
                8,
                false,
                None,
            )
            .expect("register connection");

        let req_id = RequestId::new();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        registry.pending_device_rpcs.lock().unwrap().insert(
            req_id.as_str().to_string(),
            PendingDeviceRpc {
                device_id: device_id.clone(),
                connection_id: conn_id.clone(),
                tx: rpc_tx,
                attached_frame: None,
            },
        );

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = registry.connections.lock().unwrap();
            panic!("poison registry connections");
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = registry.pending_device_rpcs.lock().unwrap();
            panic!("poison pending_device_rpcs");
        }));
        assert!(registry.connections.is_poisoned());
        assert!(registry.pending_device_rpcs.is_poisoned());

        assert_eq!(registry.active_count(), 1);
        assert_eq!(registry.connected_device_ids(), vec![device_id.clone()]);
        assert!(registry.device_has_capability(&device_id, REMOTE_CAPABILITY_ANDROID_VSCREEN_V1));
        assert_eq!(registry.connected_device_capabilities().len(), 1);
        assert!(registry.connection_idle(&conn_id).is_some());
        registry.touch_connection(&conn_id);
        assert!(registry.attach_device_frame(&device_id, &req_id, vec![1, 2, 3]));
        registry.disconnect_device(
            &device_id,
            RemoteCloseReason {
                code: RemoteCloseCode::ServerShutdown,
                message: "shutdown".to_string(),
                retry: RemoteRetryClass::Reconnect,
            },
        );
        assert!(disconnect_rx.borrow().is_some());

        // Unregistering must remove the connection slot AND fail the pending RPC sender.
        registry.unregister(&conn_id);
        assert_eq!(registry.active_count(), 0);
        let rpc_err = rpc_rx
            .await
            .expect("pending device RPC sender must be notified rather than dropped")
            .expect_err("pending device RPC must fail with disconnect error");
        assert_eq!(rpc_err.code, "remote_device_disconnected");

        // Subsequent registration and RPC completion also recover cleanly.
        let conn_id_2 = RequestId::new();
        let (outbound_tx_2, _outbound_rx_2) = mpsc::channel(4);
        let _rx2 = registry
            .register_connection(
                conn_id_2.clone(),
                device_id.clone(),
                RemoteDeviceRole::Client,
                outbound_tx_2,
                Vec::new(),
                8,
                false,
                None,
            )
            .expect("register_connection must recover from poisoned connections");
        let req_id_2 = RequestId::new();
        let (rpc_tx_2, rpc_rx_2) = oneshot::channel();
        registry
            .pending_device_rpcs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                req_id_2.as_str().to_string(),
                PendingDeviceRpc {
                    device_id: device_id.clone(),
                    connection_id: conn_id_2,
                    tx: rpc_tx_2,
                    attached_frame: None,
                },
            );
        registry.complete_device_rpc(
            &device_id,
            RemoteDeviceRpcResponseV2::success(
                req_id_2,
                Some(serde_json::json!({ "ok": true })),
                false,
            ),
        );
        let completed = rpc_rx_2
            .await
            .expect("complete_device_rpc must deliver outcome after poison")
            .expect("outcome ok");
        assert!(completed.response.ok);

        // 2. Subscriptions mutex recovery.
        let subscriptions = Arc::new(Mutex::new(GatewaySubscriptions::default()));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = subscriptions.lock().unwrap();
            panic!("poison subscriptions");
        }));
        assert!(subscriptions.is_poisoned());
        let accepted = update_subscriptions(
            &subscriptions,
            RemoteSubscribeRequestV2 {
                subscription_id: "poison-sub".to_string(),
                topics: vec!["sidebar".to_string(), "agent_session".to_string()],
                cursors: Vec::new(),
                session_ids: None,
                replay: None,
            },
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::FullControl,
        );
        assert!(accepted.topics.iter().any(|t| t == "sidebar"));
        assert!(accepted.topics.iter().any(|t| t == "agent_session"));
        assert!(
            subscriptions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains("sidebar")
        );

        // 3. zero_config_lan_sessions mutex recovery on cleanup.
        let dir = tempfile::tempdir().expect("tempdir");
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            dir.path().join("zero-config-poison.db"),
            dir.path().join("identity.json"),
        );
        let identity = gateway.identity().expect("gateway identity");
        let client_keypair = RelayKeypair::generate();
        let hello = RemoteZeroConfigLanPairingHello {
            client_peer_id: RelayPeerId::new(),
            client_ephemeral_public_key: base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(client_keypair.public_key_bytes()),
            client_nonce: "poison-test-nonce-0123456789".to_string(),
        };
        let discovery = RemoteLanPairingDiscoverySummary {
            schema_version: "vibex-lan-pairing.v1".to_string(),
            window_id: RequestId::new(),
            server_id: identity.server_id().to_string(),
            server_identity_public_key: identity.public_key_base64(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            permission_level: RemoteDevicePermissionLevel::FullControl,
            expires_at_ms: unix_timestamp_ms() + 60_000,
        };
        let (_accepted, session) = establish_server_session(
            &identity,
            discovery,
            4443,
            "dGVzdC1jZXJ0".to_string(),
            hello,
            unix_timestamp_ms(),
        )
        .expect("establish zero-config session");
        gateway
            .inner
            .zero_config_lan_sessions
            .lock()
            .unwrap()
            .insert(session.session_id.clone(), session);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = gateway.inner.zero_config_lan_sessions.lock().unwrap();
            panic!("poison zero_config_lan_sessions");
        }));
        assert!(gateway.inner.zero_config_lan_sessions.is_poisoned());

        gateway.stop_zero_config_listener().await;
        assert!(
            gateway
                .inner
                .zero_config_lan_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty(),
            "stop_zero_config_listener must clear zero_config_lan_sessions even when poisoned"
        );
    }

    #[test]
    fn streaming_terminal_input_audit_is_throttled_per_device_and_terminal() {
        let dev_a = vibex_core::DeviceId::new();
        let dev_b = vibex_core::DeviceId::new();
        let term_1 = TerminalId::new();
        let term_2 = TerminalId::new();

        assert!(
            should_audit_streaming_terminal_input(&dev_a, &term_1),
            "first keystroke on a (device, terminal) pair must be audited"
        );
        assert!(
            !should_audit_streaming_terminal_input(&dev_a, &term_1),
            "burst keystrokes inside the 15s window must skip redundant SQLite audit rows"
        );
        assert!(
            !should_audit_streaming_terminal_input(&dev_a, &term_1),
            "subsequent burst keystrokes must stay throttled"
        );
        assert!(
            should_audit_streaming_terminal_input(&dev_a, &term_2),
            "a different terminal on the same device must track its own audit window"
        );
        assert!(
            should_audit_streaming_terminal_input(&dev_b, &term_1),
            "a different device on the same terminal must track its own audit window"
        );
    }

    #[test]
    fn office_rpc_mutations_require_idempotency_while_reads_do_not() {
        let auth = RemoteAuthProof {
            device_id: vibex_core::DeviceId::new(),
            auth_token: "token".to_string(),
        };
        let wrap = |action: vibex_core::RemoteOfficeAction| {
            serde_json::to_value(vibex_core::RemoteWorkbenchRequest::OfficeRpc(
                vibex_core::RemoteOfficeRpcRequest {
                    auth: auth.clone(),
                    action,
                },
            ))
            .expect("serialize office_rpc")
        };

        let open_payload = wrap(vibex_core::RemoteOfficeAction::OpenSession(
            vibex_core::OpenOfficeSessionRequest {
                workspace_id: None,
                path: "docs/report.docx".to_string(),
                instantiate_from_template: false,
            },
        ));
        let outline_payload = wrap(vibex_core::RemoteOfficeAction::ReadOutline(
            vibex_core::ReadOfficeOutlineRequest {
                session_id: vibex_core::OfficeSessionId::new(),
                cursor: 0,
                limit: 50,
            },
        ));
        let apply_payload = wrap(vibex_core::RemoteOfficeAction::ApplyEdits(
            vibex_core::ApplyOfficeEditsRequest {
                session_id: vibex_core::OfficeSessionId::new(),
                edit: vibex_core::OfficeEditRequest {
                    expect_version: "v1".to_string(),
                    operations: Vec::new(),
                },
            },
        ));
        let propose_payload = wrap(vibex_core::RemoteOfficeAction::ProposeEdits(
            vibex_core::ProposeOfficeEditsRequest {
                session_id: vibex_core::OfficeSessionId::new(),
                author: "Agent".to_string(),
                note: None,
                edit: vibex_core::OfficeEditRequest {
                    expect_version: "v1".to_string(),
                    operations: Vec::new(),
                },
            },
        ));
        let save_payload = wrap(vibex_core::RemoteOfficeAction::SaveDocument(
            vibex_core::SaveOfficeDocumentRequest {
                session_id: vibex_core::OfficeSessionId::new(),
                target_path: None,
                expected_fs_revision: Some("fsrev_1".to_string()),
            },
        ));

        assert!(!payload_requires_idempotency(&open_payload));
        assert!(!payload_requires_idempotency(&outline_payload));
        assert!(payload_requires_idempotency(&apply_payload));
        assert!(payload_requires_idempotency(&propose_payload));
        assert!(payload_requires_idempotency(&save_payload));
    }
}
