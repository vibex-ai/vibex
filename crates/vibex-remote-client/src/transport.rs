use std::collections::{BTreeMap, VecDeque};
use std::fmt;
#[cfg(not(target_family = "wasm"))]
use std::pin::Pin;
#[cfg(not(target_family = "wasm"))]
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(not(target_family = "wasm"))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
#[cfg(target_family = "wasm")]
use futures_channel::mpsc;
use futures_channel::oneshot;
#[cfg(not(target_family = "wasm"))]
use futures_util::SinkExt;
use futures_util::StreamExt;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};
use url::Url;
use vibex_backend::{BackendBound, BackendError, BackendErrorKind, BackendFuture, BackendResult};
use vibex_core::{
    CorrelationId, RelayControlMessage, RelayError, RelayErrorCode, RelayFrameKind,
    RelayHandshakeHello, RelayPeerId, RelayPeerMessage, RelayPeerRole, RelayRoomId,
    RelayTransportMode, RemoteAttachRequestV2, RemoteAttachmentAcceptedV2, RemoteAuthProof,
    RemoteBinaryFrame, RemoteClaimPairingCodeRequest, RemoteClaimPairingCodeResponse,
    RemoteClaimPairingOfferRequest, RemoteClaimPairingOfferResponse, RemoteCloseCode,
    RemoteCloseReason, RemoteControlMessageV2, RemoteDeviceEventV2, RemoteDeviceRpcRequestV2,
    RemoteDeviceRpcResponseV2, RemoteEventV2, RemoteHello, RemoteJsonMessageV2,
    RemotePhoneFrameAckV2, RemotePing, RemoteProtocolVersionRange, RemoteRetryClass,
    RemoteRpcRequestV2, RemoteRpcResponseChunkV2, RemoteRpcResponseV2, RemoteServerInfoV2,
    RemoteStreamCursor, RemoteSubscribeRequestV2, RemoteSubscriptionAcceptedV2, RemoteTimeoutClass,
    RemoteWsTicketRequest, RemoteWsTicketResponse, RequestId, VibexError, unix_timestamp_ms,
};
use vibex_relay::{
    RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1, RELAY_CRYPTO_SUITE_V2, RelayCryptoSuite, RelayKeypair,
    RelaySession, RelaySessionConfig, relay_handshake_authentication_tag,
    relay_handshake_transcript, relay_transcript_hash_with_ephemeral,
    verify_relay_handshake_authentication_tag,
};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::credentials::{ClientDeviceIdentity, RemoteCredentialRecord};
use crate::sync::{DomainSyncEngine, SyncDecision};

#[cfg(target_family = "wasm")]
const REMOTE_V2_SUBPROTOCOL: &str = "vibex-v2";
#[cfg(target_family = "wasm")]
const REMOTE_V2_TICKET_PREFIX: &str = "vibex-ticket.";
const DEFAULT_EVENT_QUEUE_CAPACITY: usize = 256;

// A reconnect's whole replay lands before the client starts draining: it must
// leave room for the handshake's resync notices and the live events after it.
const _: () = assert!(
    vibex_core::REMOTE_REPLAY_MAX_ITEMS as usize * 2 <= DEFAULT_EVENT_QUEUE_CAPACITY,
    "the replay cap must stay well below the client's event queue"
);

/// How long one heartbeat may wait for its pong.
///
/// A heartbeat shares the transport with RPC traffic, and an RPC that reaches
/// the runtime while the session is busy can take tens of seconds. Ten seconds
/// was shorter than the RPC budget, so a heartbeat queued behind a slow RPC
/// expired every time: the client reported `remote_heartbeat_timeout`, tore the
/// connection down and reconnected, which reads as the app spinning. Wait
/// longer than an RPC may take instead of treating queueing as a dead peer.
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(45);
/// Per-candidate timeout when probing Direct (LAN/VPN) gateways.
const DIRECT_CANDIDATE_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Head-start given to Direct candidates before Auto mode races Relay in parallel.
const AUTO_DIRECT_HEAD_START: Duration = Duration::from_millis(350);
const DEFAULT_BINARY_QUEUE_CAPACITY: usize = 128;
const MAX_DIRECT_CANDIDATES: usize = 16;
const MAX_EVENT_QUEUE_CAPACITY: usize = 8192;
const MAX_BINARY_QUEUE_CAPACITY: usize = 4096;
const MAX_HTTP_JSON_BYTES: usize = 64 * 1024;
const MAX_PINNED_TLS_CERTIFICATE_BYTES: usize = 8 * 1024;
const PROJECTION_INVALIDATION_CHANNEL_COUNT: usize = 7;
const SOCKET_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(15);
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(not(target_family = "wasm"))]
pub(crate) const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RELAY_REMOTE_JSON_KIND: RelayFrameKind = RelayFrameKind::Command;
const RELAY_CAPABILITY_WS_PING_V1: &str = "ws_ping_v1";

#[cfg(not(target_family = "wasm"))]
const MAX_PINNED_HTTP_CLIENT_CACHE: usize = 8;

#[cfg(target_os = "android")]
static ANDROID_REMOTE_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
#[cfg(target_os = "android")]
static ANDROID_DIRECT_REMOTE_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

#[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
static REMOTE_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
#[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
static DIRECT_REMOTE_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

#[cfg(not(target_family = "wasm"))]
type PinnedHttpClientCache = Mutex<VecDeque<(Vec<u8>, reqwest::Client)>>;

#[cfg(not(target_family = "wasm"))]
static PINNED_REMOTE_HTTP_CLIENT_CACHE: OnceLock<PinnedHttpClientCache> = OnceLock::new();

#[cfg(all(test, not(target_family = "wasm")))]
static PINNED_HTTP_CLIENT_BUILD_COUNT: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "android")]
pub(crate) fn remote_http_client() -> BackendResult<reqwest::Client> {
    android_remote_http_client(false)
}

#[cfg(target_os = "android")]
pub(crate) fn direct_remote_http_client() -> BackendResult<reqwest::Client> {
    android_remote_http_client(true)
}

#[cfg(target_os = "android")]
fn android_remote_http_client(no_proxy: bool) -> BackendResult<reqwest::Client> {
    let cache = if no_proxy {
        &ANDROID_DIRECT_REMOTE_HTTP_CLIENT
    } else {
        &ANDROID_REMOTE_HTTP_CLIENT
    };
    if let Some(client) = cache.get() {
        return Ok(client.clone());
    }
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|certificate| {
            reqwest::Certificate::from_der(certificate.as_ref()).map_err(|_| {
                BackendError::failed(
                    "remote_tls_root_certificate_invalid",
                    "bundled remote TLS root certificate is invalid",
                )
            })
        })
        .collect::<BackendResult<Vec<_>>>()?;
    let mut builder = reqwest::Client::builder()
        // Android's platform verifier can reject otherwise valid public chains
        // when the leaf omits an OCSP responder.  A Mozilla WebPKI store keeps
        // normal chain, hostname, signature, and validity checks in rustls
        // without accepting invalid certificates.
        .tls_certs_only(roots)
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if no_proxy {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|_| {
        BackendError::failed(
            "remote_http_client_build_failed",
            "remote HTTP TLS client could not be initialized",
        )
    })?;
    Ok(cache.get_or_init(|| client).clone())
}

#[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
fn build_default_remote_http_client(no_proxy: bool) -> BackendResult<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if no_proxy {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| {
        BackendError::failed(
            "remote_http_client_build_failed",
            "remote HTTP client could not be initialized",
        )
    })
}

#[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
pub(crate) fn remote_http_client() -> BackendResult<reqwest::Client> {
    if let Some(client) = REMOTE_HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    let client = build_default_remote_http_client(false)?;
    Ok(REMOTE_HTTP_CLIENT.get_or_init(|| client).clone())
}

#[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
pub(crate) fn direct_remote_http_client() -> BackendResult<reqwest::Client> {
    if let Some(client) = DIRECT_REMOTE_HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| {
            BackendError::failed(
                "remote_http_client_build_failed",
                "direct remote HTTP client could not be initialized",
            )
        })?;
    Ok(DIRECT_REMOTE_HTTP_CLIENT.get_or_init(|| client).clone())
}

#[cfg(target_family = "wasm")]
pub(crate) fn remote_http_client() -> BackendResult<reqwest::Client> {
    Ok(reqwest::Client::new())
}

#[cfg(target_family = "wasm")]
#[allow(dead_code)]
pub(crate) fn direct_remote_http_client() -> BackendResult<reqwest::Client> {
    remote_http_client()
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn remote_http_client_for_url(url: &Url) -> BackendResult<reqwest::Client> {
    if !is_proxy_bypassed_remote_url(url) {
        return remote_http_client();
    }
    direct_remote_http_client()
}

#[cfg(target_family = "wasm")]
pub(crate) fn remote_http_client_for_url(_url: &Url) -> BackendResult<reqwest::Client> {
    remote_http_client()
}

#[cfg(not(target_family = "wasm"))]
fn remote_http_client_for_config(config: &RemoteClientConfig) -> BackendResult<reqwest::Client> {
    let Some(encoded) = config.pinned_tls_certificate_der.as_deref() else {
        return remote_http_client_for_url(&config.validate()?);
    };
    pinned_remote_http_client(&decode_pinned_tls_certificate(encoded)?)
}

/// HTTP client that trusts exactly one certificate. Used for local-network
/// routes whose certificate arrived out of band, including the pairing-code
/// link flow, where the certificate travels on the operator's own screen.
#[cfg(not(target_family = "wasm"))]
fn pinned_remote_http_client(certificate_der: &[u8]) -> BackendResult<reqwest::Client> {
    let cache = PINNED_REMOTE_HTTP_CLIENT_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    {
        let mut entries = cache.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(pos) = entries
            .iter()
            .position(|(der, _)| der.as_slice() == certificate_der)
            && let Some(entry) = entries.remove(pos)
        {
            let client = entry.1.clone();
            entries.push_back(entry);
            return Ok(client);
        }
    }

    let certificate = reqwest::Certificate::from_der(certificate_der).map_err(|_| {
        BackendError::failed(
            "remote_tls_certificate_invalid",
            "pinned local network TLS certificate is invalid",
        )
    })?;
    let client = reqwest::Client::builder()
        .tls_backend_rustls()
        .tls_certs_only([certificate])
        .tls_danger_accept_invalid_hostnames(true)
        .no_proxy()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| {
            BackendError::failed(
                "remote_http_client_build_failed",
                "pinned local network HTTP client could not be initialized",
            )
        })?;
    #[cfg(test)]
    PINNED_HTTP_CLIENT_BUILD_COUNT.fetch_add(1, Ordering::Relaxed);

    let mut entries = cache.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(pos) = entries
        .iter()
        .position(|(der, _)| der.as_slice() == certificate_der)
        && let Some(entry) = entries.remove(pos)
    {
        let existing = entry.1.clone();
        entries.push_back(entry);
        return Ok(existing);
    }
    while entries.len() >= MAX_PINNED_HTTP_CLIENT_CACHE {
        entries.pop_front();
    }
    entries.push_back((certificate_der.to_vec(), client.clone()));
    Ok(client)
}

#[cfg(target_family = "wasm")]
fn remote_http_client_for_config(config: &RemoteClientConfig) -> BackendResult<reqwest::Client> {
    if config.pinned_tls_certificate_der.is_some() {
        return Err(BackendError::unsupported(
            "remote_pinned_tls_unsupported",
            "pinned local network TLS is unavailable in browser transports",
        ));
    }
    remote_http_client()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteConnectionState {
    Idle,
    Resolving,
    Probing,
    Connecting,
    Authenticating,
    Syncing,
    Online,
    Degraded,
    Reconnecting,
    Offline,
    Revoked,
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectionSnapshot {
    pub state: RemoteConnectionState,
    pub session_epoch: Option<u64>,
    pub reconnect_attempt: u32,
    pub next_retry_at_ms: Option<i64>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
}

impl Default for RemoteConnectionSnapshot {
    fn default() -> Self {
        Self {
            state: RemoteConnectionState::Idle,
            session_epoch: None,
            reconnect_attempt: 0,
            next_retry_at_ms: None,
            last_error_code: None,
            last_error_message: None,
        }
    }
}

impl RemoteConnectionSnapshot {
    pub fn transition(&mut self, next: RemoteConnectionState) {
        self.state = next;
        if matches!(next, RemoteConnectionState::Online) {
            self.reconnect_attempt = 0;
            self.next_retry_at_ms = None;
            self.last_error_code = None;
            self.last_error_message = None;
        }
    }

    pub fn record_error(&mut self, error: &BackendError) {
        self.last_error_code = Some(error.code.clone());
        self.last_error_message = Some(error.message.clone());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteLifecycleSignal {
    VisibilityChanged { visible: bool },
    NetworkChanged,
    ComputerSuspended,
    ComputerResumed,
    AppBackgrounded,
    AppResumed,
}

#[derive(Clone)]
pub struct RemoteClientConfig {
    pub base_url: String,
    pub pinned_tls_certificate_der: Option<String>,
    pub auth: RemoteAuthProof,
    pub device_identity: Option<ClientDeviceIdentity>,
    pub expected_server_id: Option<String>,
    pub expected_server_identity_public_key: Option<String>,
    pub client_id: String,
    pub app_version: String,
    pub client_type: vibex_core::RemoteClientType,
    pub allow_insecure_local_dev: bool,
    pub reconnect_initial: Duration,
    pub reconnect_max: Duration,
    pub max_reconnect_attempts: u32,
    pub event_queue_capacity: usize,
    pub binary_queue_capacity: usize,
    /// Capabilities this connection advertises in its hello on top of the
    /// built-in set and the process-wide `set_extra_client_capability` list.
    /// A compute worker uses it for `compute_exec.v1` so the capability is
    /// scoped to the worker's own connections.
    pub extra_capabilities: Vec<String>,
}

impl fmt::Debug for RemoteClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteClientConfig")
            .field("base_url", &self.base_url)
            .field(
                "has_pinned_tls_certificate",
                &self.pinned_tls_certificate_der.is_some(),
            )
            .field("auth", &self.auth)
            .field("has_device_identity", &self.device_identity.is_some())
            .field("expected_server_id", &self.expected_server_id)
            .field(
                "has_expected_server_identity_public_key",
                &self.expected_server_identity_public_key.is_some(),
            )
            .field("client_id", &self.client_id)
            .field("app_version", &self.app_version)
            .field("client_type", &self.client_type)
            .field("allow_insecure_local_dev", &self.allow_insecure_local_dev)
            .field("reconnect_initial", &self.reconnect_initial)
            .field("reconnect_max", &self.reconnect_max)
            .field("max_reconnect_attempts", &self.max_reconnect_attempts)
            .field("extra_capabilities", &self.extra_capabilities)
            .finish()
    }
}

impl RemoteClientConfig {
    pub fn new(base_url: impl Into<String>, auth: RemoteAuthProof) -> Self {
        Self {
            base_url: base_url.into(),
            pinned_tls_certificate_der: None,
            auth,
            device_identity: None,
            expected_server_id: None,
            expected_server_identity_public_key: None,
            client_id: "vibex-mobile".to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            client_type: vibex_core::RemoteClientType::Mobile,
            allow_insecure_local_dev: false,
            reconnect_initial: Duration::from_millis(250),
            reconnect_max: Duration::from_secs(15),
            max_reconnect_attempts: 8,
            event_queue_capacity: DEFAULT_EVENT_QUEUE_CAPACITY,
            binary_queue_capacity: DEFAULT_BINARY_QUEUE_CAPACITY,
            extra_capabilities: Vec::new(),
        }
    }

    /// The capabilities a hello from this config advertises.
    fn hello_capabilities(&self) -> Vec<String> {
        let mut caps = vec![
            "rpc".to_string(),
            "server_events".to_string(),
            "binary_terminal".to_string(),
            "binary_file_contract".to_string(),
            // `sidebar` events name the catalogue revision behind them, so a
            // client already holding it skips the read (see `catalog.rs`).
            vibex_core::REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1.to_string(),
            // Opt in to live `BotEvent` push frames on the `"bot"` channel.
            vibex_core::REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string(),
            // Opt in to cross-instance peer Bot federation RPCs.
            vibex_core::REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string(),
            // This client applies `event_batch` frames event by event, and
            // reassembles chunked answers within the bounds of `chunked.rs`.
            vibex_core::REMOTE_CAPABILITY_EVENT_BATCH_V1.to_string(),
            vibex_core::REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1.to_string(),
        ];
        for cap in extra_client_capabilities()
            .into_iter()
            .chain(self.extra_capabilities.iter().cloned())
        {
            if !caps.iter().any(|existing| existing == &cap) {
                caps.push(cap);
            }
        }
        caps
    }

    pub fn with_device_identity(mut self, identity: ClientDeviceIdentity) -> Self {
        self.device_identity = Some(identity);
        self
    }

    pub fn from_credentials(
        record: RemoteCredentialRecord,
        identity: ClientDeviceIdentity,
    ) -> BackendResult<Self> {
        if identity.device_id() != &record.auth.device_id
            || identity.public_key_base64() != record.device_identity_public_key
        {
            return Err(BackendError::permission(
                "remote_client_identity_mismatch",
                "stored client identity does not match the remote device grant",
            ));
        }
        let mut config = Self::new(record.server_url, record.auth).with_device_identity(identity);
        config.expected_server_identity_public_key = record.server_identity_public_key;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> BackendResult<Url> {
        let url = Url::parse(&self.base_url).map_err(|_| {
            BackendError::failed("remote_url_invalid", "remote server URL is invalid")
        })?;
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(BackendError::failed(
                "remote_url_invalid",
                "remote server URL must use HTTP(S)/WS(S) without embedded credentials",
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(BackendError::failed(
                "remote_url_secret_boundary_invalid",
                "remote server URL must not contain query or fragment data",
            ));
        }
        let secure = matches!(url.scheme(), "https" | "wss");
        let loopback = url
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"));
        if !secure && !(self.allow_insecure_local_dev && loopback) {
            return Err(BackendError::failed(
                "remote_secure_context_required",
                "remote Web entry requires HTTPS/WSS (loopback HTTP is a development exception)",
            ));
        }
        if let Some(certificate) = self.pinned_tls_certificate_der.as_deref() {
            decode_pinned_tls_certificate(certificate)?;
            if !secure || !vibex_core::url_host_is_local_network(&url) {
                return Err(BackendError::failed(
                    "remote_pinned_tls_route_invalid",
                    "pinned TLS requires an HTTPS/WSS local numeric address",
                ));
            }
        }
        if self.reconnect_initial.is_zero()
            || self.reconnect_max.is_zero()
            || self.reconnect_initial > self.reconnect_max
        {
            return Err(BackendError::failed(
                "remote_reconnect_range_invalid",
                "remote reconnect backoff range is invalid",
            ));
        }
        if self.event_queue_capacity == 0
            || self.binary_queue_capacity == 0
            || self.event_queue_capacity > MAX_EVENT_QUEUE_CAPACITY
            || self.binary_queue_capacity > MAX_BINARY_QUEUE_CAPACITY
        {
            return Err(BackendError::failed(
                "remote_queue_capacity_invalid",
                "remote event and binary queue capacities must be positive and bounded",
            ));
        }
        if self.max_reconnect_attempts > 32 {
            return Err(BackendError::failed(
                "remote_reconnect_attempts_invalid",
                "remote reconnect attempts must be bounded to 32 or fewer",
            ));
        }
        Ok(url)
    }

    pub fn credential_record(&self) -> Option<RemoteCredentialRecord> {
        self.device_identity
            .as_ref()
            .map(|identity| RemoteCredentialRecord {
                server_url: self.base_url.clone(),
                auth: self.auth.clone(),
                device_identity_public_key: identity.public_key_base64(),
                server_identity_public_key: self.expected_server_identity_public_key.clone(),
            })
    }
}

fn decode_pinned_tls_certificate(encoded: &str) -> BackendResult<Vec<u8>> {
    let max_encoded_len = MAX_PINNED_TLS_CERTIFICATE_BYTES
        .saturating_mul(4)
        .div_ceil(3);
    if encoded.is_empty() || encoded.len() > max_encoded_len {
        return Err(BackendError::failed(
            "remote_tls_certificate_invalid",
            "pinned local network TLS certificate is missing or too large",
        ));
    }
    let certificate = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| {
        BackendError::failed(
            "remote_tls_certificate_invalid",
            "pinned local network TLS certificate is not valid base64url",
        )
    })?;
    if certificate.is_empty() || certificate.len() > MAX_PINNED_TLS_CERTIFICATE_BYTES {
        return Err(BackendError::failed(
            "remote_tls_certificate_invalid",
            "pinned local network TLS certificate is missing or too large",
        ));
    }
    #[cfg(not(target_family = "wasm"))]
    reqwest::Certificate::from_der(&certificate).map_err(|_| {
        BackendError::failed(
            "remote_tls_certificate_invalid",
            "pinned local network TLS certificate is invalid",
        )
    })?;
    Ok(certificate)
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn is_proxy_bypassed_remote_url(url: &Url) -> bool {
    if vibex_core::url_host_is_local_network(url) {
        return true;
    }
    match url.host() {
        Some(url::Host::Ipv4(addr)) => {
            let octets = addr.octets();
            // RFC 6598 CGNAT / Tailscale (100.64.0.0/10)
            octets[0] == 100 && (octets[1] & 0xc0) == 64
        }
        Some(url::Host::Ipv6(addr)) => addr.to_ipv4_mapped().is_some_and(|v4| {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
        }),
        Some(url::Host::Domain(domain)) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            host == "localhost"
                || host
                    .strip_suffix(".localhost")
                    .is_some_and(|prefix| !prefix.is_empty())
                || host
                    .strip_suffix(".local")
                    .is_some_and(|prefix| !prefix.is_empty())
                || host == "ts.net"
                || host
                    .strip_suffix(".ts.net")
                    .is_some_and(|prefix| !prefix.is_empty())
        }
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGatewayInfo {
    pub server_id: String,
    pub server_identity_public_key: String,
    pub protocol_range: RemoteProtocolVersionRange,
    pub ws_path: String,
    pub pairing_claim_path: String,
    pub ws_ticket_path: String,
    pub deployment_mode: String,
    /// Absent from a runtime that predates the field.
    #[serde(default)]
    pub server_kind: vibex_core::RemoteServerKind,
    /// The name the runtime publishes for itself, defaulting to its device
    /// name. Absent from a runtime that predates the field.
    #[serde(default)]
    pub server_display_name: String,
    pub tls_policy: String,
    pub session_epoch: u64,
    #[serde(default)]
    pub enabled_features: Vec<String>,
    /// Relay mode carries a one-use proof challenge inside the E2EE Ready
    /// frame instead of obtaining an HTTP WS ticket.
    #[serde(default)]
    pub proof_challenge: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEndpointInfo {
    pub service_name: String,
    pub server_version: String,
    pub protocol_version: vibex_core::RelayProtocolVersion,
    pub features: RelayEndpointFeatures,
    pub limits: RelayEndpointLimits,
    #[serde(default)]
    pub traffic_quota: vibex_core::RelayTrafficQuotaStatus,
}

impl RelayEndpointInfo {
    pub fn validate_transport_capabilities(&self) -> BackendResult<()> {
        if !self.features.pc_websocket
            || !self.features.device_websocket
            || !self.features.websocket_frames
            || !self.features.http_pair_bridge
        {
            return Err(BackendError::unsupported(
                "relay_transport_unavailable",
                "the Relay does not expose the required mobile transport surface",
            ));
        }
        if self.traffic_quota.exceeded {
            return Err(BackendError::offline(
                RelayErrorCode::TrafficLimitExceeded.as_str(),
                "relay traffic limit has been reached",
            ));
        }
        Ok(())
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEndpointFeatures {
    pub pc_websocket: bool,
    #[serde(default)]
    pub device_websocket: bool,
    #[serde(default)]
    pub websocket_frames: bool,
    pub http_pair_bridge: bool,
    pub http_command_bridge: bool,
    #[serde(default = "default_true")]
    pub phone_live_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEndpointLimits {
    #[serde(default)]
    pub max_total_connections: usize,
    pub max_body_bytes: usize,
    #[serde(default)]
    pub max_queue_bytes_per_connection: usize,
    #[serde(default)]
    pub max_bandwidth_bytes_per_window: usize,
}

#[derive(Clone)]
pub struct RelayClientConfig {
    pub relay_url: String,
    pub room_id: RelayRoomId,
    pub local_peer_id: RelayPeerId,
    pub pc_peer_id: RelayPeerId,
    pub pc_public_key: Option<String>,
    pub remote: RemoteClientConfig,
}

#[derive(Clone)]
pub struct AutoRemoteTransportConfig {
    pub remote: RemoteClientConfig,
    pub direct_candidates: Vec<DirectCandidate>,
    pub relay: Option<RelayClientConfig>,
}

impl fmt::Debug for AutoRemoteTransportConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AutoRemoteTransportConfig")
            .field("remote", &self.remote)
            .field("direct_candidate_count", &self.direct_candidates.len())
            .field("has_relay", &self.relay.is_some())
            .finish()
    }
}

impl fmt::Debug for RelayClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RelayClientConfig")
            .field("relay_url", &self.relay_url)
            .field("room_id", &self.room_id)
            .field("local_peer_id", &self.local_peer_id)
            .field("pc_peer_id", &self.pc_peer_id)
            .field("has_pc_public_key", &self.pc_public_key.is_some())
            .field("remote", &self.remote)
            .finish()
    }
}

impl RelayClientConfig {
    fn validate(&self) -> BackendResult<Url> {
        self.remote.validate()?;
        if self.local_peer_id == self.pc_peer_id {
            return Err(BackendError::failed(
                "relay_peer_identity_invalid",
                "relay device and PC peer ids must differ",
            ));
        }
        let url = Url::parse(&self.relay_url).map_err(|_| {
            BackendError::failed("relay_url_invalid", "self-hosted Relay URL is invalid")
        })?;
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(BackendError::failed(
                "relay_url_invalid",
                "self-hosted Relay URL must not contain credentials, query, or fragment",
            ));
        }
        let secure = matches!(url.scheme(), "https" | "wss");
        let loopback = url
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"));
        if !secure && !(self.remote.allow_insecure_local_dev && loopback) {
            return Err(BackendError::failed(
                "relay_secure_context_required",
                "self-hosted Relay requires HTTPS/WSS outside loopback development",
            ));
        }
        Ok(url)
    }
}

/// Claim a short-lived pairing offer without opening a WebSocket or retaining
/// the one-time challenge in this client.  The caller should immediately move
/// the returned grant and device identity into its selected credential stores.
pub fn claim_pairing_offer(
    base_url: impl Into<String>,
    request: RemoteClaimPairingOfferRequest,
    allow_insecure_local_dev: bool,
) -> BackendFuture<'static, RemoteClaimPairingOfferResponse> {
    claim_pairing_offer_with_pinned_certificate(base_url, request, allow_insecure_local_dev, None)
}

pub fn claim_pairing_offer_with_pinned_certificate(
    base_url: impl Into<String>,
    request: RemoteClaimPairingOfferRequest,
    allow_insecure_local_dev: bool,
    pinned_tls_certificate_base64: Option<String>,
) -> BackendFuture<'static, RemoteClaimPairingOfferResponse> {
    let base_url = base_url.into();
    Box::pin(async move {
        if request.one_time_challenge.trim().is_empty()
            || request.claim_nonce.trim().is_empty()
            || request.device_identity_public_key.trim().is_empty()
        {
            return Err(BackendError::failed(
                "remote_pairing_request_invalid",
                "pairing claim requires a challenge, nonce, and device identity",
            ));
        }
        let mut url = Url::parse(&base_url).map_err(|_| {
            BackendError::failed("remote_url_invalid", "remote server URL is invalid")
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(BackendError::failed(
                "remote_secure_context_required",
                "pairing claim requires an HTTP(S) URL without embedded credentials",
            ));
        }
        let pinned_certificate_der = match pinned_tls_certificate_base64.as_deref() {
            Some(encoded) => Some(decode_pinned_tls_certificate(encoded)?),
            None => None,
        };
        if pinned_certificate_der.is_some() {
            validate_pinned_claim_url(&url)?;
        }
        let loopback = url
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"));
        if url.scheme() == "http" && !(allow_insecure_local_dev && loopback) {
            return Err(BackendError::failed(
                "remote_secure_context_required",
                "pairing claim requires HTTPS outside the explicit loopback development exception",
            ));
        }
        url.set_query(None);
        url.set_fragment(None);
        let endpoint = endpoint_url(&url, "/api/v2/pairing/claim")?;
        http_json(
            remote_http_client_for_claim(&url, pinned_certificate_der.as_deref())?
                .post(endpoint)
                .json(&request),
        )
        .await
    })
}

/// Claim the one-time numeric code printed by a headless Vibex server.  The
/// code is sent only in a bounded JSON body; it is never appended to the URL.
pub fn claim_pairing_code(
    base_url: impl Into<String>,
    request: RemoteClaimPairingCodeRequest,
    allow_insecure_local_dev: bool,
) -> BackendFuture<'static, RemoteClaimPairingCodeResponse> {
    claim_pairing_code_with_pinned_certificate(base_url, request, allow_insecure_local_dev, None)
}

/// Claim a pairing code from a runtime that serves its own certificate.
///
/// `pinned_certificate_der` must have reached the caller out of band — in this
/// codebase, through the operator-facing pairing link — because the claim
/// request is the first TLS handshake and there is no other authenticated
/// channel to learn the certificate from.
pub fn claim_pairing_code_with_pinned_certificate(
    base_url: impl Into<String>,
    request: RemoteClaimPairingCodeRequest,
    allow_insecure_local_dev: bool,
    pinned_certificate_der: Option<Vec<u8>>,
) -> BackendFuture<'static, RemoteClaimPairingCodeResponse> {
    claim_pairing_code_at(
        base_url.into(),
        "/api/v2/pairing/code/claim",
        request,
        allow_insecure_local_dev,
        pinned_certificate_der,
    )
}

fn claim_pairing_code_at(
    base_url: String,
    claim_path: &'static str,
    request: RemoteClaimPairingCodeRequest,
    allow_insecure_local_dev: bool,
    pinned_certificate_der: Option<Vec<u8>>,
) -> BackendFuture<'static, RemoteClaimPairingCodeResponse> {
    Box::pin(async move {
        if request.pairing_code.trim().is_empty() || request.display_name.trim().is_empty() {
            return Err(BackendError::failed(
                "remote_pairing_code_request_invalid",
                "pairing code and display name are required",
            ));
        }
        if request.pairing_code.len() > 64 || request.display_name.len() > 128 {
            return Err(BackendError::failed(
                "remote_pairing_code_request_invalid",
                "pairing code or display name exceeds the bounded size",
            ));
        }
        let mut url = Url::parse(&base_url).map_err(|_| {
            BackendError::failed("remote_url_invalid", "remote server URL is invalid")
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(BackendError::failed(
                "remote_secure_context_required",
                "pairing code claim requires an HTTP(S) URL without embedded credentials",
            ));
        }
        if pinned_certificate_der.is_some() {
            validate_pinned_claim_url(&url)?;
        }
        let loopback = url
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"));
        if url.scheme() == "http" && !(allow_insecure_local_dev && loopback) {
            return Err(BackendError::failed(
                "remote_secure_context_required",
                "pairing code claim requires HTTPS outside the explicit loopback development exception",
            ));
        }
        url.set_query(None);
        url.set_fragment(None);
        let endpoint = endpoint_url(&url, claim_path)?;
        http_json(
            remote_http_client_for_claim(&url, pinned_certificate_der.as_deref())?
                .post(endpoint)
                .json(&request),
        )
        .await
    })
}

/// A pinned route must be HTTPS to a numeric local address. This mirrors
/// `RemoteClientConfig::validate` so a link cannot quietly create a pinned
/// route to an arbitrary Internet host.
fn validate_pinned_claim_url(url: &Url) -> BackendResult<()> {
    if url.scheme() != "https" || !vibex_core::url_host_is_local_network(url) {
        return Err(BackendError::failed(
            "remote_pinned_tls_route_invalid",
            "pinned pairing requires an HTTPS/WSS local numeric address",
        ));
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn remote_http_client_for_claim(
    url: &Url,
    pinned_certificate_der: Option<&[u8]>,
) -> BackendResult<reqwest::Client> {
    match pinned_certificate_der {
        Some(certificate) => pinned_remote_http_client(certificate),
        None => remote_http_client_for_url(url),
    }
}

#[cfg(target_family = "wasm")]
fn remote_http_client_for_claim(
    url: &Url,
    pinned_certificate_der: Option<&[u8]>,
) -> BackendResult<reqwest::Client> {
    if pinned_certificate_der.is_some() {
        return Err(BackendError::unsupported(
            "remote_pinned_tls_unsupported",
            "pinned TLS pairing is unavailable on this platform",
        ));
    }
    remote_http_client_for_url(url)
}

/// Complete a headless pairing-code claim with a durable credential record.
///
/// A client keeps one device identity for its whole lifetime: the identity is
/// rebound to the server-issued device id without changing its private key, so
/// a client that pairs again can present the key it already stored and be
/// recognised as the same client instead of a new one. `previous_identity`
/// carries that stored key; a first pairing passes `None` and mints one. A
/// server identity probe is required before returning so future connections
/// can pin the authenticated server key.
pub struct PairingCodeClientBundle {
    pub response: RemoteClaimPairingCodeResponse,
    pub identity: ClientDeviceIdentity,
    pub credential: RemoteCredentialRecord,
    /// Stable server identifier from `/api/v2/info`; clients pin it so a
    /// credential saved for one headless runtime is never replayed against a
    /// different one.
    pub server_id: String,
    /// What the peer called itself during the claim. `Unknown` for a peer that
    /// predates the field, which clients render without a kind.
    pub server_kind: vibex_core::RemoteServerKind,
    /// The name the peer published during the claim, empty for a peer that
    /// predates the field. It is the runtime's own device name unless an
    /// operator renamed it.
    pub server_display_name: String,
}

impl fmt::Debug for PairingCodeClientBundle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingCodeClientBundle")
            .field("response", &self.response)
            .field("identity", &self.identity)
            .field("credential", &self.credential)
            .finish()
    }
}

pub fn claim_pairing_code_with_identity(
    base_url: impl Into<String>,
    pairing_code: impl Into<String>,
    display_name: impl Into<String>,
    allow_insecure_local_dev: bool,
    previous_identity: Option<ClientDeviceIdentity>,
) -> BackendFuture<'static, PairingCodeClientBundle> {
    claim_pairing_code_with_identity_and_certificate(
        base_url,
        pairing_code,
        display_name,
        allow_insecure_local_dev,
        None,
        previous_identity,
    )
}

/// Pair over a route that terminates its own certificate, without a link to
/// carry it.
///
/// A client that is already inside this machine's file permissions can derive
/// the runtime's pinned certificate from the identity file beside the database
/// instead of receiving it from an operator. That is the same value a pairing
/// link would have carried, so the pin is authenticated by the filesystem
/// rather than by the wire, and everything after pairing verifies against it.
/// The certificate is required to describe an HTTPS local address, exactly as
/// [`claim_pairing_code_link_with_identity`] enforces for a link.
pub fn claim_pairing_code_with_identity_and_certificate(
    base_url: impl Into<String>,
    pairing_code: impl Into<String>,
    display_name: impl Into<String>,
    allow_insecure_local_dev: bool,
    pinned_tls_certificate_base64: Option<String>,
    previous_identity: Option<ClientDeviceIdentity>,
) -> BackendFuture<'static, PairingCodeClientBundle> {
    let base_url = base_url.into();
    let pairing_code = pairing_code.into();
    let display_name = display_name.into();
    Box::pin(async move {
        let pinned_certificate_der = match pinned_tls_certificate_base64.as_deref() {
            Some(encoded) => Some(decode_pinned_tls_certificate(encoded)?),
            None => None,
        };
        complete_pairing_code_claim(
            base_url,
            pairing_code,
            display_name,
            allow_insecure_local_dev,
            pinned_certificate_der,
            previous_identity,
            PairingClaimant::Client,
        )
        .await
    })
}

/// Pair from an operator-supplied connection link.
///
/// The link carries the server URL, the one-time code, and — for a runtime
/// that serves its own certificate — that certificate. Because the link comes
/// from the runtime's own console (copied or scanned by the operator), the
/// certificate is authenticated out of band, so it can be pinned before the
/// first request. Everything after pairing verifies against that pin.
pub fn claim_pairing_code_link_with_identity(
    link: vibex_core::RemotePairingCodeLink,
    display_name: impl Into<String>,
    allow_insecure_local_dev: bool,
    previous_identity: Option<ClientDeviceIdentity>,
) -> BackendFuture<'static, PairingCodeClientBundle> {
    let display_name = display_name.into();
    Box::pin(async move {
        link.validate()?;
        let server_url = link.normalized_server_url()?;
        let certificate = link.certificate_der()?;
        complete_pairing_code_claim(
            server_url,
            link.pairing_code.clone(),
            display_name,
            allow_insecure_local_dev,
            certificate,
            previous_identity,
            PairingClaimant::Client,
        )
        .await
    })
}

/// Which kind of device a pairing-code claim is made for. It selects the
/// runtime's claim entry point; the role the device ends up with is the one
/// the runtime stored with the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairingClaimant {
    Client,
    ComputeWorker,
    PeerInstance,
}

impl PairingClaimant {
    const fn claim_path(self) -> &'static str {
        match self {
            Self::Client => "/api/v2/pairing/code/claim",
            Self::ComputeWorker => vibex_core::REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH,
            Self::PeerInstance => vibex_core::REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH,
        }
    }
}

/// Pair this process as a compute worker with a code the runtime minted for
/// one (`vibex-server pairing-code --compute-worker`).
///
/// The claim goes to the runtime's worker entry point, which refuses a code
/// minted for a phone, desktop, or terminal client with
/// `remote_pairing_role_mismatch` without consuming it. `pinned_certificate_der`
/// is the runtime's certificate when it serves its own (it arrives out of band
/// in the pairing link); `None` trusts the platform roots.
pub fn claim_compute_worker_pairing_code(
    base_url: impl Into<String>,
    pairing_code: impl Into<String>,
    display_name: impl Into<String>,
    allow_insecure_local_dev: bool,
    pinned_certificate_der: Option<Vec<u8>>,
    previous_identity: Option<ClientDeviceIdentity>,
) -> BackendFuture<'static, PairingCodeClientBundle> {
    let base_url = base_url.into();
    let pairing_code = pairing_code.into();
    let display_name = display_name.into();
    Box::pin(async move {
        complete_pairing_code_claim(
            base_url,
            pairing_code,
            display_name,
            allow_insecure_local_dev,
            pinned_certificate_der,
            previous_identity,
            PairingClaimant::ComputeWorker,
        )
        .await
    })
}

/// Pair this runtime as a `PeerInstance` with a code minted by another Vibex
/// runtime (`vibex-server pairing-code --peer-instance` or `vibex-server peer pair`).
///
/// The claim posts to `/api/v2/pairing/peer/claim`, which enforces that the
/// code was minted for `RemoteDeviceRole::PeerInstance` and rejects mismatched
/// roles without consuming the code.
pub fn claim_peer_instance_pairing_code(
    base_url: impl Into<String>,
    pairing_code: impl Into<String>,
    display_name: impl Into<String>,
    allow_insecure_local_dev: bool,
    pinned_certificate_der: Option<Vec<u8>>,
    previous_identity: Option<ClientDeviceIdentity>,
) -> BackendFuture<'static, PairingCodeClientBundle> {
    let base_url = base_url.into();
    let pairing_code = pairing_code.into();
    let display_name = display_name.into();
    Box::pin(async move {
        complete_pairing_code_claim(
            base_url,
            pairing_code,
            display_name,
            allow_insecure_local_dev,
            pinned_certificate_der,
            previous_identity,
            PairingClaimant::PeerInstance,
        )
        .await
    })
}

async fn complete_pairing_code_claim(
    base_url: String,
    pairing_code: String,
    display_name: String,
    allow_insecure_local_dev: bool,
    pinned_certificate_der: Option<Vec<u8>>,
    previous_identity: Option<ClientDeviceIdentity>,
    claimant: PairingClaimant,
) -> BackendResult<PairingCodeClientBundle> {
    let provisional = match previous_identity {
        Some(identity) => identity,
        None => ClientDeviceIdentity::generate(vibex_core::DeviceId::new())?,
    };
    let request = RemoteClaimPairingCodeRequest {
        pairing_code,
        display_name,
        public_key: Some(provisional.public_key_base64()),
    };
    let response = claim_pairing_code_at(
        base_url.clone(),
        claimant.claim_path(),
        request,
        allow_insecure_local_dev,
        pinned_certificate_der.clone(),
    )
    .await?;
    if response.device.status != vibex_core::RemoteDeviceStatus::Active
        || response.auth_token.trim().is_empty()
    {
        return Err(BackendError::failed(
            "remote_pairing_claim_response_invalid",
            "pairing code claim did not return an active device grant",
        ));
    }
    if response.device.public_key.as_deref() != Some(provisional.public_key_base64().as_str()) {
        return Err(BackendError::permission(
            "remote_client_identity_mismatch",
            "server returned a different client identity key",
        ));
    }
    let identity = ClientDeviceIdentity::from_private_key_base64(
        response.device.device_id.clone(),
        &provisional.private_key_base64(),
    )?;
    let base = Url::parse(&base_url)
        .map_err(|_| BackendError::failed("remote_url_invalid", "remote server URL is invalid"))?;
    // The identity probe runs through the same trust decision as the
    // claim: a pinned pairing must not read the server key over a channel
    // the pin does not cover.
    let info: RemoteGatewayInfo = http_json(
        remote_http_client_for_claim(&base, pinned_certificate_der.as_deref())?
            .get(endpoint_url(&base, "/api/v2/info")?),
    )
    .await?;
    let credential = RemoteCredentialRecord {
        server_url: base_url,
        auth: vibex_core::RemoteAuthProof {
            device_id: response.device.device_id.clone(),
            auth_token: response.auth_token.clone(),
        },
        device_identity_public_key: identity.public_key_base64(),
        server_identity_public_key: Some(info.server_identity_public_key.clone()),
    };
    Ok(PairingCodeClientBundle {
        response,
        identity,
        credential,
        server_id: info.server_id,
        server_kind: info.server_kind,
        server_display_name: info.server_display_name,
    })
}

/// Claim a short-lived pairing offer through the self-hosted Relay HTTP
/// compatibility bridge. The claim body is encrypted end-to-end with a fresh
/// authenticated Relay session, so the Relay only observes room/correlation
/// metadata and ciphertext.
#[allow(clippy::too_many_arguments)]
pub fn claim_pairing_offer_via_relay(
    relay_url: impl Into<String>,
    room_id: RelayRoomId,
    local_peer_id: RelayPeerId,
    pc_peer_id: RelayPeerId,
    pc_public_key: String,
    request: RemoteClaimPairingOfferRequest,
    identity: ClientDeviceIdentity,
    allow_insecure_local_dev: bool,
) -> BackendFuture<'static, RemoteClaimPairingOfferResponse> {
    let relay_url = relay_url.into();
    Box::pin(async move {
        if request.one_time_challenge.trim().is_empty()
            || request.claim_nonce.trim().is_empty()
            || request.device_identity_public_key != identity.public_key_base64()
            || pc_public_key.trim().is_empty()
            || local_peer_id == pc_peer_id
        {
            return Err(BackendError::failed(
                "remote_pairing_request_invalid",
                "Relay pairing claim identity, challenge, nonce, or route is invalid",
            ));
        }
        let base = validate_relay_pairing_url(&relay_url, allow_insecure_local_dev)?;
        let client = remote_http_client_for_url(&base)?;
        let endpoint = canonical_relay_endpoint(&base)?;
        let relay_keypair =
            RelayKeypair::from_private_key_base64url(&identity.private_key_base64())
                .map_err(BackendError::from)?;
        let relay_ephemeral = RelayKeypair::generate();
        let mut hello = RelayHandshakeHello::new(
            room_id.clone(),
            local_peer_id.clone(),
            relay_keypair.public_key_base64(),
        );
        hello.role = RelayPeerRole::Device;
        hello.endpoint = Some(endpoint.clone());
        hello.capabilities = vec!["relay_pairing_claim".to_string()];
        hello.crypto_suite = Some(RELAY_CRYPTO_SUITE_V2.to_string());
        hello.remote_device_id = Some(identity.device_id().clone());
        hello.remote_device_identity_public_key = Some(identity.public_key_base64());
        hello.ephemeral_public_key = Some(relay_ephemeral.public_key_base64());
        let hello_transcript = relay_handshake_transcript(
            hello.protocol_version,
            &endpoint,
            &room_id,
            None,
            &local_peer_id,
            &relay_keypair.public_key_base64(),
            &relay_ephemeral.public_key_base64(),
            &pc_peer_id,
            &pc_public_key,
            "",
            None,
            RelayCryptoSuite::DirectionalV2,
        )
        .map_err(BackendError::from)?;
        hello.ephemeral_proof = Some(
            relay_handshake_authentication_tag(&relay_keypair, &pc_public_key, &hello_transcript)
                .map_err(BackendError::from)?,
        );

        let pair_path = format!("/api/rooms/{}/pair", room_id.as_str());
        let ready_message: RelayControlMessage = http_json(
            client
                .post(endpoint_url(&base, &pair_path)?)
                .json(&RelayControlMessage::Hello(hello)),
        )
        .await
        .map_err(|error| upgrade_relay_error_for_url(&relay_url, error))?;
        let ready = match ready_message {
            RelayControlMessage::Ready(ready) => ready,
            RelayControlMessage::Error(error) => {
                return Err(map_relay_error_for_url(&relay_url, error));
            }
            _ => {
                return Err(BackendError::failed(
                    "relay_pairing_ready_invalid",
                    "Relay pairing bridge returned an unexpected handshake response",
                ));
            }
        };
        if ready.room_id != room_id
            || ready.peer_id != pc_peer_id
            || ready.public_key != pc_public_key
            || ready.transport_mode != RelayTransportMode::WebSocket
            || ready.crypto_suite.as_deref() != Some(RELAY_CRYPTO_SUITE_V2)
        {
            return Err(BackendError::permission(
                "relay_handshake_identity_mismatch",
                "Relay pairing Ready did not match the pinned PC route",
            ));
        }
        let pc_ephemeral_public_key = ready.ephemeral_public_key.clone().ok_or_else(|| {
            BackendError::permission(
                "relay_ephemeral_key_required",
                "Relay pairing Ready omitted the PC ephemeral key",
            )
        })?;
        // The PC binds the Ready transcript and its authentication proof to the
        // permission context it resolved for this device, so the pairing claim
        // must hash the same value. Passing `None` here made every first pairing
        // fail the transcript check as soon as the PC knew the device.
        let permission_context = ready.permission_context_hash.as_deref();
        let expected_hash = relay_transcript_hash_with_ephemeral(
            ready.protocol_version,
            &endpoint,
            &ready.room_id,
            &ready.session_id,
            &local_peer_id,
            &relay_keypair.public_key_base64(),
            &relay_ephemeral.public_key_base64(),
            &ready.peer_id,
            &ready.public_key,
            &pc_ephemeral_public_key,
            permission_context,
            RelayCryptoSuite::DirectionalV2,
        )
        .map_err(BackendError::from)?;
        if ready.transcript_hash.as_deref() != Some(expected_hash.as_str()) {
            return Err(BackendError::permission(
                "relay_handshake_transcript_mismatch",
                "Relay pairing transcript did not match the pinned route",
            ));
        }
        let ready_transcript = relay_handshake_transcript(
            ready.protocol_version,
            &endpoint,
            &ready.room_id,
            Some(&ready.session_id),
            &local_peer_id,
            &relay_keypair.public_key_base64(),
            &relay_ephemeral.public_key_base64(),
            &ready.peer_id,
            &ready.public_key,
            &pc_ephemeral_public_key,
            permission_context,
            RelayCryptoSuite::DirectionalV2,
        )
        .map_err(BackendError::from)?;
        verify_relay_handshake_authentication_tag(
            &relay_keypair,
            &ready.public_key,
            &ready_transcript,
            ready.ephemeral_proof.as_deref().ok_or_else(|| {
                BackendError::permission(
                    "relay_ephemeral_proof_required",
                    "Relay pairing Ready omitted the PC authentication proof",
                )
            })?,
        )
        .map_err(BackendError::from)?;
        let mut session = RelaySession::establish_with_ephemeral(
            &relay_ephemeral,
            &pc_ephemeral_public_key,
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id: ready.session_id,
                local_peer_id,
                remote_peer_id: pc_peer_id,
            },
            Some(&endpoint),
            &relay_keypair.public_key_base64(),
            &ready.public_key,
        )
        .map_err(BackendError::from)?;
        let correlation_id = CorrelationId::new();
        let request_id = request.offer_id.clone();
        let payload = serde_json::to_value(request).map_err(|_| {
            BackendError::failed(
                "remote_pairing_request_encode_failed",
                "Relay pairing claim could not be encoded",
            )
        })?;
        let frame = session
            .seal_json(
                RelayFrameKind::PairRequest,
                Some(correlation_id.clone()),
                payload,
            )
            .map_err(BackendError::from)?;
        let command_path = format!("/api/rooms/{}/command", room_id.as_str());
        let response: RelayControlMessage = http_json(
            client
                .post(endpoint_url(&base, &command_path)?)
                .json(&frame),
        )
        .await
        .map_err(|error| upgrade_relay_error_for_url(&relay_url, error))?;
        let response = match response {
            RelayControlMessage::Encrypted(frame) => frame,
            RelayControlMessage::Error(error) => {
                return Err(map_relay_error_for_url(&relay_url, error));
            }
            _ => {
                return Err(BackendError::failed(
                    "relay_pairing_response_invalid",
                    "Relay pairing bridge returned an unexpected claim response",
                ));
            }
        };
        if response.kind != RelayFrameKind::PairResponse
            || response.correlation_id.as_ref() != Some(&correlation_id)
        {
            return Err(BackendError::permission(
                "relay_pairing_response_invalid",
                "Relay pairing response metadata did not match the claim",
            ));
        }
        let opened = session.open_json(&response).map_err(BackendError::from)?;
        decode_relay_pairing_claim_response(
            opened.business_payload_json,
            &request_id,
            &correlation_id,
        )
    })
}

fn decode_relay_pairing_claim_response(
    value: JsonValue,
    request_id: &RequestId,
    correlation_id: &CorrelationId,
) -> BackendResult<RemoteClaimPairingOfferResponse> {
    let response: RemoteRpcResponseV2 = serde_json::from_value(value).map_err(|_| {
        BackendError::failed(
            "remote_pairing_claim_response_invalid",
            "Relay pairing response did not contain a valid result envelope",
        )
    })?;
    if &response.request_id != request_id
        || response.correlation_id.as_ref() != Some(correlation_id)
    {
        return Err(BackendError::permission(
            "relay_pairing_response_invalid",
            "Relay pairing response identity did not match the claim",
        ));
    }
    match (response.payload, response.error) {
        (Some(payload), None) => serde_json::from_value(payload).map_err(|_| {
            BackendError::failed(
                "remote_pairing_claim_response_invalid",
                "Relay pairing response did not contain a valid device grant",
            )
        }),
        (None, Some(protocol_error)) => {
            let mut error = BackendError::from(protocol_error.error);
            if error.kind == BackendErrorKind::Offline {
                error.kind = BackendErrorKind::Failed;
            }
            Err(error)
        }
        _ => Err(BackendError::failed(
            "remote_pairing_claim_response_invalid",
            "Relay pairing response must contain exactly one result",
        )),
    }
}

fn validate_relay_pairing_url(
    relay_url: &str,
    allow_insecure_local_dev: bool,
) -> BackendResult<Url> {
    let mut url = Url::parse(relay_url).map_err(|_| {
        BackendError::failed("relay_url_invalid", "self-hosted Relay URL is invalid")
    })?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(BackendError::failed(
            "relay_url_invalid",
            "self-hosted Relay URL must not contain credentials, query, or fragment",
        ));
    }
    let secure = matches!(url.scheme(), "https" | "wss");
    let loopback = url
        .host_str()
        .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"));
    if !secure && !(allow_insecure_local_dev && loopback) {
        return Err(BackendError::failed(
            "relay_secure_context_required",
            "self-hosted Relay pairing requires HTTPS outside loopback development",
        ));
    }
    match url.scheme() {
        "ws" => url.set_scheme("http"),
        "wss" => url.set_scheme("https"),
        "http" | "https" => Ok(()),
        _ => Err(()),
    }
    .map_err(|_| BackendError::failed("relay_url_invalid", "Relay URL scheme is invalid"))?;
    Ok(url)
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteInboundEvent {
    pub event: RemoteEventV2,
    pub decision: SyncDecision,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RemoteTransportEvent {
    Event(RemoteInboundEvent),
    Binary(RemoteBinaryFrame),
    Control(RemoteControlMessageV2),
    Closed,
}

pub trait RemoteTransport: BackendBound {
    fn state(&self) -> RemoteConnectionSnapshot;
    fn server_info(&self) -> Option<RemoteServerInfoV2>;
    fn gateway_info(&self) -> Option<RemoteGatewayInfo>;
    fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2>;
    fn disconnect(&self) -> BackendFuture<'_, ()>;
    /// Ask the peer whether it is up, without connecting, authenticating, or
    /// consuming anything the server hands out once.
    ///
    /// This is the question a client asks about a runtime it is *not* using:
    /// can this phone reach it right now? It is cheaper than `connect` and
    /// harmless to repeat, and it carries the same pinned server identity
    /// checks, so a host answering for another server counts as unreachable.
    ///
    /// The default refuses instead of answering: a transport whose only check
    /// is `connect` must not claim it probed.
    fn probe_online(&self) -> BackendFuture<'_, bool> {
        Box::pin(async {
            Err(BackendError::failed(
                "remote_probe_unsupported",
                "this transport has no reachability probe",
            ))
        })
    }
    fn request(&self, request: RemoteRpcRequestV2) -> BackendFuture<'_, RemoteRpcResponseV2>;
    fn subscribe(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2>;
    /// Replaces this connection's topic and session scope.
    ///
    /// The transport keeps the same socket; only what it forwards changes.
    /// Transports that cannot change scope keep the initial subscription by
    /// refusing the update.
    fn update_subscription(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
        self.subscribe(request)
    }
    fn attach(
        &self,
        request: RemoteAttachRequestV2,
    ) -> BackendFuture<'_, vibex_core::RemoteAttachmentAcceptedV2>;
    fn detach(&self, attachment_id: String) -> BackendFuture<'_, ()>;
    fn send_binary(&self, frame: RemoteBinaryFrame) -> BackendFuture<'_, ()>;
    fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>>;
    /// Domain/control event stream. Implementations may provide a dedicated
    /// queue so binary consumers cannot steal authoritative domain events.
    fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.next_event()
    }
    /// Binary stream. The default keeps compatibility with transports that
    /// expose one multiplexed queue; Direct uses a dedicated bounded queue.
    fn next_binary_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.next_event()
    }
    fn next_binary_event_for(
        &self,
        _stream_id: Option<String>,
    ) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.next_binary_event()
    }
    /// Dedicated Bot event stream (`channel = "bot"`). Kept separate from
    /// `next_domain_event` so the main shell event subscription and a Bot
    /// event subscription never steal each other's frames.
    fn next_bot_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async { Ok(None) })
    }
    fn heartbeat(&self) -> BackendFuture<'_, ()>;
    /// Runs a liveness heartbeat with a caller-specified timeout (used for
    /// fast foreground resume probes without shortening periodic idle budgets).
    fn heartbeat_with_timeout(&self, _timeout: Duration) -> BackendFuture<'_, ()> {
        self.heartbeat()
    }
    fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal);
    fn cursors(&self) -> Vec<RemoteStreamCursor>;
    fn seed_cursors(&self, _cursors: Vec<RemoteStreamCursor>) {}
    /// The timeline positions the next handshake asks a server with
    /// `event_replay_v1` to replay from, instead of resyncing the
    /// `agent_session` topic. A caller sets the sessions it holds windows of
    /// (usually the open one) before a reconnect; an empty list asks for no
    /// timeline replay. Transports without a handshake ignore it.
    fn set_replay_timelines(&self, _cursors: Vec<vibex_core::RemoteAgentTimelineCursor>) {}
    /// Hands a route transport the replay request of the transport that owns
    /// it (Auto), catalogue position included, for its next handshake only.
    fn seed_replay(&self, _replay: vibex_core::RemoteReplayCursors) {}
    fn clear_unknown_mutation(&self, _request_id: &RequestId) {}
    fn acknowledge_domain_resync(&self, _domain: &str, _generation: u64, _sequence: u64) {}
    fn set_device_rpc_handler(&self, _handler: Option<DeviceRpcHandler>) {}
    fn set_phone_frame_ack_handler(&self, _handler: Option<PhoneFrameAckHandler>) {}
    fn is_relay_route(&self) -> bool {
        false
    }
    /// Non-disruptively checks whether an active Relay connection can upgrade
    /// to a faster Direct (LAN / Tailnet) route without touching the live socket.
    fn can_upgrade_to_direct(&self) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }
    /// The RPC concurrency gate of this connection, shared by every backend
    /// built over this transport or a clone of it. `None` lets each backend
    /// keep its own gate.
    #[cfg(not(target_family = "wasm"))]
    fn rpc_gate(&self) -> Option<Arc<RemoteRpcGate>> {
        None
    }
    /// The session-catalogue mirror of this connection, shared by every backend
    /// built over this transport or a clone of it. `None` lets each backend
    /// keep its own.
    fn session_catalog(&self) -> Option<Arc<crate::SessionCatalogMirror>> {
        None
    }
    fn send_device_rpc_response(
        &self,
        _response: RemoteDeviceRpcResponseV2,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::failed(
                "remote_device_rpc_unsupported",
                "this transport does not support reverse device RPC responses",
            ))
        })
    }
    fn send_device_event(&self, _event: RemoteDeviceEventV2) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::failed(
                "remote_device_event_unsupported",
                "this transport does not support client-originated device events",
            ))
        })
    }
}

#[cfg(not(target_family = "wasm"))]
pub type DeviceRpcHandler = Arc<dyn Fn(RemoteDeviceRpcRequestV2) + Send + Sync>;
#[cfg(target_family = "wasm")]
pub type DeviceRpcHandler = std::rc::Rc<dyn Fn(RemoteDeviceRpcRequestV2)>;

#[cfg(not(target_family = "wasm"))]
pub type PhoneFrameAckHandler = Arc<dyn Fn(RemotePhoneFrameAckV2) + Send + Sync>;
#[cfg(target_family = "wasm")]
pub type PhoneFrameAckHandler = std::rc::Rc<dyn Fn(RemotePhoneFrameAckV2)>;

static EXTRA_CLIENT_CAPABILITIES: std::sync::OnceLock<Mutex<Vec<String>>> =
    std::sync::OnceLock::new();

/// Advertises or withdraws an optional client capability in future `RemoteHello`
/// handshakes (for example `android_vscreen.v1` on Android devices that enabled
/// virtual-screen control).
pub fn set_extra_client_capability(capability: &str, enabled: bool) {
    let lock = EXTRA_CLIENT_CAPABILITIES.get_or_init(|| Mutex::new(Vec::new()));
    let mut caps = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let already = caps.iter().any(|existing| existing == capability);
    if enabled && !already {
        caps.push(capability.to_string());
    } else if !enabled && already {
        caps.retain(|existing| existing != capability);
    }
}

/// A Direct hello's capabilities: the shared set plus `frame_deflate_v1`,
/// which only a Direct socket carries (the Relay compresses inside its
/// encryption).
fn direct_hello_capabilities(config: &RemoteClientConfig) -> Vec<String> {
    let mut capabilities = config.hello_capabilities();
    capabilities.push(vibex_core::REMOTE_CAPABILITY_FRAME_DEFLATE_V1.to_string());
    capabilities
}

pub fn extra_client_capabilities() -> Vec<String> {
    EXTRA_CLIENT_CAPABILITIES
        .get()
        .map(|lock| {
            lock.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        })
        .unwrap_or_default()
}

/// Client-side ceiling for simultaneously in-flight RPCs on one remote
/// connection. Kept below the gateway's default 32-slot limit, so the few
/// requests a client has already abandoned on a timeout and the gateway is
/// still finishing cannot push the connection over the gateway's limit.
#[cfg(not(target_family = "wasm"))]
pub const DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS: usize = 24;
// The gateway's default is 32 slots per connection; stay below it.
#[cfg(not(target_family = "wasm"))]
const _: () = assert!(DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS < 32);

/// Slots of `DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS` only priority RPCs may use, so
/// a burst of session reads can never starve the catalogue reads a client
/// needs to show anything at all.
#[cfg(not(target_family = "wasm"))]
pub const CLIENT_PRIORITY_RESERVED_RPCS: usize = 4;

/// Whether an RPC may use the slots reserved for priority work.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteRpcPriority {
    /// Ordinary reads and mutations.
    Normal,
    /// Catalogue and connection-critical reads (sessions, workspaces, runtime
    /// options, info) that a client needs before it can show anything.
    Critical,
}

/// The client half of the gateway's per-connection RPC limit.
///
/// One gate belongs to one connection (transport) and is shared by every
/// backend that talks over it, so several backends cannot together exceed
/// what the gateway allows one connection. Normal RPCs share
/// `max_in_flight - reserved` slots; critical RPCs may also take one of the
/// `reserved` slots, so they still run while normal work fills the rest.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub struct RemoteRpcGate {
    general: tokio::sync::Semaphore,
    reserved: tokio::sync::Semaphore,
}

#[cfg(not(target_family = "wasm"))]
impl Default for RemoteRpcGate {
    fn default() -> Self {
        Self::new(
            DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS,
            CLIENT_PRIORITY_RESERVED_RPCS,
        )
    }
}

#[cfg(not(target_family = "wasm"))]
impl RemoteRpcGate {
    pub fn new(max_in_flight: usize, reserved_for_critical: usize) -> Self {
        let max_in_flight = max_in_flight.max(1);
        let reserved = reserved_for_critical.min(max_in_flight - 1);
        Self {
            general: tokio::sync::Semaphore::new(max_in_flight - reserved),
            reserved: tokio::sync::Semaphore::new(reserved),
        }
    }

    /// Waits for a slot. `None` only if the gate was closed.
    pub async fn acquire(
        &self,
        priority: RemoteRpcPriority,
    ) -> Option<tokio::sync::SemaphorePermit<'_>> {
        match priority {
            RemoteRpcPriority::Normal => self.general.acquire().await.ok(),
            RemoteRpcPriority::Critical => {
                tokio::select! {
                    biased;
                    permit = self.general.acquire() => permit.ok(),
                    permit = self.reserved.acquire() => permit.ok(),
                }
            }
        }
    }

    /// Slots free right now, normal and reserved.
    pub fn available(&self) -> usize {
        self.general.available_permits() + self.reserved.available_permits()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingMutation {
    idempotency_key: String,
    unknown: bool,
}

#[cfg(not(target_family = "wasm"))]
type Shared<T> = Arc<T>;
#[cfg(target_family = "wasm")]
type Shared<T> = std::rc::Rc<T>;

type AsyncMutex<T> = futures_util::lock::Mutex<T>;

#[cfg(not(target_family = "wasm"))]
enum NativeSocketWriter {
    Upgraded(
        futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<reqwest::Upgraded>,
            tokio_tungstenite::tungstenite::Message,
        >,
    ),
    Pinned(
        futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
            tokio_tungstenite::tungstenite::Message,
        >,
    ),
}

#[cfg(not(target_family = "wasm"))]
impl NativeSocketWriter {
    async fn send(
        &mut self,
        message: tokio_tungstenite::tungstenite::Message,
    ) -> Result<(), tokio_tungstenite::tungstenite::Error> {
        match self {
            Self::Upgraded(sink) => sink.send(message).await,
            Self::Pinned(sink) => sink.send(message).await,
        }
    }

    async fn close(&mut self) -> Result<(), tokio_tungstenite::tungstenite::Error> {
        match self {
            Self::Upgraded(sink) => sink.close().await,
            Self::Pinned(sink) => sink.close().await,
        }
    }
}

#[cfg(target_family = "wasm")]
struct BrowserSocketWriter {
    socket: web_sys::WebSocket,
    _on_open: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
    _on_message: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::MessageEvent)>,
    _on_error: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
    _on_close: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::CloseEvent)>,
}

#[cfg(not(target_family = "wasm"))]
type SocketWriter = NativeSocketWriter;
#[cfg(target_family = "wasm")]
type SocketWriter = BrowserSocketWriter;

enum TransportSocketWriter {
    Direct {
        writer: SocketWriter,
        /// The gateway advertised `frame_deflate_v1`, so frames that carry
        /// no credential may go deflated.
        deflate: bool,
    },
    Relay {
        writer: SocketWriter,
        room_id: RelayRoomId,
        local_peer_id: RelayPeerId,
        remote_peer_id: RelayPeerId,
        session: Shared<AsyncMutex<RelaySession>>,
    },
}

struct TransportInner {
    writer: Shared<AsyncMutex<Option<TransportSocketWriter>>>,
    pending: Shared<Mutex<BTreeMap<String, oneshot::Sender<BackendResult<RemoteRpcResponseV2>>>>>,
    control_queue: Shared<Mutex<VecDeque<RemoteControlMessageV2>>>,
    control_waiters: Shared<Mutex<VecDeque<ControlWaiter>>>,
    events: Shared<Mutex<VecDeque<RemoteTransportEvent>>>,
    event_waiters: Shared<Mutex<VecDeque<oneshot::Sender<Option<RemoteTransportEvent>>>>>,
    binary_events: Shared<Mutex<VecDeque<RemoteTransportEvent>>>,
    binary_event_waiters: Shared<Mutex<VecDeque<BinaryEventWaiter>>>,
    bot_events: Shared<Mutex<VecDeque<RemoteTransportEvent>>>,
    bot_event_waiters: Shared<Mutex<VecDeque<oneshot::Sender<Option<RemoteTransportEvent>>>>>,
    device_rpc_handler: Shared<Mutex<Option<DeviceRpcHandler>>>,
    phone_frame_ack_handler: Shared<Mutex<Option<PhoneFrameAckHandler>>>,
    state: Shared<Mutex<RemoteConnectionSnapshot>>,
    sync: Shared<Mutex<DomainSyncEngine>>,
    server_info: Shared<Mutex<Option<RemoteServerInfoV2>>>,
    gateway_info: Shared<Mutex<Option<RemoteGatewayInfo>>>,
    seeded_gateway_info: Shared<Mutex<Option<RemoteGatewayInfo>>>,
    lifecycle: Shared<AsyncMutex<()>>,
    pending_mutations: Shared<Mutex<BTreeMap<String, PendingMutation>>>,
    event_queue_capacity: usize,
    binary_queue_capacity: usize,
    connection_generation: AtomicU64,
    control_waiter_generation: AtomicU64,
    reconnect_active: AtomicBool,
    /// Relay server policy probed from `/api/info` (`features.phoneLivePreview`).
    /// Always `true` on Direct connections and older Relay servers.
    relay_server_live_preview_allowed: AtomicBool,
    #[cfg(not(target_family = "wasm"))]
    rpc_gate: Arc<RemoteRpcGate>,
    session_catalog: Arc<crate::SessionCatalogMirror>,
    /// What the next handshake asks to replay (`event_replay_v1`). The
    /// catalogue position is set only by an owner that seeds it (Auto); this
    /// transport's own mirror answers otherwise.
    replay: Shared<Mutex<vibex_core::RemoteReplayCursors>>,
    /// Chunked answers being reassembled (`chunked_response_v1`).
    chunks: Shared<Mutex<crate::chunked::ChunkAssemblies>>,
}

impl TransportInner {
    /// Whether the connected server authenticates RPCs from the connection
    /// (`connection_auth_v1`), so requests may leave their proof out.
    fn connection_auth(&self) -> bool {
        self.server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(|info| {
                info.capabilities.iter().any(|capability| {
                    capability == vibex_core::REMOTE_CAPABILITY_CONNECTION_AUTH_V1
                })
            })
    }

    /// The `replay` field of a handshake subscription, or `None` for a server
    /// that does not replay: it would resync regardless, and an older one
    /// must never be sent a field it does not know.
    fn replay_request(&self, info: &RemoteServerInfoV2) -> Option<vibex_core::RemoteReplayCursors> {
        if !info
            .capabilities
            .iter()
            .any(|capability| capability == vibex_core::REMOTE_CAPABILITY_EVENT_REPLAY_V1)
        {
            return None;
        }
        let mut stored = self
            .replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let catalog = stored
            .catalog
            .take()
            .or_else(|| match self.session_catalog.cursor() {
                (Some(catalog_epoch), Some(revision)) => Some(vibex_core::RemoteCatalogCursor {
                    catalog_epoch,
                    revision,
                }),
                _ => None,
            });
        // Naming nothing asks for nothing: the server then resyncs exactly
        // as it does for a client without the capability.
        (!stored.timelines.is_empty() || catalog.is_some()).then(|| {
            vibex_core::RemoteReplayCursors {
                timelines: stored.timelines.clone(),
                catalog,
            }
        })
    }
}

#[derive(Debug)]
struct ControlWaiter {
    id: u64,
    kind: ControlWaitKind,
    sender: oneshot::Sender<BackendResult<RemoteControlMessageV2>>,
}

#[derive(Debug)]
struct BinaryEventWaiter {
    stream_id: Option<String>,
    sender: oneshot::Sender<Option<RemoteTransportEvent>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ControlWaitKind {
    Subscribe(String),
    Attach(String),
    Detach(String),
    Heartbeat(u64),
}

impl ControlWaitKind {
    fn matches(&self, control: &RemoteControlMessageV2) -> bool {
        match control {
            RemoteControlMessageV2::Subscribed(accepted) => {
                matches!(self, Self::Subscribe(id) if id == &accepted.subscription_id)
            }
            RemoteControlMessageV2::Attached(accepted) => {
                matches!(self, Self::Attach(id) if id == &accepted.attachment_id)
            }
            RemoteControlMessageV2::Detached(detached) => {
                matches!(self, Self::Detach(id) if id == &detached.attachment_id)
            }
            RemoteControlMessageV2::Pong(pong) => {
                matches!(self, Self::Heartbeat(nonce) if *nonce == pong.nonce)
            }
            // A resync response belongs to whichever control operation is
            // currently waiting, but never to a heartbeat waiter.
            RemoteControlMessageV2::ResyncRequired(_) => !matches!(self, Self::Heartbeat(_)),
            _ => false,
        }
    }
}

impl TransportInner {
    fn new(config: &RemoteClientConfig) -> Self {
        let mut sync = DomainSyncEngine::new(config.event_queue_capacity);
        sync.register_domains([
            "agent_session",
            "sidebar",
            "terminal",
            "file",
            "git",
            "provider",
            "device",
            "runtime",
            "scheduled",
            "automation",
        ]);
        sync.register_ephemeral_domain("agent_notification");
        sync.register_ephemeral_domain("bot");
        Self {
            writer: Shared::new(AsyncMutex::new(None)),
            pending: Shared::new(Mutex::new(BTreeMap::new())),
            control_queue: Shared::new(Mutex::new(VecDeque::new())),
            control_waiters: Shared::new(Mutex::new(VecDeque::new())),
            events: Shared::new(Mutex::new(VecDeque::new())),
            event_waiters: Shared::new(Mutex::new(VecDeque::new())),
            binary_events: Shared::new(Mutex::new(VecDeque::new())),
            binary_event_waiters: Shared::new(Mutex::new(VecDeque::new())),
            bot_events: Shared::new(Mutex::new(VecDeque::new())),
            bot_event_waiters: Shared::new(Mutex::new(VecDeque::new())),
            device_rpc_handler: Shared::new(Mutex::new(None)),
            phone_frame_ack_handler: Shared::new(Mutex::new(None)),
            state: Shared::new(Mutex::new(RemoteConnectionSnapshot::default())),
            sync: Shared::new(Mutex::new(sync)),
            server_info: Shared::new(Mutex::new(None)),
            gateway_info: Shared::new(Mutex::new(None)),
            seeded_gateway_info: Shared::new(Mutex::new(None)),
            lifecycle: Shared::new(AsyncMutex::new(())),
            pending_mutations: Shared::new(Mutex::new(BTreeMap::new())),
            event_queue_capacity: config.event_queue_capacity.max(1),
            binary_queue_capacity: config.binary_queue_capacity.max(1),
            connection_generation: AtomicU64::new(0),
            control_waiter_generation: AtomicU64::new(0),
            reconnect_active: AtomicBool::new(false),
            relay_server_live_preview_allowed: AtomicBool::new(true),
            #[cfg(not(target_family = "wasm"))]
            rpc_gate: Arc::new(RemoteRpcGate::default()),
            session_catalog: Arc::default(),
            replay: Shared::new(Mutex::new(Default::default())),
            chunks: Shared::new(Mutex::new(Default::default())),
        }
    }
}

struct ControlWaiterGuard {
    inner: Shared<TransportInner>,
    id: u64,
}

impl Drop for ControlWaiterGuard {
    fn drop(&mut self) {
        let mut waiters = self
            .inner
            .control_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        waiters.retain(|waiter| waiter.id != self.id);
    }
}

struct PendingRequestGuard {
    pending: Shared<Mutex<BTreeMap<String, oneshot::Sender<BackendResult<RemoteRpcResponseV2>>>>>,
    chunks: Shared<Mutex<crate::chunked::ChunkAssemblies>>,
    key: String,
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pending.remove(&self.key);
        drop(pending);
        // A request no longer waited for (answered, timed out, or
        // its caller gave up) keeps nothing of a chunked answer.
        let mut chunks = self
            .chunks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        chunks.remove(&self.key);
    }
}

struct ReconnectGuard<'a>(&'a AtomicBool);

impl Drop for ReconnectGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Debug)]
enum WireMessage {
    Text(String),
    Binary(Vec<u8>),
    #[cfg(not(target_family = "wasm"))]
    Ping(Vec<u8>),
    Closed,
}

#[derive(Clone)]
pub struct DirectWebSocketTransport {
    config: RemoteClientConfig,
    inner: Shared<TransportInner>,
}

impl fmt::Debug for DirectWebSocketTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DirectWebSocketTransport")
            .field("config", &self.config)
            .field("state", &self.state())
            .finish()
    }
}

impl DirectWebSocketTransport {
    pub fn new(config: RemoteClientConfig) -> BackendResult<Self> {
        config.validate()?;
        Ok(Self {
            inner: Shared::new(TransportInner::new(&config)),
            config,
        })
    }

    pub fn config(&self) -> &RemoteClientConfig {
        &self.config
    }

    /// Deterministic exponential backoff with bounded jitter.  The jitter is
    /// derived from the client id and attempt, so reconnect behavior remains
    /// testable without persisting another secret or introducing an
    /// unbounded timer.
    pub fn backoff_delay(&self, attempt: u32) -> Duration {
        let initial_ms = self.config.reconnect_initial.as_millis();
        let max_ms = self.config.reconnect_max.as_millis();
        let multiplier = 1u128.checked_shl(attempt.min(20)).unwrap_or(u128::MAX);
        let base = initial_ms.saturating_mul(multiplier).min(max_ms);
        let seed = sha2::Sha256::digest(format!("{}:{attempt}", self.config.client_id).as_bytes());
        let spread = u128::from(seed[0] % 41); // 0..40 percent
        let jittered = base
            .saturating_mul(80 + spread)
            .checked_div(100)
            .unwrap_or(base)
            .min(max_ms);
        Duration::from_millis(u64::try_from(jittered).unwrap_or(u64::MAX))
    }

    pub fn reconnect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
        Box::pin(async move {
            if self.inner.reconnect_active.swap(true, Ordering::AcqRel) {
                return Err(BackendError::loading(
                    "remote_reconnect_in_progress",
                    "a remote reconnect attempt is already in progress",
                ));
            }
            let _guard = ReconnectGuard(&self.inner.reconnect_active);
            if matches!(
                self.state().state,
                RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
            ) {
                return Err(BackendError::permission(
                    "remote_reconnect_forbidden",
                    "remote connection cannot reconnect after revocation or protocol incompatibility",
                ));
            }
            let mut last_error = None;
            for attempt in 0..=self.config.max_reconnect_attempts {
                if attempt > 0 {
                    let delay = self.backoff_delay(attempt - 1);
                    {
                        let mut state = self
                            .inner
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.reconnect_attempt = attempt;
                        state.next_retry_at_ms = Some(
                            unix_timestamp_ms()
                                + i64::try_from(delay.as_millis()).unwrap_or(i64::MAX),
                        );
                        state.transition(RemoteConnectionState::Reconnecting);
                    }
                    sleep_for(delay).await;
                }
                match self.connect_inner().await {
                    Ok(info) => return Ok(info),
                    Err(error) => {
                        {
                            let mut state = self
                                .inner
                                .state
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            state.record_error(&error);
                            if error.code == "remote_device_revoked" {
                                state.transition(RemoteConnectionState::Revoked);
                            } else if error.code.starts_with("remote_protocol") {
                                state.transition(RemoteConnectionState::Incompatible);
                            } else {
                                state.transition(RemoteConnectionState::Reconnecting);
                            }
                        }
                        if matches!(
                            error.code.as_str(),
                            "remote_device_revoked" | "remote_protocol_incompatible"
                        ) || error.code.starts_with("remote_protocol")
                        {
                            return Err(error);
                        }
                        last_error = Some(error);
                    }
                }
            }
            {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.transition(RemoteConnectionState::Offline);
            }
            Err(last_error.unwrap_or_else(|| {
                BackendError::offline("remote_reconnect_failed", "remote reconnect failed")
            }))
        })
    }

    pub fn probe(&self) -> BackendFuture<'_, RemoteGatewayInfo> {
        Box::pin(async move {
            match self.probe_inner().await {
                Ok(info) => Ok(info),
                Err(error) => {
                    let mut state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.record_error(&error);
                    if error.code == "remote_protocol_incompatible" {
                        state.transition(RemoteConnectionState::Incompatible);
                    } else {
                        state.transition(RemoteConnectionState::Offline);
                    }
                    Err(error)
                }
            }
        })
    }

    /// Probe the bounded Direct candidates used by Auto mode.  Each probe is
    /// limited to `/api/v2/info`, carries the paired server identity checks,
    /// and therefore cannot consume a pairing offer or rotate a device grant.
    pub fn probe_direct_candidates(
        &self,
        candidates: Vec<DirectCandidate>,
    ) -> BackendFuture<'_, Vec<CandidateProbeResult>> {
        Box::pin(async move {
            if candidates.is_empty() || candidates.len() > MAX_DIRECT_CANDIDATES {
                return Err(BackendError::failed(
                    "remote_candidate_count_invalid",
                    "Auto mode requires a non-empty bounded Direct candidate list",
                ));
            }
            set_state(&self.inner.state, RemoteConnectionState::Resolving, None);
            let probes = candidates.into_iter().map(|candidate| {
                let mut config = self.config.clone();
                config.base_url = candidate.url.clone();
                config.pinned_tls_certificate_der = candidate.tls_certificate_der.clone();
                async move {
                    // `Instant::now` is unavailable on wasm; measure probe
                    // latency with the host wall clock instead.
                    let started_ms = unix_timestamp_ms();
                    let transport = DirectWebSocketTransport::new(config)?;
                    let info = match timeout_future(DIRECT_CANDIDATE_PROBE_TIMEOUT, async move {
                        transport.probe_inner().await
                    })
                    .await
                    {
                        Some(result) => result?,
                        None => {
                            return Err(BackendError::offline(
                                "remote_candidate_probe_timeout",
                                "Direct candidate probe timed out",
                            ));
                        }
                    };
                    Ok(CandidateProbeResult {
                        candidate,
                        latency_ms: u32::try_from((unix_timestamp_ms() - started_ms).max(0))
                            .unwrap_or(u32::MAX),
                        info,
                    })
                }
            });
            let outcomes = futures_util::future::join_all(probes).await;
            let mut results = Vec::new();
            let mut explicit_error = None;
            let mut last_error = None;
            for outcome in outcomes {
                match outcome {
                    Ok(result) => results.push(result),
                    Err(error) => {
                        if matches!(
                            error.code.as_str(),
                            "remote_rate_limited"
                                | "remote_device_revoked"
                                | "remote_protocol_incompatible"
                                | "remote_server_identity_mismatch"
                        ) && explicit_error.is_none()
                        {
                            explicit_error = Some(error);
                        } else {
                            last_error = Some(error);
                        }
                    }
                }
            }
            if results.is_empty() {
                if let Some(error) = explicit_error {
                    return Err(error);
                }
                let detail = last_error
                    .map(|error| format!(" ({}: {})", error.code, error.message))
                    .unwrap_or_default();
                return Err(BackendError::offline(
                    "remote_candidates_unreachable",
                    format!("no Direct candidate passed the secure protocol probe{detail}"),
                ));
            }
            Ok(results)
        })
    }

    /// Probes all Direct candidates concurrently and returns the first one
    /// that passes the secure `/api/v2/info` check without waiting for dead
    /// or blackholed sibling candidates to time out.
    pub fn select_direct_candidate(
        &self,
        mut candidates: Vec<DirectCandidate>,
    ) -> BackendFuture<'_, CandidateProbeResult> {
        Box::pin(async move {
            if candidates.is_empty() || candidates.len() > MAX_DIRECT_CANDIDATES {
                return Err(BackendError::failed(
                    "remote_candidate_count_invalid",
                    "Auto mode requires a non-empty bounded Direct candidate list",
                ));
            }
            set_state(&self.inner.state, RemoteConnectionState::Resolving, None);
            candidates.sort_by_key(|candidate| candidate.priority);
            let mut probes = futures_util::stream::FuturesUnordered::new();
            for candidate in candidates {
                let mut config = self.config.clone();
                config.base_url = candidate.url.clone();
                config.pinned_tls_certificate_der = candidate.tls_certificate_der.clone();
                probes.push(async move {
                    let started_ms = unix_timestamp_ms();
                    let transport = DirectWebSocketTransport::new(config)?;
                    let info = match timeout_future(DIRECT_CANDIDATE_PROBE_TIMEOUT, async move {
                        transport.probe_inner().await
                    })
                    .await
                    {
                        Some(result) => result?,
                        None => {
                            return Err(BackendError::offline(
                                "remote_candidate_probe_timeout",
                                "Direct candidate probe timed out",
                            ));
                        }
                    };
                    Ok(CandidateProbeResult {
                        candidate,
                        latency_ms: u32::try_from((unix_timestamp_ms() - started_ms).max(0))
                            .unwrap_or(u32::MAX),
                        info,
                    })
                });
            }
            let mut explicit_error = None;
            let mut last_error = None;
            while let Some(outcome) = probes.next().await {
                match outcome {
                    Ok(result) => return Ok(result),
                    Err(error) => {
                        if matches!(
                            error.code.as_str(),
                            "remote_rate_limited"
                                | "remote_device_revoked"
                                | "remote_protocol_incompatible"
                                | "remote_server_identity_mismatch"
                        ) && explicit_error.is_none()
                        {
                            explicit_error = Some(error);
                        } else {
                            last_error = Some(error);
                        }
                    }
                }
            }
            if let Some(error) = explicit_error {
                return Err(error);
            }
            let detail = last_error
                .map(|error| format!(" ({}: {})", error.code, error.message))
                .unwrap_or_default();
            Err(BackendError::offline(
                "remote_candidates_unreachable",
                format!("no Direct candidate passed the secure protocol probe{detail}"),
            ))
        })
    }

    pub(crate) fn seed_gateway_info(&self, info: RemoteGatewayInfo) {
        *self
            .inner
            .seeded_gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(info.clone());
        *self
            .inner
            .gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(info);
    }

    pub fn mark_mutation_unknown(&self, request_id: &RequestId) {
        let mut pending = self
            .inner
            .pending_mutations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(record) = pending.get_mut(request_id.as_str()) {
            record.unknown = true;
        }
    }

    pub fn unknown_mutations(&self) -> Vec<String> {
        self.inner
            .pending_mutations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .filter(|value| value.unknown)
            .map(|value| value.idempotency_key.clone())
            .collect()
    }

    async fn probe_inner(&self) -> BackendResult<RemoteGatewayInfo> {
        let base = self.config.validate()?;
        let url = endpoint_url(&base, "api/v2/info")?;
        set_state(&self.inner.state, RemoteConnectionState::Probing, None);
        let info: RemoteGatewayInfo = http_json_with_timeout(
            remote_http_client_for_config(&self.config)?.get(url),
            HTTP_PROBE_TIMEOUT,
        )
        .await?;
        if self
            .config
            .expected_server_id
            .as_deref()
            .is_some_and(|expected| expected != info.server_id)
        {
            return Err(BackendError::failed(
                "remote_server_identity_mismatch",
                "remote server id does not match the paired server",
            ));
        }
        if let Some(expected) = self.config.expected_server_identity_public_key.as_deref()
            && expected != info.server_identity_public_key
        {
            return Err(BackendError::failed(
                "remote_server_identity_mismatch",
                "remote server identity key does not match the paired server",
            ));
        }
        if info
            .protocol_range
            .negotiate(RemoteProtocolVersionRange::v2())
            .is_none()
        {
            set_state(&self.inner.state, RemoteConnectionState::Incompatible, None);
            return Err(BackendError::unsupported(
                "remote_protocol_incompatible",
                "remote server does not support protocol v2",
            ));
        }
        *self
            .inner
            .gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(info.clone());
        Ok(info)
    }

    async fn connect_inner(&self) -> BackendResult<RemoteServerInfoV2> {
        let _guard = self.inner.lifecycle.lock().await;
        match self.state().state {
            RemoteConnectionState::Revoked => {
                return Err(BackendError::permission(
                    "remote_device_revoked",
                    "remote device access has been revoked",
                ));
            }
            RemoteConnectionState::Incompatible => {
                return Err(BackendError::unsupported(
                    "remote_protocol_incompatible",
                    "remote protocol version is incompatible",
                ));
            }
            _ => {}
        }
        if let Some(info) = self.server_info()
            && self.state().state == RemoteConnectionState::Online
        {
            return Ok(info);
        }
        let has_writer = self.inner.writer.lock().await.is_some();
        if has_writer {
            // Replacing a degraded/network-switched socket first resolves all
            // old in-flight RPCs as unknown.  They are never replayed onto the
            // new session implicitly.
            invalidate_connection(&self.inner).await;
        }
        let seeded_gateway = self
            .inner
            .seeded_gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let gateway = match seeded_gateway {
            Some(info) => info,
            None => self.probe_inner().await?,
        };
        let identity = self.config.device_identity.clone().ok_or_else(|| {
            BackendError::permission(
                "remote_client_identity_required",
                "a paired device identity is required for protocol v2",
            )
        })?;
        if identity.device_id() != &self.config.auth.device_id {
            return Err(BackendError::permission(
                "remote_client_identity_mismatch",
                "client identity does not match the authenticated device",
            ));
        }
        set_state(&self.inner.state, RemoteConnectionState::Connecting, None);
        let base = self.config.validate()?;
        let ticket_url = endpoint_url(&base, &gateway.ws_ticket_path)?;
        let ticket: RemoteWsTicketResponse = http_json(
            remote_http_client_for_config(&self.config)?
                .post(ticket_url)
                .json(&RemoteWsTicketRequest {
                    auth: self.config.auth.clone(),
                }),
        )
        .await?;

        let ws_url = websocket_endpoint(&base, &gateway.ws_path)?;
        let client_ephemeral = ephemeral_secret()?;
        let client_ephemeral_public =
            URL_SAFE_NO_PAD.encode(PublicKey::from(&client_ephemeral).as_bytes());
        let last_session_epoch = self.state().session_epoch;
        let cursors = self.cursors();
        let hello = RemoteHello {
            client_id: self.config.client_id.clone(),
            client_type: self.config.client_type,
            app_version: self.config.app_version.clone(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: identity.device_id().clone(),
            device_identity_public_key: identity.public_key_base64(),
            client_ephemeral_public_key: client_ephemeral_public,
            identity_proof: String::new(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: direct_hello_capabilities(&self.config),
            enabled_features: gateway.enabled_features.clone(),
            last_session_epoch,
            cursors,
        };
        let transcript = hello_transcript(
            &hello,
            &ticket.proof_challenge,
            &gateway.server_id,
            gateway.session_epoch,
        )?;
        let server_public = decode_public_key(
            &gateway.server_identity_public_key,
            "remote_server_identity_key_invalid",
        )?;
        let identity_shared = identity.private_secret().diffie_hellman(&server_public);
        if !identity_shared.was_contributory() {
            return Err(BackendError::permission(
                "remote_server_identity_key_invalid",
                "remote server identity key is not contributory",
            ));
        }
        let identity_key = derive_key(
            identity_shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )?;
        let identity_proof = authentication_tag(&identity_key, &transcript)?;
        let hello = RemoteHello {
            identity_proof: URL_SAFE_NO_PAD.encode(identity_proof),
            ..hello
        };

        let socket_queue_capacity = self
            .config
            .event_queue_capacity
            .saturating_add(self.config.binary_queue_capacity)
            .min(MAX_EVENT_QUEUE_CAPACITY.saturating_add(MAX_BINARY_QUEUE_CAPACITY));
        let (mut writer, mut reader) = open_socket(
            &ws_url,
            &ticket.subprotocol,
            socket_queue_capacity,
            self.config.pinned_tls_certificate_der.as_deref(),
        )
        .await?;
        send_socket_text(
            &mut writer,
            &serde_json::to_string(&RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Hello(hello.clone()),
            ))
            .map_err(|_| {
                BackendError::failed(
                    "remote_frame_encode_failed",
                    "remote JSON frame could not be encoded",
                )
            })?,
        )
        .await?;
        set_state(
            &self.inner.state,
            RemoteConnectionState::Authenticating,
            None,
        );
        let server_info = next_server_info(&mut reader).await?;
        if server_info.server_id != gateway.server_id
            || server_info.server_identity_public_key != gateway.server_identity_public_key
        {
            return Err(BackendError::permission(
                "remote_server_identity_mismatch",
                "server identity changed during WebSocket handshake",
            ));
        }
        let selected = RemoteProtocolVersionRange::v2()
            .negotiate(server_info.protocol_range)
            .ok_or_else(|| {
                set_state(&self.inner.state, RemoteConnectionState::Incompatible, None);
                BackendError::unsupported(
                    "remote_protocol_incompatible",
                    "remote server and client protocol ranges do not overlap",
                )
            })?;
        if selected != server_info.selected_protocol {
            return Err(BackendError::unsupported(
                "remote_protocol_selection_invalid",
                "remote server selected an unexpected protocol version",
            ));
        }
        verify_session_confirmation(&client_ephemeral, &server_info, &transcript)?;

        if self
            .state()
            .session_epoch
            .is_some_and(|epoch| epoch != server_info.session_epoch)
        {
            self.inner
                .sync
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reset_for_session_epoch();
        }

        let deflate = server_info
            .capabilities
            .iter()
            .any(|capability| capability == vibex_core::REMOTE_CAPABILITY_FRAME_DEFLATE_V1);
        install_socket(
            &self.inner,
            TransportSocketWriter::Direct { writer, deflate },
            reader,
        )
        .await;
        *self
            .inner
            .server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(server_info.clone());
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.session_epoch = Some(server_info.session_epoch);
            state.transition(RemoteConnectionState::Syncing);
        }
        // The handshake has to ask for catch-up from the position this client
        // last applied, but the events of this socket are numbered from 1.
        // Capture the cursors first, then rewind the one channel whose live
        // events carry their own authoritative payloads, so the resync this
        // handshake earns is followed by live events the client can apply
        // instead of reading them as duplicates of the previous connection.
        let cursors = self.cursors();
        {
            let mut sync = self
                .inner
                .sync
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            sync.rewind_connection_channel("agent_session");
            sync.rewind_connection_channel("agent_notification");
            sync.rewind_connection_channel("bot");
        }
        let replay = self.inner.replay_request(&server_info);
        let subscription = self
            .subscribe(RemoteSubscribeRequestV2 {
                subscription_id: format!("subscription_{}", self.config.client_id),
                topics: vec![
                    "agent_session".to_string(),
                    "agent_notification".to_string(),
                    "sidebar".to_string(),
                    "terminal".to_string(),
                    "file".to_string(),
                    "git".to_string(),
                    "provider".to_string(),
                    "device".to_string(),
                    "runtime".to_string(),
                    "scheduled".to_string(),
                    "automation".to_string(),
                    "bot".to_string(),
                ],
                session_ids: None,
                cursors,
                replay,
            })
            .await;
        let subscription = match subscription {
            Ok(subscription) => subscription,
            Err(error) => {
                invalidate_connection(&self.inner).await;
                return Err(error);
            }
        };
        for resync in subscription.resync_required {
            push_event(
                &self.inner,
                RemoteTransportEvent::Control(RemoteControlMessageV2::ResyncRequired(resync)),
            );
        }
        set_state(&self.inner.state, RemoteConnectionState::Online, None);
        Ok(server_info)
    }

    async fn disconnect_inner(&self) -> BackendResult<()> {
        let _guard = self.inner.lifecycle.lock().await;
        invalidate_connection(&self.inner).await;
        Ok(())
    }

    async fn request_inner(
        &self,
        request: RemoteRpcRequestV2,
    ) -> BackendResult<RemoteRpcResponseV2> {
        if self.state().state != RemoteConnectionState::Online {
            match self.state().state {
                RemoteConnectionState::Revoked => {
                    return Err(BackendError::permission(
                        "remote_device_revoked",
                        "remote device access has been revoked",
                    ));
                }
                RemoteConnectionState::Incompatible => {
                    return Err(BackendError::unsupported(
                        "remote_protocol_incompatible",
                        "remote protocol version is incompatible",
                    ));
                }
                _ => {}
            }
            self.connect_inner().await?;
        }
        let request_id = request.request_id.clone();
        let timeout_class = request.timeout_class;
        let key = request_id.as_str().to_string();
        if let Some(mutation) = request.mutation.as_ref()
            && (mutation.idempotency_key.trim().is_empty()
                || mutation.idempotency_key.len() > 128
                || mutation.idempotency_key.chars().any(char::is_control))
        {
            return Err(BackendError::failed(
                "remote_idempotency_key_invalid",
                "remote idempotency key must be non-empty and at most 128 bytes",
            ));
        }
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self
                .inner
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if pending.contains_key(&key) {
                return Err(BackendError::conflict(
                    "remote_request_id_duplicate",
                    "remote request id is already in flight",
                ));
            }
            pending.insert(key.clone(), sender);
        }
        let _pending_guard = PendingRequestGuard {
            pending: self.inner.pending.clone(),
            chunks: self.inner.chunks.clone(),
            key: key.clone(),
        };
        if let Some(mutation) = request.mutation.as_ref() {
            self.inner
                .pending_mutations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    request_id.as_str().to_string(),
                    PendingMutation {
                        idempotency_key: mutation.idempotency_key.clone(),
                        unknown: false,
                    },
                );
        }
        // A server that authenticates from the connection
        // (`connection_auth_v1`) gets the request without its proof, and then
        // one that carries nothing secret may be compressed. Decided before
        // the proof comes out: a request without it does not decode.
        let mut request = request;
        let connection_auth = self.inner.connection_auth();
        let compressible = connection_auth && request.compressible_without_auth();
        let stripped = connection_auth && request.strip_auth();
        let compressible = compressible && stripped;
        let send_result = self
            .send_json_marked(RemoteJsonMessageV2::RpcRequest(request), compressible)
            .await;
        if let Err(error) = send_result {
            self.inner
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&key);
            self.mark_mutation_unknown(&request_id);
            return Err(error);
        }
        let result = timeout_future(timeout_duration(timeout_class), receiver).await;
        match result {
            Some(Ok(result)) => {
                let result_unknown = matches!(
                    &result,
                    Err(error) if error.code == "remote_rpc_result_unknown"
                );
                if !result_unknown {
                    self.inner
                        .pending_mutations
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&key);
                }
                result
            }
            Some(Err(_)) => {
                self.inner
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&key);
                self.mark_mutation_unknown(&request_id);
                Err(BackendError::offline(
                    "remote_rpc_result_unknown",
                    "remote RPC result is unknown after the connection changed",
                )
                .with_recovery_hint("query the mutation result by idempotency key before retrying"))
            }
            None => {
                self.inner
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&key);
                self.mark_mutation_unknown(&request_id);
                Err(BackendError::failed(
                    "remote_rpc_timeout",
                    "remote RPC timed out without changing socket state",
                ))
            }
        }
    }

    async fn send_json(&self, message: RemoteJsonMessageV2) -> BackendResult<()> {
        let compressible = client_frame_compressible(&message);
        self.send_json_marked(message, compressible).await
    }

    /// Sends one JSON frame, compressed only if `compressible` (it carries
    /// no credential) and the route compresses.
    async fn send_json_marked(
        &self,
        message: RemoteJsonMessageV2,
        compressible: bool,
    ) -> BackendResult<()> {
        let result = {
            let mut writer = self.inner.writer.lock().await;
            let Some(writer) = writer.as_mut() else {
                return Err(BackendError::offline(
                    "remote_socket_down",
                    "remote WebSocket is not connected",
                ));
            };
            send_transport_json_marked(writer, &message, compressible).await
        };
        if let Err(error) = &result
            && error.kind == BackendErrorKind::Offline
        {
            invalidate_connection(&self.inner).await;
        }
        result
    }

    async fn register_control_waiter(
        &self,
        kind: ControlWaitKind,
    ) -> BackendResult<(
        u64,
        oneshot::Receiver<BackendResult<RemoteControlMessageV2>>,
    )> {
        let (sender, receiver) = oneshot::channel();
        let waiter_id = self
            .inner
            .control_waiter_generation
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1);
        {
            let mut queue = self
                .inner
                .control_queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(index) = queue.iter().position(|control| kind.matches(control)) {
                let _ = sender.send(Ok(queue
                    .remove(index)
                    .expect("control queue index was just found")));
                return Ok((waiter_id, receiver));
            }
            let mut waiters = self
                .inner
                .control_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Recheck the queue while both locks are held.  `dispatch_control`
            // uses the same queue -> waiter order, preventing a response from
            // landing between the first check and waiter registration.
            if let Some(index) = queue.iter().position(|control| kind.matches(control)) {
                let _ = sender.send(Ok(queue
                    .remove(index)
                    .expect("control queue index was just found")));
                return Ok((waiter_id, receiver));
            }
            if self.state().state == RemoteConnectionState::Offline {
                return Err(BackendError::offline(
                    "remote_socket_down",
                    "remote WebSocket is not connected",
                ));
            }
            waiters.push_back(ControlWaiter {
                id: waiter_id,
                kind,
                sender,
            });
        }
        Ok((waiter_id, receiver))
    }

    async fn send_and_wait_control(
        &self,
        kind: ControlWaitKind,
        message: RemoteJsonMessageV2,
    ) -> BackendResult<RemoteControlMessageV2> {
        self.send_and_wait_control_with_timeout(kind, message, HANDSHAKE_STEP_TIMEOUT)
            .await
    }

    async fn send_and_wait_control_with_timeout(
        &self,
        kind: ControlWaitKind,
        message: RemoteJsonMessageV2,
        timeout: Duration,
    ) -> BackendResult<RemoteControlMessageV2> {
        let (waiter_id, receiver) = self.register_control_waiter(kind).await?;
        let _guard = ControlWaiterGuard {
            inner: self.inner.clone(),
            id: waiter_id,
        };
        self.send_json(message).await?;
        match timeout_future(timeout, receiver).await {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err(BackendError::offline(
                "remote_socket_down",
                "remote WebSocket closed while waiting for control",
            )),
            None => Err(BackendError::offline(
                "remote_control_timeout",
                "remote control request timed out",
            )),
        }
    }

    async fn send_and_wait_control_unbounded(
        &self,
        kind: ControlWaitKind,
        message: RemoteJsonMessageV2,
    ) -> BackendResult<RemoteControlMessageV2> {
        let (waiter_id, receiver) = self.register_control_waiter(kind).await?;
        let _guard = ControlWaiterGuard {
            inner: self.inner.clone(),
            id: waiter_id,
        };
        self.send_json(message).await?;
        receiver.await.map_err(|_| {
            BackendError::offline(
                "remote_socket_down",
                "remote WebSocket closed while waiting for control",
            )
        })?
    }

    async fn next_event_inner(&self) -> BackendResult<Option<RemoteTransportEvent>> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut events = self
                .inner
                .events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(event) = events.pop_front() {
                return Ok(Some(event));
            }
            let mut waiters = self
                .inner
                .event_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Check the state while holding the waiter lock.  Disconnect
            // drains this same queue after publishing Offline, so a waiter
            // cannot be registered after the disconnect notification.
            if matches!(
                self.state().state,
                RemoteConnectionState::Offline
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            ) {
                return Ok(None);
            }
            waiters.push_back(sender);
        }
        receiver.await.map_err(|_| {
            BackendError::offline(
                "remote_socket_down",
                "remote WebSocket closed while waiting for an event",
            )
        })
    }

    async fn next_binary_event_inner(
        &self,
        stream_id: Option<String>,
    ) -> BackendResult<Option<RemoteTransportEvent>> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut events = self
                .inner
                .binary_events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(index) = events
                .iter()
                .position(|event| binary_event_matches(stream_id.as_deref(), event))
            {
                let event = events
                    .remove(index)
                    .expect("binary event index was just found");
                return Ok(Some(event));
            }
            let mut waiters = self
                .inner
                .binary_event_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(
                self.state().state,
                RemoteConnectionState::Offline
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            ) {
                return Ok(None);
            }
            waiters.push_back(BinaryEventWaiter { stream_id, sender });
        }
        receiver.await.map_err(|_| {
            BackendError::offline(
                "remote_socket_down",
                "remote WebSocket closed while waiting for a binary event",
            )
        })
    }

    async fn next_bot_event_inner(&self) -> BackendResult<Option<RemoteTransportEvent>> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut events = self
                .inner
                .bot_events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(event) = events.pop_front() {
                return Ok(Some(event));
            }
            let mut waiters = self
                .inner
                .bot_event_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(
                self.state().state,
                RemoteConnectionState::Offline
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            ) {
                return Ok(None);
            }
            waiters.push_back(sender);
        }
        receiver.await.map_err(|_| {
            BackendError::offline(
                "remote_socket_down",
                "remote WebSocket closed while waiting for a bot event",
            )
        })
    }
}

#[derive(Clone)]
pub struct RelayE2eeTransport {
    config: RelayClientConfig,
    inner: Shared<TransportInner>,
}

impl fmt::Debug for RelayE2eeTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RelayE2eeTransport")
            .field("config", &self.config)
            .field("state", &self.state())
            .finish()
    }
}

impl RelayE2eeTransport {
    pub fn new(config: RelayClientConfig) -> BackendResult<Self> {
        config.validate()?;
        Ok(Self {
            inner: Shared::new(TransportInner::new(&config.remote)),
            config,
        })
    }

    pub fn config(&self) -> &RelayClientConfig {
        &self.config
    }

    pub fn probe(&self) -> BackendFuture<'_, RelayEndpointInfo> {
        Box::pin(async move { self.probe_inner().await })
    }

    pub fn reconnect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
        Box::pin(async move {
            if self.inner.reconnect_active.swap(true, Ordering::AcqRel) {
                return Err(BackendError::loading(
                    "remote_reconnect_in_progress",
                    "a remote reconnect attempt is already in progress",
                ));
            }
            let _guard = ReconnectGuard(&self.inner.reconnect_active);
            let mut last_error = None;
            for attempt in 0..=self.config.remote.max_reconnect_attempts {
                if attempt > 0 {
                    let delay = relay_backoff_delay(&self.config.remote, attempt - 1);
                    {
                        let mut state = self
                            .inner
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.reconnect_attempt = attempt;
                        state.next_retry_at_ms = Some(
                            unix_timestamp_ms()
                                + i64::try_from(delay.as_millis()).unwrap_or(i64::MAX),
                        );
                        state.transition(RemoteConnectionState::Reconnecting);
                    }
                    sleep_for(delay).await;
                }
                match self.connect_inner().await {
                    Ok(info) => return Ok(info),
                    Err(error) => {
                        if matches!(
                            error.code.as_str(),
                            "remote_device_revoked" | "relay_session_revoked"
                        ) {
                            set_state(
                                &self.inner.state,
                                RemoteConnectionState::Revoked,
                                Some(&error),
                            );
                            return Err(error);
                        }
                        if error.code.contains("protocol") {
                            set_state(
                                &self.inner.state,
                                RemoteConnectionState::Incompatible,
                                Some(&error),
                            );
                            return Err(error);
                        }
                        if is_relay_refusal_no_retry_code(error.code.as_str()) {
                            set_state(
                                &self.inner.state,
                                RemoteConnectionState::Offline,
                                Some(&error),
                            );
                            return Err(error);
                        }
                        last_error = Some(error);
                    }
                }
            }
            set_state(
                &self.inner.state,
                RemoteConnectionState::Offline,
                last_error.as_ref(),
            );
            Err(last_error.unwrap_or_else(|| {
                BackendError::offline("relay_reconnect_failed", "Relay reconnect failed")
            }))
        })
    }

    async fn probe_inner(&self) -> BackendResult<RelayEndpointInfo> {
        let base = self.config.validate()?;
        let info: RelayEndpointInfo = http_json_with_timeout(
            remote_http_client_for_url(&base)?.get(endpoint_url(&base, "/api/info")?),
            HTTP_PROBE_TIMEOUT,
        )
        .await?;
        if info.protocol_version != vibex_core::RelayProtocolVersion::foundation() {
            return Err(BackendError::unsupported(
                "relay_protocol_incompatible",
                "the Relay protocol is incompatible",
            ));
        }
        if !info.features.device_websocket || !info.features.websocket_frames {
            return Err(BackendError::unsupported(
                "relay_websocket_transport_unavailable",
                "the Relay does not support full-duplex device WebSocket frames",
            ));
        }
        if info.traffic_quota.exceeded {
            return Err(relay_traffic_limit_error(&self.config.relay_url));
        }
        Ok(info)
    }

    async fn connect_inner(&self) -> BackendResult<RemoteServerInfoV2> {
        let _guard = self.inner.lifecycle.lock().await;
        if let Some(info) = self.server_info()
            && self.state().state == RemoteConnectionState::Online
        {
            return Ok(info);
        }
        if self.inner.writer.lock().await.is_some() {
            invalidate_connection(&self.inner).await;
        }
        let relay_info = self.probe_inner().await?;
        self.inner
            .relay_server_live_preview_allowed
            .store(relay_info.features.phone_live_preview, Ordering::Release);
        let identity = self.config.remote.device_identity.clone().ok_or_else(|| {
            BackendError::permission(
                "remote_client_identity_required",
                "a paired device identity is required for Relay transport",
            )
        })?;
        if identity.device_id() != &self.config.remote.auth.device_id {
            return Err(BackendError::permission(
                "remote_client_identity_mismatch",
                "client identity does not match the authenticated device",
            ));
        }
        set_state(&self.inner.state, RemoteConnectionState::Connecting, None);
        let base = self.config.validate()?;
        let endpoint = canonical_relay_endpoint(&base)?;
        let ws_url = websocket_endpoint(&base, "/ws")?;
        let relay_keypair =
            RelayKeypair::from_private_key_base64url(&identity.private_key_base64())
                .map_err(BackendError::from)?;
        let pc_public_key = self.config.pc_public_key.clone().ok_or_else(|| {
            BackendError::permission(
                "relay_pc_identity_required",
                "Relay candidate must pin the PC Relay public key",
            )
        })?;
        let relay_ephemeral = RelayKeypair::generate();
        // Use a fresh ephemeral Relay peer ID on each connection attempt so
        // reconnects after an abrupt proxy/VPN drop are never blocked by a
        // half-open TCP socket still registered under a persisted peer ID.
        let mut session_peer_id = RelayPeerId::new();
        while session_peer_id == self.config.pc_peer_id {
            session_peer_id = RelayPeerId::new();
        }
        let mut hello = RelayHandshakeHello::new(
            self.config.room_id.clone(),
            session_peer_id.clone(),
            relay_keypair.public_key_base64(),
        );
        hello.role = RelayPeerRole::Device;
        hello.endpoint = Some(endpoint.clone());
        hello.capabilities = vec![
            "remote_v2".to_string(),
            "server_events".to_string(),
            "remote_binary".to_string(),
            RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1.to_string(),
            RELAY_CAPABILITY_WS_PING_V1.to_string(),
            // This device opens binary plaintexts, so the desktop may send
            // terminal output and file chunks without base64.
            vibex_relay::RELAY_CAPABILITY_BINARY_V1.to_string(),
            // This device acknowledges what it reads, so the desktop may
            // window its sends instead of pacing them at half rate.
            vibex_core::REMOTE_CAPABILITY_FLOW_ACK_V1.to_string(),
        ];
        hello.crypto_suite = Some(RELAY_CRYPTO_SUITE_V2.to_string());
        hello.remote_device_id = Some(identity.device_id().clone());
        hello.remote_device_identity_public_key = Some(identity.public_key_base64());
        let hello_proof_transcript = relay_handshake_transcript(
            hello.protocol_version,
            &endpoint,
            &hello.room_id,
            None,
            &session_peer_id,
            &relay_keypair.public_key_base64(),
            &relay_ephemeral.public_key_base64(),
            &self.config.pc_peer_id,
            &pc_public_key,
            "",
            None,
            RelayCryptoSuite::DirectionalV2,
        )
        .map_err(BackendError::from)?;
        hello.ephemeral_public_key = Some(relay_ephemeral.public_key_base64());
        hello.ephemeral_proof = Some(
            relay_handshake_authentication_tag(
                &relay_keypair,
                &pc_public_key,
                &hello_proof_transcript,
            )
            .map_err(BackendError::from)?,
        );
        let queue_capacity = self
            .config
            .remote
            .event_queue_capacity
            .saturating_add(self.config.remote.binary_queue_capacity)
            .max(1);
        let (mut socket_writer, mut raw_reader) = open_socket(&ws_url, "", queue_capacity, None)
            .await
            .map_err(|error| upgrade_relay_error_for_url(&self.config.relay_url, error))?;
        let registration = serde_json::to_string(&RelayControlMessage::Hello(hello.clone()))
            .map_err(|_| {
                BackendError::failed(
                    "relay_registration_encode_failed",
                    "Relay registration frame could not be encoded",
                )
            })?;
        send_socket_text(&mut socket_writer, &registration).await?;
        let ready_message =
            next_relay_ready(&mut raw_reader, &self.config, &session_peer_id).await?;
        let RelayControlMessage::Ready(ready) = ready_message else {
            unreachable!();
        };
        if ready.transport_mode != RelayTransportMode::WebSocket
            || ready.crypto_suite.as_deref() != Some(RELAY_CRYPTO_SUITE_V2)
            || ready.public_key != pc_public_key
        {
            return Err(BackendError::permission(
                "relay_handshake_identity_mismatch",
                "Relay Ready did not match the pinned PC identity and v2 transport suite",
            ));
        }
        let pc_ephemeral_public_key = ready.ephemeral_public_key.clone().ok_or_else(|| {
            BackendError::permission(
                "relay_ephemeral_key_required",
                "Relay Ready omitted the PC ephemeral session key",
            )
        })?;
        let pc_ephemeral_proof = ready.ephemeral_proof.as_deref().ok_or_else(|| {
            BackendError::permission(
                "relay_ephemeral_proof_required",
                "Relay Ready omitted the PC ephemeral authentication proof",
            )
        })?;
        let proof_challenge = ready.proof_challenge.clone().ok_or_else(|| {
            BackendError::failed(
                "relay_remote_handshake_context_missing",
                "Relay Ready omitted the Remote v2 proof challenge",
            )
        })?;
        let session_epoch = ready.remote_session_epoch.ok_or_else(|| {
            BackendError::failed(
                "relay_remote_handshake_context_missing",
                "Relay Ready omitted the Remote v2 session epoch",
            )
        })?;
        let desktop_identity = ready.desktop_identity_public_key.clone().ok_or_else(|| {
            BackendError::failed(
                "relay_remote_handshake_context_missing",
                "Relay Ready omitted the desktop identity",
            )
        })?;
        if self
            .config
            .remote
            .expected_server_identity_public_key
            .as_deref()
            != Some(desktop_identity.as_str())
        {
            return Err(BackendError::permission(
                "remote_server_identity_mismatch",
                "Relay desktop identity does not match the paired server",
            ));
        }
        let permission_context_hash = ready.permission_context_hash.clone().ok_or_else(|| {
            BackendError::failed(
                "relay_remote_handshake_context_missing",
                "Relay Ready omitted the permission context",
            )
        })?;
        let expected_transcript = relay_transcript_hash_with_ephemeral(
            ready.protocol_version,
            &endpoint,
            &ready.room_id,
            &ready.session_id,
            &session_peer_id,
            &relay_keypair.public_key_base64(),
            &relay_ephemeral.public_key_base64(),
            &ready.peer_id,
            &ready.public_key,
            &pc_ephemeral_public_key,
            Some(&permission_context_hash),
            RelayCryptoSuite::DirectionalV2,
        )
        .map_err(BackendError::from)?;
        if ready.transcript_hash.as_deref() != Some(expected_transcript.as_str()) {
            return Err(BackendError::permission(
                "relay_handshake_transcript_mismatch",
                "Relay handshake transcript did not bind endpoint, identities, and permissions",
            ));
        }
        let ready_proof_transcript = relay_handshake_transcript(
            ready.protocol_version,
            &endpoint,
            &ready.room_id,
            Some(&ready.session_id),
            &session_peer_id,
            &relay_keypair.public_key_base64(),
            &relay_ephemeral.public_key_base64(),
            &ready.peer_id,
            &ready.public_key,
            &pc_ephemeral_public_key,
            Some(&permission_context_hash),
            RelayCryptoSuite::DirectionalV2,
        )
        .map_err(BackendError::from)?;
        verify_relay_handshake_authentication_tag(
            &relay_keypair,
            &ready.public_key,
            &ready_proof_transcript,
            pc_ephemeral_proof,
        )
        .map_err(BackendError::from)?;
        let session = RelaySession::establish_with_ephemeral(
            &relay_ephemeral,
            &pc_ephemeral_public_key,
            RelaySessionConfig {
                room_id: self.config.room_id.clone(),
                session_id: ready.session_id.clone(),
                local_peer_id: session_peer_id.clone(),
                remote_peer_id: ready.peer_id.clone(),
            },
            Some(&endpoint),
            &relay_keypair.public_key_base64(),
            &ready.public_key,
        )
        .map_err(BackendError::from)?;
        let session = Shared::new(AsyncMutex::new(session));
        let relay_reader = RelayReader {
            inner: raw_reader,
            relay_url: self.config.relay_url.clone(),
            room_id: self.config.room_id.clone(),
            local_peer_id: session_peer_id.clone(),
            remote_peer_id: self.config.pc_peer_id.clone(),
            session: session.clone(),
            flow: RelayFlowAck::new(self.inner.writer.clone(), session.clone()),
        };
        let client_ephemeral = ephemeral_secret()?;
        let client_ephemeral_public =
            URL_SAFE_NO_PAD.encode(PublicKey::from(&client_ephemeral).as_bytes());
        let mut remote_hello = RemoteHello {
            client_id: self.config.remote.client_id.clone(),
            client_type: self.config.remote.client_type,
            app_version: self.config.remote.app_version.clone(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: identity.device_id().clone(),
            device_identity_public_key: identity.public_key_base64(),
            client_ephemeral_public_key: client_ephemeral_public,
            identity_proof: String::new(),
            relay_auth: Some(self.config.remote.auth.clone()),
            transport_endpoint: Some(endpoint.clone()),
            permission_context_hash: Some(permission_context_hash),
            capabilities: self.config.remote.hello_capabilities(),
            enabled_features: Vec::new(),
            last_session_epoch: self.state().session_epoch,
            cursors: self.cursors(),
        };
        let transcript = hello_transcript(
            &remote_hello,
            &proof_challenge,
            self.config
                .remote
                .expected_server_id
                .as_deref()
                .ok_or_else(|| {
                    BackendError::permission(
                        "remote_server_identity_required",
                        "Relay transport requires a pinned desktop server id",
                    )
                })?,
            session_epoch,
        )?;
        let server_public =
            decode_public_key(&desktop_identity, "remote_server_identity_key_invalid")?;
        let identity_shared = identity.private_secret().diffie_hellman(&server_public);
        if !identity_shared.was_contributory() {
            return Err(BackendError::permission(
                "remote_server_identity_key_invalid",
                "desktop identity key is not contributory",
            ));
        }
        let identity_key = derive_key(
            identity_shared.as_bytes(),
            b"vibex.remote.v2.identity-proof",
            &transcript,
        )?;
        remote_hello.identity_proof =
            URL_SAFE_NO_PAD.encode(authentication_tag(&identity_key, &transcript)?);
        let writer = TransportSocketWriter::Relay {
            writer: socket_writer,
            room_id: self.config.room_id.clone(),
            local_peer_id: session_peer_id,
            remote_peer_id: self.config.pc_peer_id.clone(),
            session,
        };
        let mut writer = writer;
        send_transport_json(
            &mut writer,
            &RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(remote_hello)),
        )
        .await?;
        set_state(
            &self.inner.state,
            RemoteConnectionState::Authenticating,
            None,
        );
        let mut relay_reader = relay_reader;
        let server_info = next_server_info(&mut relay_reader).await?;
        if self.config.remote.expected_server_id.as_deref() != Some(server_info.server_id.as_str())
            || server_info.server_identity_public_key != desktop_identity
        {
            return Err(BackendError::permission(
                "remote_server_identity_mismatch",
                "Remote v2 server identity changed during Relay handshake",
            ));
        }
        verify_session_confirmation(&client_ephemeral, &server_info, &transcript)?;
        if self
            .state()
            .session_epoch
            .is_some_and(|epoch| epoch != server_info.session_epoch)
        {
            self.inner
                .sync
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reset_for_session_epoch();
        }
        let flow = relay_reader.flow.clone();
        // Uploads go as raw bytes only to a desktop that opens them.
        relay_reader.session.lock().await.set_binary_outbound(
            server_info
                .capabilities
                .iter()
                .any(|capability| capability == vibex_relay::RELAY_CAPABILITY_BINARY_V1),
        );
        install_socket(&self.inner, writer, relay_reader).await;
        // After the writer is installed, so the first acknowledgement has a
        // socket to go out on.
        flow.enable(&server_info.capabilities);
        *self
            .inner
            .server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(server_info.clone());
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.session_epoch = Some(server_info.session_epoch);
            state.transition(RemoteConnectionState::Syncing);
        }
        // Relay reuses this transport's inner state across sockets, so the
        // Agent timeline cursor must be rewound exactly as the Direct handshake
        // rewinds it: see `rewind_connection_channel`.
        let cursors = self.cursors();
        {
            let mut sync = self
                .inner
                .sync
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            sync.rewind_connection_channel("agent_session");
            sync.rewind_connection_channel("agent_notification");
            sync.rewind_connection_channel("bot");
        }
        let replay = self.inner.replay_request(&server_info);
        let subscription = self
            .subscribe(RemoteSubscribeRequestV2 {
                subscription_id: format!("subscription_{}", self.config.remote.client_id),
                topics: vec![
                    "agent_session".to_string(),
                    "agent_notification".to_string(),
                    "sidebar".to_string(),
                    "terminal".to_string(),
                    "file".to_string(),
                    "git".to_string(),
                    "provider".to_string(),
                    "device".to_string(),
                    "runtime".to_string(),
                    "scheduled".to_string(),
                    "automation".to_string(),
                    "bot".to_string(),
                ],
                session_ids: None,
                cursors,
                replay,
            })
            .await;
        let subscription = match subscription {
            Ok(subscription) => subscription,
            Err(error) => {
                invalidate_connection(&self.inner).await;
                return Err(error);
            }
        };
        for resync in subscription.resync_required {
            push_event(
                &self.inner,
                RemoteTransportEvent::Control(RemoteControlMessageV2::ResyncRequired(resync)),
            );
        }
        set_state(&self.inner.state, RemoteConnectionState::Online, None);
        let _ = relay_info;
        Ok(server_info)
    }
}

fn relay_backoff_delay(config: &RemoteClientConfig, attempt: u32) -> Duration {
    let initial_ms = config.reconnect_initial.as_millis();
    let max_ms = config.reconnect_max.as_millis();
    let multiplier = 1u128.checked_shl(attempt.min(20)).unwrap_or(u128::MAX);
    Duration::from_millis(
        u64::try_from(initial_ms.saturating_mul(multiplier).min(max_ms)).unwrap_or(u64::MAX),
    )
}

fn canonical_relay_endpoint(base: &Url) -> BackendResult<String> {
    let mut url = base.clone();
    match url.scheme() {
        "ws" => url.set_scheme("http"),
        "wss" => url.set_scheme("https"),
        "http" | "https" => Ok(()),
        _ => Err(()),
    }
    .map_err(|_| BackendError::failed("relay_url_invalid", "Relay URL scheme is invalid"))?;
    let path = url.path().trim_end_matches('/').to_string();
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string().trim_end_matches('/').to_string())
}

async fn next_relay_ready<R>(
    reader: &mut R,
    config: &RelayClientConfig,
    expected_local_peer_id: &RelayPeerId,
) -> BackendResult<RelayControlMessage>
where
    R: WireReader,
{
    loop {
        match next_wire_with_timeout(reader, HANDSHAKE_STEP_TIMEOUT, "relay_handshake_timeout")
            .await?
        {
            Some(WireMessage::Text(text)) => {
                if let Ok(peer) = serde_json::from_str::<RelayPeerMessage>(&text) {
                    if peer.room_id != config.room_id
                        || peer.sender_peer_id != config.pc_peer_id
                        || &peer.recipient_peer_id != expected_local_peer_id
                    {
                        return Err(BackendError::permission(
                            "relay_peer_route_mismatch",
                            "Relay Ready routing metadata did not match the candidate",
                        ));
                    }
                    match peer.message {
                        RelayControlMessage::Ready(ready) => {
                            if ready.room_id != config.room_id || ready.peer_id != config.pc_peer_id
                            {
                                return Err(BackendError::permission(
                                    "relay_handshake_identity_mismatch",
                                    "Relay Ready room or PC peer did not match",
                                ));
                            }
                            return Ok(RelayControlMessage::Ready(ready));
                        }
                        RelayControlMessage::Error(error) => {
                            return Err(map_relay_error_for_url(&config.relay_url, error));
                        }
                        _ => continue,
                    }
                }
                if let Ok(RelayControlMessage::Error(error)) =
                    serde_json::from_str::<RelayControlMessage>(&text)
                {
                    return Err(map_relay_error_for_url(&config.relay_url, error));
                }
            }
            #[cfg(not(target_family = "wasm"))]
            Some(WireMessage::Ping(_)) => continue,
            Some(WireMessage::Closed) | None => {
                return Err(BackendError::offline(
                    "relay_socket_closed",
                    "Relay WebSocket closed during handshake",
                ));
            }
            Some(WireMessage::Binary(_)) => {
                return Err(BackendError::failed(
                    "relay_handshake_binary_invalid",
                    "Relay sent binary data before Ready",
                ));
            }
        }
    }
}

impl RemoteTransport for DirectWebSocketTransport {
    #[cfg(not(target_family = "wasm"))]
    fn rpc_gate(&self) -> Option<Arc<RemoteRpcGate>> {
        Some(self.inner.rpc_gate.clone())
    }

    fn session_catalog(&self) -> Option<Arc<crate::SessionCatalogMirror>> {
        Some(self.inner.session_catalog.clone())
    }

    fn probe_online(&self) -> BackendFuture<'_, bool> {
        Box::pin(async move { self.probe().await.map(|_| true) })
    }

    fn state(&self) -> RemoteConnectionSnapshot {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn server_info(&self) -> Option<RemoteServerInfoV2> {
        self.inner
            .server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn gateway_info(&self) -> Option<RemoteGatewayInfo> {
        self.inner
            .gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
        Box::pin(async move {
            match self.connect_inner().await {
                Ok(info) => Ok(info),
                Err(error) => {
                    let mut state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.record_error(&error);
                    if error.code == "remote_device_revoked" {
                        state.transition(RemoteConnectionState::Revoked);
                    } else if error.code.starts_with("remote_protocol") {
                        state.transition(RemoteConnectionState::Incompatible);
                    } else {
                        state.transition(RemoteConnectionState::Offline);
                    }
                    Err(error)
                }
            }
        })
    }

    fn disconnect(&self) -> BackendFuture<'_, ()> {
        Box::pin(async move { self.disconnect_inner().await })
    }

    fn request(&self, request: RemoteRpcRequestV2) -> BackendFuture<'_, RemoteRpcResponseV2> {
        Box::pin(async move { self.request_inner(request).await })
    }

    fn subscribe(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
        Box::pin(async move {
            let subscription_id = request.subscription_id.clone();
            match self
                .send_and_wait_control(
                    ControlWaitKind::Subscribe(subscription_id),
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(request)),
                )
                .await?
            {
                RemoteControlMessageV2::Subscribed(accepted) => Ok(accepted),
                RemoteControlMessageV2::ResyncRequired(resync) => Err(BackendError::conflict(
                    "remote_resync_required",
                    resync.reason,
                )),
                _ => Err(BackendError::failed(
                    "remote_control_response_invalid",
                    "remote server returned an unexpected subscription response",
                )),
            }
        })
    }

    fn attach(
        &self,
        request: RemoteAttachRequestV2,
    ) -> BackendFuture<'_, RemoteAttachmentAcceptedV2> {
        Box::pin(async move {
            let attachment_id = request.attachment_id.clone();
            match self
                .send_and_wait_control(
                    ControlWaitKind::Attach(attachment_id),
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Attach(request)),
                )
                .await?
            {
                RemoteControlMessageV2::Attached(accepted) => Ok(accepted),
                RemoteControlMessageV2::ResyncRequired(resync) => Err(BackendError::conflict(
                    "remote_resync_required",
                    resync.reason,
                )),
                _ => Err(BackendError::failed(
                    "remote_control_response_invalid",
                    "remote server returned an unexpected attachment response",
                )),
            }
        })
    }

    fn detach(&self, attachment_id: String) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let waiter_attachment_id = attachment_id.clone();
            match self
                .send_and_wait_control(
                    ControlWaitKind::Detach(waiter_attachment_id),
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Detach(
                        vibex_core::RemoteDetachRequestV2 { attachment_id },
                    )),
                )
                .await?
            {
                RemoteControlMessageV2::Detached(_) => Ok(()),
                _ => Err(BackendError::failed(
                    "remote_control_response_invalid",
                    "remote server returned an unexpected detach response",
                )),
            }
        })
    }

    fn send_binary(&self, frame: RemoteBinaryFrame) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let encoded = frame.encode().map_err(BackendError::from)?;
            let result = {
                let mut writer = self.inner.writer.lock().await;
                let Some(writer) = writer.as_mut() else {
                    return Err(BackendError::offline(
                        "remote_socket_down",
                        "remote WebSocket is not connected",
                    ));
                };
                send_transport_binary(writer, encoded).await
            };
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                invalidate_connection(&self.inner).await;
            }
            result
        })
    }

    fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move { self.next_event_inner().await })
    }

    fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move { self.next_event_inner().await })
    }

    fn next_binary_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move { self.next_binary_event_inner(None).await })
    }

    fn next_binary_event_for(
        &self,
        stream_id: Option<String>,
    ) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move { self.next_binary_event_inner(stream_id).await })
    }

    fn next_bot_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move { self.next_bot_event_inner().await })
    }

    fn heartbeat(&self) -> BackendFuture<'_, ()> {
        self.heartbeat_with_timeout(HEARTBEAT_TIMEOUT)
    }

    fn heartbeat_with_timeout(&self, timeout: Duration) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let nonce = RequestId::new();
            let ping = RemotePing {
                nonce: nonce.as_str().bytes().fold(0u64, |value, byte| {
                    value.wrapping_mul(31).wrapping_add(u64::from(byte))
                }),
                sent_at_ms: unix_timestamp_ms(),
            };
            let ping_nonce = ping.nonce;
            let transport = self.clone();
            match timeout_future(timeout, async move {
                transport
                    .send_and_wait_control_unbounded(
                        ControlWaitKind::Heartbeat(ping_nonce),
                        RemoteJsonMessageV2::Control(RemoteControlMessageV2::Ping(ping)),
                    )
                    .await
            })
            .await
            {
                Some(Ok(RemoteControlMessageV2::Pong(_))) => Ok(()),
                Some(Ok(_)) => Err(BackendError::failed(
                    "remote_heartbeat_response_invalid",
                    "remote heartbeat returned an unexpected control frame",
                )),
                Some(Err(error)) => {
                    if error.kind == BackendErrorKind::Offline {
                        invalidate_connection(&self.inner).await;
                    }
                    Err(error)
                }
                None => {
                    invalidate_connection(&self.inner).await;
                    Err(BackendError::offline(
                        "remote_heartbeat_timeout",
                        "remote heartbeat did not receive a pong",
                    ))
                }
            }
        })
    }

    fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal) {
        let mut should_reconnect = false;
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match signal {
                RemoteLifecycleSignal::VisibilityChanged { visible } => {
                    if visible
                        && matches!(
                            state.state,
                            RemoteConnectionState::Offline | RemoteConnectionState::Degraded
                        )
                    {
                        state.transition(RemoteConnectionState::Reconnecting);
                        should_reconnect = true;
                    }
                }
                RemoteLifecycleSignal::AppResumed => {
                    if !matches!(
                        state.state,
                        RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                    ) {
                        state.transition(RemoteConnectionState::Reconnecting);
                        should_reconnect = true;
                    }
                }
                RemoteLifecycleSignal::NetworkChanged | RemoteLifecycleSignal::ComputerResumed => {
                    if !matches!(
                        state.state,
                        RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                    ) {
                        state.transition(RemoteConnectionState::Reconnecting);
                        should_reconnect = true;
                    }
                }
                RemoteLifecycleSignal::ComputerSuspended
                | RemoteLifecycleSignal::AppBackgrounded => {
                    if state.state == RemoteConnectionState::Online {
                        state.transition(RemoteConnectionState::Degraded);
                    }
                }
            }
        }
        if should_reconnect {
            let transport = self.clone();
            spawn_background(async move {
                let _ = transport.reconnect().await;
            });
        }
    }

    fn cursors(&self) -> Vec<RemoteStreamCursor> {
        self.inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cursors()
    }

    fn seed_cursors(&self, cursors: Vec<RemoteStreamCursor>) {
        self.inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .seed_cursors(&cursors);
    }

    fn set_replay_timelines(&self, cursors: Vec<vibex_core::RemoteAgentTimelineCursor>) {
        self.inner
            .replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .timelines = cursors;
    }

    fn seed_replay(&self, seeded: vibex_core::RemoteReplayCursors) {
        *self
            .inner
            .replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = seeded;
    }

    fn clear_unknown_mutation(&self, request_id: &RequestId) {
        self.inner
            .pending_mutations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(request_id.as_str());
    }

    fn acknowledge_domain_resync(&self, domain: &str, generation: u64, sequence: u64) {
        self.inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .acknowledge_resync(domain, generation, sequence);
    }

    fn set_device_rpc_handler(&self, handler: Option<DeviceRpcHandler>) {
        *self
            .inner
            .device_rpc_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler;
    }

    fn set_phone_frame_ack_handler(&self, handler: Option<PhoneFrameAckHandler>) {
        *self
            .inner
            .phone_frame_ack_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler;
    }

    fn send_device_rpc_response(
        &self,
        response: RemoteDeviceRpcResponseV2,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            self.send_json(RemoteJsonMessageV2::DeviceRpcResponse(response))
                .await
        })
    }

    fn send_device_event(&self, event: RemoteDeviceEventV2) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            self.send_json(RemoteJsonMessageV2::DeviceEvent(event))
                .await
        })
    }
}

impl RemoteTransport for RelayE2eeTransport {
    #[cfg(not(target_family = "wasm"))]
    fn rpc_gate(&self) -> Option<Arc<RemoteRpcGate>> {
        Some(self.inner.rpc_gate.clone())
    }

    fn session_catalog(&self) -> Option<Arc<crate::SessionCatalogMirror>> {
        Some(self.inner.session_catalog.clone())
    }

    fn probe_online(&self) -> BackendFuture<'_, bool> {
        Box::pin(async move { self.probe().await.map(|_| true) })
    }

    fn state(&self) -> RemoteConnectionSnapshot {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn server_info(&self) -> Option<RemoteServerInfoV2> {
        self.inner
            .server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn gateway_info(&self) -> Option<RemoteGatewayInfo> {
        self.inner
            .gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
        Box::pin(async move {
            match self.connect_inner().await {
                Ok(info) => Ok(info),
                Err(error) => {
                    let state = if matches!(
                        error.code.as_str(),
                        "remote_device_revoked" | "relay_session_revoked"
                    ) {
                        RemoteConnectionState::Revoked
                    } else if error.code.contains("protocol") {
                        RemoteConnectionState::Incompatible
                    } else {
                        RemoteConnectionState::Offline
                    };
                    set_state(&self.inner.state, state, Some(&error));
                    Err(error)
                }
            }
        })
    }

    fn disconnect(&self) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let _guard = self.inner.lifecycle.lock().await;
            invalidate_connection(&self.inner).await;
            Ok(())
        })
    }

    fn request(&self, request: RemoteRpcRequestV2) -> BackendFuture<'_, RemoteRpcResponseV2> {
        Box::pin(async move {
            if self.state().state != RemoteConnectionState::Online {
                match self.state().state {
                    RemoteConnectionState::Revoked => {
                        return Err(BackendError::permission(
                            "remote_device_revoked",
                            "remote device access has been revoked",
                        ));
                    }
                    RemoteConnectionState::Incompatible => {
                        return Err(BackendError::unsupported(
                            "remote_protocol_incompatible",
                            "remote protocol version is incompatible",
                        ));
                    }
                    _ => {}
                }
                self.connect().await?;
            }
            let direct = DirectWebSocketTransport {
                config: self.config.remote.clone(),
                inner: self.inner.clone(),
            };
            direct.request_inner(request).await
        })
    }

    fn subscribe(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move {
            let subscription_id = request.subscription_id.clone();
            match direct
                .send_and_wait_control(
                    ControlWaitKind::Subscribe(subscription_id),
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(request)),
                )
                .await?
            {
                RemoteControlMessageV2::Subscribed(accepted) => Ok(accepted),
                RemoteControlMessageV2::ResyncRequired(resync) => Err(BackendError::conflict(
                    "remote_resync_required",
                    resync.reason,
                )),
                _ => Err(BackendError::failed(
                    "remote_control_response_invalid",
                    "remote server returned an unexpected subscription response",
                )),
            }
        })
    }

    fn attach(
        &self,
        request: RemoteAttachRequestV2,
    ) -> BackendFuture<'_, RemoteAttachmentAcceptedV2> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move {
            let attachment_id = request.attachment_id.clone();
            match direct
                .send_and_wait_control(
                    ControlWaitKind::Attach(attachment_id),
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Attach(request)),
                )
                .await?
            {
                RemoteControlMessageV2::Attached(accepted) => Ok(accepted),
                RemoteControlMessageV2::ResyncRequired(resync) => Err(BackendError::conflict(
                    "remote_resync_required",
                    resync.reason,
                )),
                _ => Err(BackendError::failed(
                    "remote_control_response_invalid",
                    "remote server returned an unexpected attachment response",
                )),
            }
        })
    }

    fn detach(&self, attachment_id: String) -> BackendFuture<'_, ()> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move {
            let waiter_id = attachment_id.clone();
            match direct
                .send_and_wait_control(
                    ControlWaitKind::Detach(waiter_id),
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Detach(
                        vibex_core::RemoteDetachRequestV2 { attachment_id },
                    )),
                )
                .await?
            {
                RemoteControlMessageV2::Detached(_) => Ok(()),
                _ => Err(BackendError::failed(
                    "remote_control_response_invalid",
                    "remote server returned an unexpected detach response",
                )),
            }
        })
    }

    fn send_binary(&self, frame: RemoteBinaryFrame) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let encoded = frame.encode().map_err(BackendError::from)?;
            let result = {
                let mut writer = self.inner.writer.lock().await;
                let Some(writer) = writer.as_mut() else {
                    return Err(BackendError::offline(
                        "remote_socket_down",
                        "Relay WebSocket is not connected",
                    ));
                };
                send_transport_binary(writer, encoded).await
            };
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                invalidate_connection(&self.inner).await;
            }
            result
        })
    }

    fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move { direct.next_event_inner().await })
    }

    fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.next_event()
    }

    fn next_binary_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        self.next_binary_event_for(None)
    }

    fn next_binary_event_for(
        &self,
        stream_id: Option<String>,
    ) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move { direct.next_binary_event_inner(stream_id).await })
    }

    fn next_bot_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move { direct.next_bot_event_inner().await })
    }

    fn heartbeat(&self) -> BackendFuture<'_, ()> {
        self.heartbeat_with_timeout(HEARTBEAT_TIMEOUT)
    }

    fn heartbeat_with_timeout(&self, timeout: Duration) -> BackendFuture<'_, ()> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move {
            let nonce = RequestId::new().as_str().bytes().fold(0u64, |value, byte| {
                value.wrapping_mul(31).wrapping_add(u64::from(byte))
            });
            match timeout_future(timeout, async move {
                direct
                    .send_and_wait_control_unbounded(
                        ControlWaitKind::Heartbeat(nonce),
                        RemoteJsonMessageV2::Control(RemoteControlMessageV2::Ping(RemotePing {
                            nonce,
                            sent_at_ms: unix_timestamp_ms(),
                        })),
                    )
                    .await
            })
            .await
            {
                Some(Ok(RemoteControlMessageV2::Pong(_))) => Ok(()),
                Some(Ok(_)) => Err(BackendError::failed(
                    "remote_heartbeat_response_invalid",
                    "Relay heartbeat returned an unexpected control frame",
                )),
                Some(Err(error)) => {
                    if error.kind == BackendErrorKind::Offline {
                        invalidate_connection(&self.inner).await;
                    }
                    Err(error)
                }
                None => {
                    invalidate_connection(&self.inner).await;
                    Err(BackendError::offline(
                        "remote_heartbeat_timeout",
                        "Relay heartbeat did not receive a pong",
                    ))
                }
            }
        })
    }

    fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal) {
        let should_reconnect = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match signal {
                RemoteLifecycleSignal::ComputerSuspended
                | RemoteLifecycleSignal::AppBackgrounded
                | RemoteLifecycleSignal::VisibilityChanged { visible: false } => {
                    if state.state == RemoteConnectionState::Online {
                        state.transition(RemoteConnectionState::Degraded);
                    }
                    false
                }
                RemoteLifecycleSignal::NetworkChanged
                | RemoteLifecycleSignal::ComputerResumed
                | RemoteLifecycleSignal::AppResumed
                | RemoteLifecycleSignal::VisibilityChanged { visible: true } => {
                    if matches!(
                        state.state,
                        RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                    ) {
                        false
                    } else {
                        state.transition(RemoteConnectionState::Reconnecting);
                        true
                    }
                }
            }
        };
        if should_reconnect {
            let transport = self.clone();
            spawn_background(async move {
                let _ = transport.reconnect().await;
            });
        }
    }

    fn cursors(&self) -> Vec<RemoteStreamCursor> {
        self.inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cursors()
    }

    fn seed_cursors(&self, cursors: Vec<RemoteStreamCursor>) {
        self.inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .seed_cursors(&cursors);
    }

    fn set_replay_timelines(&self, cursors: Vec<vibex_core::RemoteAgentTimelineCursor>) {
        self.inner
            .replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .timelines = cursors;
    }

    fn seed_replay(&self, seeded: vibex_core::RemoteReplayCursors) {
        *self
            .inner
            .replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = seeded;
    }

    fn clear_unknown_mutation(&self, request_id: &RequestId) {
        self.inner
            .pending_mutations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(request_id.as_str());
    }

    fn acknowledge_domain_resync(&self, domain: &str, generation: u64, sequence: u64) {
        self.inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .acknowledge_resync(domain, generation, sequence);
    }

    fn set_device_rpc_handler(&self, handler: Option<DeviceRpcHandler>) {
        *self
            .inner
            .device_rpc_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler;
    }

    fn set_phone_frame_ack_handler(&self, handler: Option<PhoneFrameAckHandler>) {
        *self
            .inner
            .phone_frame_ack_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler;
    }

    fn is_relay_route(&self) -> bool {
        true
    }

    fn send_device_rpc_response(
        &self,
        response: RemoteDeviceRpcResponseV2,
    ) -> BackendFuture<'_, ()> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move {
            direct
                .send_json(RemoteJsonMessageV2::DeviceRpcResponse(response))
                .await
        })
    }

    fn send_device_event(&self, event: RemoteDeviceEventV2) -> BackendFuture<'_, ()> {
        let direct = DirectWebSocketTransport {
            config: self.config.remote.clone(),
            inner: self.inner.clone(),
        };
        Box::pin(async move {
            direct
                .send_json(RemoteJsonMessageV2::DeviceEvent(event))
                .await
        })
    }
}

fn set_state(
    cell: &Shared<Mutex<RemoteConnectionSnapshot>>,
    state: RemoteConnectionState,
    error: Option<&BackendError>,
) {
    let mut current = cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(error) = error {
        current.record_error(error);
    }
    current.transition(state);
}

fn endpoint_url(base: &Url, path: &str) -> BackendResult<Url> {
    let mut url = base.clone();
    match url.scheme() {
        "ws" => url.set_scheme("http").map_err(|_| {
            BackendError::failed("remote_url_invalid", "remote HTTP URL is invalid")
        })?,
        "wss" => url.set_scheme("https").map_err(|_| {
            BackendError::failed("remote_url_invalid", "remote HTTPS URL is invalid")
        })?,
        _ => {}
    }
    if path.starts_with('/') {
        url.set_path(path);
    } else {
        let base_path = url.path().trim_end_matches('/');
        let path = path.trim_matches('/');
        url.set_path(&format!("{base_path}/{path}"));
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

fn websocket_endpoint(base: &Url, path: &str) -> BackendResult<Url> {
    let mut url = endpoint_url(base, path)?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        "wss" => "wss",
        "ws" => "ws",
        _ => {
            return Err(BackendError::failed(
                "remote_url_invalid",
                "remote URL scheme is invalid",
            ));
        }
    };
    url.set_scheme(scheme).map_err(|_| {
        BackendError::failed("remote_url_invalid", "remote WebSocket URL is invalid")
    })?;
    Ok(url)
}

pub(crate) async fn http_json<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> BackendResult<T> {
    http_json_with_timeout(request, HTTP_REQUEST_TIMEOUT).await
}

async fn http_json_with_timeout<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> BackendResult<T> {
    #[cfg(not(target_family = "wasm"))]
    {
        with_runtime_context(http_json_inner(request, timeout)).await
    }
    #[cfg(target_family = "wasm")]
    {
        http_json_inner(request, timeout).await
    }
}

async fn http_json_inner<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> BackendResult<T> {
    let response = request.timeout(timeout).send().await.map_err(|error| {
        #[cfg(not(target_family = "wasm"))]
        let is_connect = error.is_connect();
        #[cfg(target_family = "wasm")]
        let is_connect = false;
        let code = if error.is_timeout() {
            "remote_http_timeout"
        } else if cfg!(target_family = "wasm") {
            "remote_browser_network_policy"
        } else if is_connect {
            #[cfg(target_family = "wasm")]
            {
                "remote_browser_network_policy"
            }
            #[cfg(not(target_family = "wasm"))]
            {
                "remote_http_unreachable"
            }
        } else {
            "remote_http_request_failed"
        };
        BackendError::offline(code, "remote HTTP request could not be completed")
    })?;
    let status = response.status();
    if !status.is_success() {
        let body = bounded_response_bytes(response)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        return Err(map_http_error(status.as_u16(), body));
    }
    let bytes = bounded_response_bytes(response).await.map_err(|_| {
        BackendError::failed(
            "remote_http_payload_too_large",
            "remote HTTP response exceeded the bounded JSON payload limit",
        )
    })?;
    serde_json::from_slice::<T>(&bytes).map_err(|_| {
        BackendError::failed(
            "remote_http_payload_invalid",
            "remote HTTP response payload is invalid",
        )
    })
}

async fn bounded_response_bytes(response: reqwest::Response) -> Result<Vec<u8>, ()> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_HTTP_JSON_BYTES as u64)
    {
        return Err(());
    }

    let mut bytes = Vec::new();
    #[cfg(not(target_family = "wasm"))]
    {
        let mut response = response;
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_JSON_BYTES {
                return Err(());
            }
            bytes.extend_from_slice(&chunk);
        }
    }
    #[cfg(target_family = "wasm")]
    {
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ())?;
            if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_JSON_BYTES {
                return Err(());
            }
            bytes.extend_from_slice(&chunk);
        }
    }
    Ok(bytes)
}

fn map_http_error(status: u16, body: Option<JsonValue>) -> BackendError {
    let response_kind = if status == 401 || status == 403 {
        BackendErrorKind::Permission
    } else if status == 409 {
        BackendErrorKind::Conflict
    } else {
        BackendErrorKind::Failed
    };
    if let Some(error) = body
        .as_ref()
        .and_then(|body| body.get("error"))
        .and_then(|error| serde_json::from_value::<VibexError>(error.clone()).ok())
    {
        let mut error = BackendError::from(error);
        if error.kind == BackendErrorKind::Offline && status < 500 {
            error.kind = response_kind;
        }
        return error;
    }
    if let Some(relay_error) = body
        .as_ref()
        .and_then(|body| serde_json::from_value::<RelayError>(body.clone()).ok())
    {
        return map_relay_error(relay_error);
    }
    BackendError::new(
        response_kind,
        format!("remote_http_status_{status}"),
        "remote HTTP request was rejected",
    )
}

fn decode_public_key(value: &str, code: &'static str) -> BackendResult<PublicKey> {
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| BackendError::failed(code, "remote X25519 public key is invalid"))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| BackendError::failed(code, "remote X25519 public key length is invalid"))?;
    Ok(PublicKey::from(bytes))
}

fn ephemeral_secret() -> BackendResult<StaticSecret> {
    #[cfg(not(target_family = "wasm"))]
    {
        Ok(StaticSecret::random_from_rng(rand_core::OsRng))
    }
    #[cfg(target_family = "wasm")]
    {
        let mut bytes = [0u8; 32];
        let crypto = web_sys::window()
            .and_then(|window| window.crypto().ok())
            .ok_or_else(|| {
                BackendError::failed(
                    "remote_ephemeral_randomness_unavailable",
                    "browser crypto is unavailable",
                )
            })?;
        crypto
            .get_random_values_with_u8_array(&mut bytes)
            .map_err(|_| {
                BackendError::failed(
                    "remote_ephemeral_randomness_failed",
                    "browser crypto failed",
                )
            })?;
        Ok(StaticSecret::from(bytes))
    }
}

fn hello_transcript(
    hello: &RemoteHello,
    proof_challenge: &str,
    server_id: &str,
    session_epoch: u64,
) -> BackendResult<Vec<u8>> {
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
        BackendError::failed(
            "remote_hello_transcript_invalid",
            "remote hello transcript could not be encoded",
        )
    })
}

fn derive_key(shared_secret: &[u8], label: &[u8], transcript: &[u8]) -> BackendResult<[u8; 32]> {
    let hkdf = Hkdf::<Sha256>::new(Some(label), shared_secret);
    let mut key = [0u8; 32];
    hkdf.expand(transcript, &mut key).map_err(|_| {
        BackendError::failed(
            "remote_session_key_derivation_failed",
            "remote session key derivation failed",
        )
    })?;
    Ok(key)
}

fn authentication_tag(key: &[u8], message: &[u8]) -> BackendResult<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| {
        BackendError::failed(
            "remote_identity_proof_setup_failed",
            "remote identity proof setup failed",
        )
    })?;
    mac.update(message);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn verify_session_confirmation(
    client_ephemeral: &StaticSecret,
    server_info: &RemoteServerInfoV2,
    transcript: &[u8],
) -> BackendResult<()> {
    let server_ephemeral = decode_public_key(
        &server_info.server_ephemeral_public_key,
        "remote_server_ephemeral_key_invalid",
    )?;
    let shared = client_ephemeral.diffie_hellman(&server_ephemeral);
    if !shared.was_contributory() {
        return Err(BackendError::failed(
            "remote_server_ephemeral_key_invalid",
            "remote server ephemeral key is invalid",
        ));
    }
    let key = derive_key(
        shared.as_bytes(),
        b"vibex.remote.v2.session-key",
        transcript,
    )?;
    let mut message = transcript.to_vec();
    message.extend_from_slice(server_ephemeral.as_bytes());
    let supplied = URL_SAFE_NO_PAD
        .decode(&server_info.session_key_confirmation)
        .map_err(|_| {
            BackendError::failed(
                "remote_session_confirmation_invalid",
                "remote session key confirmation is invalid",
            )
        })?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|_| {
        BackendError::failed(
            "remote_session_confirmation_invalid",
            "remote session key confirmation is invalid",
        )
    })?;
    mac.update(&message);
    mac.verify_slice(&supplied).map_err(|_| {
        BackendError::permission(
            "remote_session_confirmation_invalid",
            "remote session key confirmation did not match",
        )
    })
}

async fn next_wire_with_timeout<R>(
    reader: &mut R,
    duration: Duration,
    timeout_code: &'static str,
) -> BackendResult<Option<WireMessage>>
where
    R: WireReader,
{
    #[cfg(not(target_family = "wasm"))]
    {
        match with_runtime_context(async move {
            tokio::time::timeout(duration, reader.next_wire()).await
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(BackendError::offline(
                timeout_code,
                "remote handshake timed out waiting for peer response",
            )),
        }
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (duration, timeout_code);
        reader.next_wire().await
    }
}

/// The error a close sent in place of `server_info` stands for, when it is one
/// retrying cannot fix. Anything else keeps the historical
/// `remote_socket_closed`, which callers treat as transient.
///
/// A runtime refuses a hello for good either because the device was revoked or
/// because the hello's client type disagrees with the role the device was
/// paired with (`PolicyViolation` that must not be retried). Without this the
/// two read as a dropped socket and a headless caller retries forever.
fn handshake_close_error(reason: &RemoteCloseReason) -> Option<BackendError> {
    match (reason.code, reason.retry) {
        (RemoteCloseCode::DeviceRevoked, _) => Some(BackendError::permission(
            "remote_device_revoked",
            reason.message.clone(),
        )),
        (RemoteCloseCode::PolicyViolation, RemoteRetryClass::Never) => Some(
            BackendError::permission("remote_handshake_refused", reason.message.clone()),
        ),
        _ => None,
    }
}

async fn next_server_info<R>(reader: &mut R) -> BackendResult<RemoteServerInfoV2>
where
    R: WireReader,
{
    let mut last_close_reason: Option<RemoteCloseReason> = None;
    loop {
        match next_wire_with_timeout(reader, HANDSHAKE_STEP_TIMEOUT, "remote_handshake_timeout")
            .await?
        {
            Some(WireMessage::Text(text)) => {
                let message: RemoteJsonMessageV2 =
                    serde_json::from_str(&text).map_err(|error| {
                        BackendError::failed(
                            "remote_frame_invalid",
                            format!("remote handshake frame is invalid: {error}"),
                        )
                    })?;
                match message {
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::ServerInfo(info)) => {
                        return Ok(info);
                    }
                    RemoteJsonMessageV2::Control(RemoteControlMessageV2::Close(reason)) => {
                        if let Some(error) = handshake_close_error(&reason) {
                            return Err(error);
                        }
                        last_close_reason = Some(reason);
                    }
                    _ => {}
                }
            }
            #[cfg(not(target_family = "wasm"))]
            Some(WireMessage::Ping(_)) => continue,
            Some(WireMessage::Closed) | None => {
                let message = match last_close_reason {
                    Some(reason) if !reason.message.trim().is_empty() => format!(
                        "remote WebSocket closed during handshake ({})",
                        reason.message.trim()
                    ),
                    _ => "remote WebSocket closed during handshake".to_string(),
                };
                return Err(BackendError::offline("remote_socket_closed", message));
            }
            Some(WireMessage::Binary(_)) => {
                return Err(BackendError::failed(
                    "remote_handshake_binary_invalid",
                    "remote server sent binary data before server_info",
                ));
            }
        }
    }
}

#[cfg(not(target_family = "wasm"))]
trait WireReader: Send {
    fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>>;
}

#[cfg(target_family = "wasm")]
trait WireReader {
    fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>>;
}

#[cfg(not(target_family = "wasm"))]
enum NativeReader {
    Upgraded(
        futures_util::stream::SplitStream<tokio_tungstenite::WebSocketStream<reqwest::Upgraded>>,
    ),
    Pinned(
        futures_util::stream::SplitStream<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
        >,
    ),
}

#[cfg(not(target_family = "wasm"))]
impl NativeReader {
    async fn next(
        &mut self,
    ) -> Option<
        Result<tokio_tungstenite::tungstenite::Message, tokio_tungstenite::tungstenite::Error>,
    > {
        match self {
            Self::Upgraded(stream) => stream.next().await,
            Self::Pinned(stream) => stream.next().await,
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl WireReader for NativeReader {
    fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>> {
        Box::pin(async move {
            loop {
                match self.next().await {
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text))) => {
                        return Ok(Some(WireMessage::Text(text.to_string())));
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(bytes))) => {
                        return Ok(Some(WireMessage::Binary(bytes.to_vec())));
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(payload))) => {
                        return Ok(Some(WireMessage::Ping(payload.to_vec())));
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) | None => {
                        return Ok(Some(WireMessage::Closed));
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Pong(_)))
                    | Some(Ok(tokio_tungstenite::tungstenite::Message::Frame(_))) => continue,
                    Some(Err(error)) => {
                        return Err(BackendError::offline(
                            "remote_socket_read_failed",
                            format!("remote WebSocket read failed: {error}"),
                        ));
                    }
                }
            }
        })
    }
}

#[cfg(target_family = "wasm")]
struct BrowserReader {
    receiver: mpsc::Receiver<WireMessage>,
}

#[cfg(target_family = "wasm")]
impl WireReader for BrowserReader {
    fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>> {
        Box::pin(async move { Ok(self.receiver.next().await) })
    }
}

struct RelayReader<R> {
    inner: R,
    relay_url: String,
    room_id: RelayRoomId,
    local_peer_id: RelayPeerId,
    remote_peer_id: RelayPeerId,
    session: Shared<AsyncMutex<RelaySession>>,
    flow: Shared<RelayFlowAck>,
}

impl<R> Drop for RelayReader<R> {
    fn drop(&mut self) {
        self.flow.close();
    }
}

/// Milliseconds on a clock that never goes backwards, for the
/// acknowledgement timer: a deadline measured on the wall clock would hold
/// acknowledgements (and the desktop's flow window with them) for as long as
/// a backwards step (NTP, a laptop waking) lasted.
#[cfg(not(target_family = "wasm"))]
fn monotonic_ms() -> i64 {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let origin = ORIGIN.get_or_init(std::time::Instant::now);
    i64::try_from(origin.elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// `Instant` is unavailable on wasm: the wall clock's forward steps are
/// accumulated and its backward steps ignored, which keeps the clock from
/// ever going back (a forward jump only acknowledges early).
#[cfg(target_family = "wasm")]
fn monotonic_ms() -> i64 {
    static CLOCK: Mutex<(i64, i64)> = Mutex::new((0, 0));
    let wall = unix_timestamp_ms();
    let mut clock = CLOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (last_wall, elapsed) = &mut *clock;
    if *last_wall != 0 && wall > *last_wall {
        *elapsed = elapsed.saturating_add(wall - *last_wall);
    }
    *last_wall = wall;
    *elapsed
}

/// The receiver side of `flow_ack_v1` on one Relay session.
///
/// Every frame opened on the session is counted from the first one, but
/// acknowledgements go out only once the desktop's `ServerInfo` advertised
/// `flow_ack_v1`: an older desktop rejects the control frame, and a rejected
/// frame ends the session. The first acknowledgement then covers the
/// handshake too. An acknowledgement is sealed and sent on the writer only
/// while that writer still belongs to this session; a reconnect starts a new
/// counter space and a new tracker.
struct RelayFlowAck {
    state: Mutex<RelayFlowAckState>,
    writer: Shared<AsyncMutex<Option<TransportSocketWriter>>>,
    session: Shared<AsyncMutex<RelaySession>>,
}

#[derive(Default)]
struct RelayFlowAckState {
    tracker: vibex_core::RemoteFlowAckTracker,
    enabled: bool,
    closed: bool,
    timer_armed: bool,
}

impl RelayFlowAck {
    fn new(
        writer: Shared<AsyncMutex<Option<TransportSocketWriter>>>,
        session: Shared<AsyncMutex<RelaySession>>,
    ) -> Shared<Self> {
        Shared::new(Self {
            state: Mutex::new(RelayFlowAckState::default()),
            writer,
            session,
        })
    }

    /// Turns acknowledgements on when the desktop advertised `flow_ack_v1`.
    fn enable(self: &Shared<Self>, server_capabilities: &[String]) {
        let supported = server_capabilities
            .iter()
            .any(|capability| capability == vibex_core::REMOTE_CAPABILITY_FLOW_ACK_V1);
        if !supported {
            return;
        }
        let (ack, arm) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.enabled = true;
            // The handshake's frames may already be owed one.
            let ack = state.tracker.due(monotonic_ms());
            let arm = state.tracker.deadline_ms().is_some()
                && !std::mem::replace(&mut state.timer_armed, true);
            (ack, arm)
        };
        if let Some(ack) = ack {
            self.spawn_send(ack);
        }
        if arm {
            self.spawn_timer();
        }
    }

    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .closed = true;
    }

    /// Records one opened frame and sends whatever acknowledgement is due.
    fn on_frame(self: &Shared<Self>, counter: u64, bytes: usize) {
        let now_ms = monotonic_ms();
        let (ack, arm) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state
                .tracker
                .observe(counter, u64::try_from(bytes).unwrap_or(u64::MAX), now_ms);
            if !state.enabled {
                // Held until the desktop says it understands them.
                return;
            }
            let ack = state.tracker.due(now_ms);
            let arm = ack.is_none() && !std::mem::replace(&mut state.timer_armed, true);
            (ack, arm)
        };
        if let Some(ack) = ack {
            self.spawn_send(ack);
        }
        if arm {
            self.spawn_timer();
        }
    }

    /// Sends the time-based acknowledgement for frames that arrived too
    /// slowly to cross a threshold, so a sender waiting on its window is
    /// never left holding the last few frames.
    fn spawn_timer(self: &Shared<Self>) {
        let flow = self.clone();
        spawn_background(async move {
            loop {
                let wait_ms = {
                    let mut state = flow
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let deadline = state.tracker.deadline_ms();
                    let Some(deadline) = deadline.filter(|_| !state.closed) else {
                        state.timer_armed = false;
                        return;
                    };
                    deadline.saturating_sub(monotonic_ms())
                };
                if wait_ms > 0 {
                    sleep_for(Duration::from_millis(u64::try_from(wait_ms).unwrap_or(0))).await;
                    continue;
                }
                let ack = flow
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .tracker
                    .due(monotonic_ms());
                if let Some(ack) = ack {
                    flow.send(ack).await;
                }
            }
        });
    }

    fn spawn_send(self: &Shared<Self>, ack: vibex_core::RemoteFlowAckV1) {
        let flow = self.clone();
        spawn_background(async move { flow.send(ack).await });
    }

    async fn send(&self, ack: vibex_core::RemoteFlowAckV1) {
        if self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .closed
        {
            return;
        }
        let mut writer = self.writer.lock().await;
        let Some(writer) = writer.as_mut() else {
            return;
        };
        let same_session = match &*writer {
            TransportSocketWriter::Relay { session, .. } => Shared::ptr_eq(session, &self.session),
            TransportSocketWriter::Direct { .. } => false,
        };
        if !same_session {
            return;
        }
        // A failed send surfaces on the reader as a closed socket.
        let _ = send_transport_json(
            writer,
            &RemoteJsonMessageV2::Control(RemoteControlMessageV2::FlowAck(ack)),
        )
        .await;
    }
}

impl<R> WireReader for RelayReader<R>
where
    R: WireReader,
{
    fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>> {
        Box::pin(async move {
            loop {
                match self.inner.next_wire().await? {
                    Some(WireMessage::Text(text)) => {
                        if text.is_empty() {
                            continue;
                        }
                        let peer: RelayPeerMessage = match serde_json::from_str(&text) {
                            Ok(peer) => peer,
                            Err(error) => {
                                if let Ok(RelayControlMessage::Error(relay_error)) =
                                    serde_json::from_str::<RelayControlMessage>(&text)
                                {
                                    return Err(map_relay_error_for_url(
                                        &self.relay_url,
                                        relay_error,
                                    ));
                                }
                                return Err(BackendError::failed(
                                    "relay_peer_frame_invalid",
                                    format!("relay peer frame was invalid: {error}"),
                                ));
                            }
                        };
                        if peer.room_id != self.room_id
                            || peer.sender_peer_id != self.remote_peer_id
                            || peer.recipient_peer_id != self.local_peer_id
                        {
                            return Err(BackendError::permission(
                                "relay_peer_route_mismatch",
                                "relay peer routing metadata did not match the session",
                            ));
                        }
                        match peer.message {
                            RelayControlMessage::Encrypted(frame) => {
                                let opened = self
                                    .session
                                    .lock()
                                    .await
                                    .open_frame(&frame)
                                    .map_err(BackendError::from)?;
                                self.flow.on_frame(frame.counter, text.len());
                                if let Some(bytes) = opened.binary {
                                    return Ok(Some(WireMessage::Binary(bytes)));
                                }
                                let plaintext = opened.envelope;
                                if let Some(bytes) =
                                    decode_relay_binary(&plaintext.business_payload_json)?
                                {
                                    return Ok(Some(WireMessage::Binary(bytes)));
                                }
                                let text = serde_json::to_string(&plaintext.business_payload_json)
                                    .map_err(|_| {
                                        BackendError::failed(
                                            "relay_plaintext_invalid",
                                            "relay plaintext could not be decoded",
                                        )
                                    })?;
                                return Ok(Some(WireMessage::Text(text)));
                            }
                            RelayControlMessage::Error(error) => {
                                return Err(map_relay_error_for_url(&self.relay_url, error));
                            }
                            RelayControlMessage::Heartbeat(_)
                            | RelayControlMessage::HeartbeatAck(_)
                            | RelayControlMessage::Hello(_)
                            | RelayControlMessage::Ready(_) => continue,
                        }
                    }
                    Some(WireMessage::Binary(_)) => {
                        return Err(BackendError::failed(
                            "relay_binary_route_invalid",
                            "relay business binary data must remain inside E2EE frames",
                        ));
                    }
                    #[cfg(not(target_family = "wasm"))]
                    Some(WireMessage::Ping(payload)) => {
                        return Ok(Some(WireMessage::Ping(payload)));
                    }
                    Some(WireMessage::Closed) | None => {
                        return Ok(Some(WireMessage::Closed));
                    }
                }
            }
        })
    }
}

fn decode_relay_binary(value: &JsonValue) -> BackendResult<Option<Vec<u8>>> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    if object.get("encoding").and_then(JsonValue::as_str) != Some("remote_binary_base64url") {
        return Ok(None);
    }
    let encoded = object
        .get("bytes")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| {
            BackendError::failed(
                "relay_binary_envelope_invalid",
                "relay binary envelope was invalid",
            )
        })?;
    URL_SAFE_NO_PAD.decode(encoded).map(Some).map_err(|_| {
        BackendError::failed(
            "relay_binary_envelope_invalid",
            "relay binary envelope was invalid",
        )
    })
}

#[cfg(not(target_family = "wasm"))]
const REMOTE_WS_ERROR_BODY_MAX_BYTES: usize = 64 * 1024;
#[cfg(not(target_family = "wasm"))]
const REMOTE_WS_TCP_KEEPALIVE: Duration = Duration::from_secs(20);
#[cfg(not(target_family = "wasm"))]
const REMOTE_WS_TCP_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
#[cfg(not(target_family = "wasm"))]
const REMOTE_WS_TCP_KEEPALIVE_RETRIES: u32 = 3;

#[cfg(target_os = "android")]
fn remote_websocket_client_builder(http_url: &Url) -> BackendResult<reqwest::ClientBuilder> {
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|certificate| {
            reqwest::Certificate::from_der(certificate.as_ref()).map_err(|_| {
                BackendError::failed(
                    "remote_tls_root_certificate_invalid",
                    "bundled remote TLS root certificate is invalid",
                )
            })
        })
        .collect::<BackendResult<Vec<_>>>()?;
    let mut builder = reqwest::Client::builder().tls_certs_only(roots);
    if is_proxy_bypassed_remote_url(http_url) {
        builder = builder.no_proxy();
    }
    Ok(builder)
}

#[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
fn remote_websocket_client_builder(http_url: &Url) -> BackendResult<reqwest::ClientBuilder> {
    let mut builder = reqwest::Client::builder();
    if is_proxy_bypassed_remote_url(http_url) {
        builder = builder.no_proxy();
    }
    Ok(builder)
}

#[cfg(not(target_family = "wasm"))]
fn remote_ws_http_url(url: &Url) -> BackendResult<Url> {
    let mut http_url = url.clone();
    let target_scheme = match url.scheme() {
        "ws" => "http",
        "wss" => "https",
        _ => {
            return Err(BackendError::failed(
                "remote_ws_request_invalid",
                "remote WebSocket request is invalid",
            ));
        }
    };
    http_url.set_scheme(target_scheme).map_err(|_| {
        BackendError::failed(
            "remote_ws_request_invalid",
            "remote WebSocket request is invalid",
        )
    })?;
    Ok(http_url)
}

#[cfg(not(target_family = "wasm"))]
fn remote_ws_origin(url: &Url) -> String {
    format!(
        "{}://{}{}",
        if url.scheme() == "wss" {
            "https"
        } else {
            "http"
        },
        url.host_str().unwrap_or_default(),
        url.port()
            .map(|port| format!(":{port}"))
            .unwrap_or_default()
    )
}

#[cfg(not(target_family = "wasm"))]
fn ws_header_contains_token(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
    expected: &str,
) -> bool {
    headers.get_all(name).iter().any(|value| {
        value.to_str().ok().is_some_and(|text| {
            text.split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(expected))
        })
    })
}

#[cfg(not(target_family = "wasm"))]
async fn read_bounded_ws_error_body(mut response: reqwest::Response) -> Vec<u8> {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = REMOTE_WS_ERROR_BODY_MAX_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if body.len() >= REMOTE_WS_ERROR_BODY_MAX_BYTES {
            break;
        }
    }
    body
}

#[cfg(not(target_family = "wasm"))]
fn format_reqwest_ws_error(error: reqwest::Error) -> String {
    let mut deepest: Option<String> = None;
    let mut current = std::error::Error::source(&error);
    while let Some(source) = current {
        let text = source.to_string();
        if !text.trim().is_empty() {
            deepest = Some(text);
        }
        current = source.source();
    }
    let message = deepest.unwrap_or_else(|| error.without_url().to_string());
    scrub_ws_url_credentials(&message)
}

#[cfg(not(target_family = "wasm"))]
fn scrub_ws_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(scheme_end) = rest.find("://") {
        let authority_start = scheme_end + 3;
        out.push_str(&rest[..authority_start]);
        rest = &rest[authority_start..];
        let authority_end = rest
            .find(|ch: char| {
                ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | ')' | ']' | '"' | '\'' | ',')
            })
            .unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            out.push_str(&authority[at_pos + 1..]);
        } else {
            out.push_str(authority);
        }
        rest = &rest[authority_end..];
    }
    out.push_str(rest);
    out
}

#[cfg(not(target_family = "wasm"))]
async fn open_reqwest_websocket_with_builder(
    url: &Url,
    subprotocol: &str,
    builder: reqwest::ClientBuilder,
) -> BackendResult<(NativeSocketWriter, NativeReader)> {
    use tokio_tungstenite::tungstenite::handshake::client::generate_key;
    use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
    use tokio_tungstenite::tungstenite::protocol::Role;

    let http_url = remote_ws_http_url(url)?;
    let origin = remote_ws_origin(url);
    let origin_header = reqwest::header::HeaderValue::from_str(&origin).map_err(|_| {
        BackendError::failed(
            "remote_origin_invalid",
            "remote WebSocket origin is invalid",
        )
    })?;
    let subprotocol_header = if !subprotocol.trim().is_empty() {
        Some(
            reqwest::header::HeaderValue::from_str(subprotocol).map_err(|_| {
                BackendError::failed(
                    "remote_ws_subprotocol_invalid",
                    "remote WebSocket subprotocol is invalid",
                )
            })?,
        )
    } else {
        None
    };

    with_runtime_context(async move {
        tokio::time::timeout(SOCKET_CONNECT_TIMEOUT, async move {
            // Force HTTP/1.1 (including TLS ALPN `http/1.1`) so RFC 6455 Upgrade
            // succeeds through HTTP/HTTPS/SOCKS5 proxies and reverse proxies.
            // Do not set a total client timeout: the upgraded WebSocket is
            // long-lived, while handshake duration is bounded by the timeout above.
            let client = builder
                .http1_only()
                .connect_timeout(SOCKET_CONNECT_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .pool_max_idle_per_host(0)
                .tcp_nodelay(true)
                .tcp_keepalive(Some(REMOTE_WS_TCP_KEEPALIVE))
                .tcp_keepalive_interval(Some(REMOTE_WS_TCP_KEEPALIVE_INTERVAL))
                .tcp_keepalive_retries(Some(REMOTE_WS_TCP_KEEPALIVE_RETRIES))
                .build()
                .map_err(|error| {
                    BackendError::offline(
                        "remote_ws_connect_failed",
                        format!(
                            "remote WebSocket connection failed: {}",
                            format_reqwest_ws_error(error)
                        ),
                    )
                })?;

            let ws_key = generate_key();
            let mut request = client
                .get(http_url)
                .version(reqwest::Version::HTTP_11)
                .header(reqwest::header::ORIGIN, origin_header)
                .header(reqwest::header::CONNECTION, "Upgrade")
                .header(reqwest::header::UPGRADE, "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", &ws_key);
            if let Some(subprotocol_header) = subprotocol_header {
                request = request.header(
                    reqwest::header::SEC_WEBSOCKET_PROTOCOL,
                    subprotocol_header,
                );
            }
            let response = request.send().await.map_err(|error| {
                BackendError::offline(
                    "remote_ws_connect_failed",
                    format!(
                        "remote WebSocket connection failed: {}",
                        format_reqwest_ws_error(error)
                    ),
                )
            })?;

            let status = response.status();
            if status != reqwest::StatusCode::SWITCHING_PROTOCOLS {
                let body = read_bounded_ws_error_body(response).await;
                if let Ok(relay_error) = serde_json::from_slice::<RelayError>(&body) {
                    return Err(map_relay_error(relay_error));
                }
                return Err(BackendError::offline(
                    "remote_ws_connect_failed",
                    format!("remote WebSocket connection failed: HTTP error: {status}"),
                ));
            }

            if !ws_header_contains_token(
                response.headers(),
                reqwest::header::UPGRADE,
                "websocket",
            ) || !ws_header_contains_token(
                response.headers(),
                reqwest::header::CONNECTION,
                "upgrade",
            ) {
                return Err(BackendError::offline(
                    "remote_ws_connect_failed",
                    "remote WebSocket connection failed: upgrade response missed Upgrade/Connection headers",
                ));
            }

            let expected_accept = derive_accept_key(ws_key.as_bytes());
            let actual_accept = response
                .headers()
                .get("sec-websocket-accept")
                .and_then(|value| value.to_str().ok())
                .map(str::trim);
            if actual_accept != Some(expected_accept.as_str()) {
                return Err(BackendError::offline(
                    "remote_ws_connect_failed",
                    "remote WebSocket connection failed: invalid Sec-WebSocket-Accept header",
                ));
            }

            let upgraded = response.upgrade().await.map_err(|error| {
                BackendError::offline(
                    "remote_ws_connect_failed",
                    format!(
                        "remote WebSocket connection failed: {}",
                        format_reqwest_ws_error(error)
                    ),
                )
            })?;
            let ws_stream = tokio_tungstenite::WebSocketStream::from_raw_socket(
                upgraded,
                Role::Client,
                None,
            )
            .await;
            let (sink, stream) = ws_stream.split();
            Ok((
                NativeSocketWriter::Upgraded(sink),
                NativeReader::Upgraded(stream),
            ))
        })
        .await
    })
    .await
    .map_err(|_| {
        BackendError::offline(
            "remote_ws_connect_timeout",
            "remote WebSocket connection timed out",
        )
    })?
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
struct PinnedCertificateVerifier {
    pinned: rustls::pki_types::CertificateDer<'static>,
    roots: rustls::RootCertStore,
    signature_algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

#[cfg(not(target_family = "wasm"))]
impl rustls::client::danger::ServerCertVerifier for PinnedCertificateVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if !intermediates.is_empty() || end_entity.as_ref() != self.pinned.as_ref() {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        let certificate = rustls::server::ParsedCertificate::try_from(end_entity)?;
        rustls::client::verify_server_cert_signed_by_trust_anchor(
            &certificate,
            &self.roots,
            intermediates,
            now,
            self.signature_algorithms.all,
        )?;
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.signature_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.signature_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.signature_algorithms.supported_schemes()
    }
}

#[cfg(not(target_family = "wasm"))]
fn pinned_websocket_connector(
    encoded_certificate: &str,
) -> BackendResult<tokio_tungstenite::Connector> {
    let certificate = rustls::pki_types::CertificateDer::from(decode_pinned_tls_certificate(
        encoded_certificate,
    )?);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate.clone()).map_err(|_| {
        BackendError::failed(
            "remote_tls_certificate_invalid",
            "pinned local network TLS certificate is invalid",
        )
    })?;
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let verifier = PinnedCertificateVerifier {
        pinned: certificate,
        roots,
        signature_algorithms: provider.signature_verification_algorithms,
    };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| {
            BackendError::failed(
                "remote_tls_config_invalid",
                "pinned local network WebSocket TLS configuration is invalid",
            )
        })?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(tokio_tungstenite::Connector::Rustls(Arc::new(config)))
}

#[cfg(not(target_family = "wasm"))]
async fn open_socket(
    url: &Url,
    subprotocol: &str,
    _queue_capacity: usize,
    pinned_tls_certificate_der: Option<&str>,
) -> BackendResult<(NativeSocketWriter, NativeReader)> {
    let Some(certificate) = pinned_tls_certificate_der else {
        let http_url = remote_ws_http_url(url)?;
        let builder = remote_websocket_client_builder(&http_url)?;
        return open_reqwest_websocket_with_builder(url, subprotocol, builder).await;
    };

    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::header::{
        HeaderValue, ORIGIN, SEC_WEBSOCKET_PROTOCOL,
    };
    let mut request = url.as_str().into_client_request().map_err(|_| {
        BackendError::failed(
            "remote_ws_request_invalid",
            "remote WebSocket request is invalid",
        )
    })?;
    let origin = remote_ws_origin(url);
    request.headers_mut().insert(
        ORIGIN,
        HeaderValue::from_str(&origin).map_err(|_| {
            BackendError::failed(
                "remote_origin_invalid",
                "remote WebSocket origin is invalid",
            )
        })?,
    );
    if !subprotocol.trim().is_empty() {
        request.headers_mut().insert(
            SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_str(subprotocol).map_err(|_| {
                BackendError::failed(
                    "remote_ws_subprotocol_invalid",
                    "remote WebSocket subprotocol is invalid",
                )
            })?,
        );
    }
    let connector = Some(pinned_websocket_connector(certificate)?);
    let socket_result = with_runtime_context(async move {
        tokio::time::timeout(
            SOCKET_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async_tls_with_config(request, None, true, connector),
        )
        .await
    })
    .await
    .map_err(|_| {
        BackendError::offline(
            "remote_ws_connect_timeout",
            "remote WebSocket connection timed out",
        )
    })?;
    let (stream, _) = socket_result.map_err(|error| {
        if let tokio_tungstenite::tungstenite::Error::Http(response) = &error
            && let Some(body) = response.body().as_ref()
            && let Ok(relay_error) = serde_json::from_slice::<RelayError>(body)
        {
            return map_relay_error(relay_error);
        }
        BackendError::offline(
            "remote_ws_connect_failed",
            format!("remote WebSocket connection failed: {error}"),
        )
    })?;
    let _ = configure_tcp_keepalive(stream.get_ref().get_ref());
    let (sink, stream) = stream.split();
    Ok((
        NativeSocketWriter::Pinned(sink),
        NativeReader::Pinned(stream),
    ))
}

#[cfg(not(target_family = "wasm"))]
fn configure_tcp_keepalive(tcp: &tokio::net::TcpStream) -> std::io::Result<()> {
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(20))
        .with_interval(Duration::from_secs(10));
    #[cfg(any(
        target_os = "android",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
    ))]
    let keepalive = keepalive.with_retries(3);
    socket2::SockRef::from(tcp).set_tcp_keepalive(&keepalive)
}

#[cfg(target_family = "wasm")]
async fn open_socket(
    url: &Url,
    subprotocol: &str,
    queue_capacity: usize,
    pinned_tls_certificate_der: Option<&str>,
) -> BackendResult<(BrowserSocketWriter, BrowserReader)> {
    use js_sys::Array;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::closure::Closure;
    if pinned_tls_certificate_der.is_some() {
        return Err(BackendError::unsupported(
            "remote_pinned_tls_unsupported",
            "pinned local network TLS is unavailable in browser transports",
        ));
    }
    let socket = if subprotocol.trim().is_empty() {
        web_sys::WebSocket::new(url.as_str())
    } else {
        let protocols = Array::new();
        protocols.push(&JsValue::from_str(REMOTE_V2_SUBPROTOCOL));
        let ticket_protocol = subprotocol
            .split(',')
            .map(str::trim)
            .find(|value| value.starts_with(REMOTE_V2_TICKET_PREFIX))
            .ok_or_else(|| {
                BackendError::failed(
                    "remote_ws_ticket_invalid",
                    "WebSocket ticket subprotocol is missing",
                )
            })?;
        protocols.push(&JsValue::from_str(ticket_protocol));
        web_sys::WebSocket::new_with_str_sequence(url.as_str(), &protocols)
    }
    .map_err(|_| {
        BackendError::offline(
            "remote_ws_connect_failed",
            "browser WebSocket connection failed",
        )
    })?;
    socket.set_binary_type(web_sys::BinaryType::Arraybuffer);
    let (sender, receiver) = mpsc::channel::<WireMessage>(queue_capacity.max(1));
    let mut open_sender = sender.clone();
    let on_open = Closure::wrap(Box::new(move |_event: web_sys::Event| {
        let _ = open_sender.try_send(WireMessage::Text(String::new()));
    }) as Box<dyn FnMut(_)>);
    socket.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    let mut message_sender = sender.clone();
    let on_message = Closure::wrap(Box::new(move |event: web_sys::MessageEvent| {
        let data = event.data();
        if let Some(text) = data.as_string() {
            let _ = message_sender.try_send(WireMessage::Text(text));
        } else if data.is_instance_of::<js_sys::ArrayBuffer>() {
            let bytes = js_sys::Uint8Array::new(&data).to_vec();
            let _ = message_sender.try_send(WireMessage::Binary(bytes));
        }
    }) as Box<dyn FnMut(_)>);
    socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    let mut error_sender = sender.clone();
    let on_error = Closure::wrap(Box::new(move |_event: web_sys::Event| {
        let _ = error_sender.try_send(WireMessage::Closed);
    }) as Box<dyn FnMut(_)>);
    socket.set_onerror(Some(on_error.as_ref().unchecked_ref()));
    let mut close_sender = sender;
    let on_close = Closure::wrap(Box::new(move |_event: web_sys::CloseEvent| {
        let _ = close_sender.try_send(WireMessage::Closed);
    }) as Box<dyn FnMut(_)>);
    socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    let mut reader = BrowserReader { receiver };
    loop {
        match reader.next_wire().await? {
            Some(WireMessage::Text(text)) if text.is_empty() => break,
            Some(WireMessage::Closed) | None => {
                return Err(BackendError::offline(
                    "remote_ws_connect_failed",
                    "browser WebSocket closed before opening",
                ));
            }
            _ => {}
        }
    }
    Ok((
        BrowserSocketWriter {
            socket,
            _on_open: on_open,
            _on_message: on_message,
            _on_error: on_error,
            _on_close: on_close,
        },
        reader,
    ))
}

async fn send_socket_text(writer: &mut SocketWriter, text: &str) -> BackendResult<()> {
    #[cfg(not(target_family = "wasm"))]
    {
        with_runtime_context(async move {
            tokio::time::timeout(
                SOCKET_WRITE_TIMEOUT,
                writer.send(tokio_tungstenite::tungstenite::Message::Text(text.into())),
            )
            .await
        })
        .await
        .map_err(|_| {
            BackendError::offline(
                "remote_socket_write_timeout",
                "remote WebSocket write timed out",
            )
        })?
        .map_err(|error| {
            BackendError::offline(
                "remote_socket_write_failed",
                format!("remote WebSocket write failed: {error}"),
            )
        })
    }
    #[cfg(target_family = "wasm")]
    {
        writer.socket.send_with_str(&text).map_err(|_| {
            BackendError::offline(
                "remote_socket_write_failed",
                "browser WebSocket write failed",
            )
        })
    }
}

async fn send_writer_binary(writer: &mut SocketWriter, bytes: Vec<u8>) -> BackendResult<()> {
    #[cfg(not(target_family = "wasm"))]
    {
        with_runtime_context(async move {
            tokio::time::timeout(
                SOCKET_WRITE_TIMEOUT,
                writer.send(tokio_tungstenite::tungstenite::Message::Binary(
                    bytes.into(),
                )),
            )
            .await
        })
        .await
        .map_err(|_| {
            BackendError::offline(
                "remote_socket_write_timeout",
                "remote WebSocket write timed out",
            )
        })?
        .map_err(|error| {
            BackendError::offline(
                "remote_socket_write_failed",
                format!("remote WebSocket write failed: {error}"),
            )
        })
    }
    #[cfg(target_family = "wasm")]
    {
        writer.socket.send_with_u8_array(&bytes).map_err(|_| {
            BackendError::offline(
                "remote_socket_write_failed",
                "browser WebSocket binary write failed",
            )
        })
    }
}

#[cfg(not(target_family = "wasm"))]
async fn send_socket_pong(writer: &mut SocketWriter, payload: Vec<u8>) -> BackendResult<()> {
    with_runtime_context(async move {
        tokio::time::timeout(
            SOCKET_WRITE_TIMEOUT,
            writer.send(tokio_tungstenite::tungstenite::Message::Pong(
                payload.into(),
            )),
        )
        .await
    })
    .await
    .map_err(|_| {
        BackendError::offline(
            "remote_socket_write_timeout",
            "remote WebSocket pong write timed out",
        )
    })?
    .map_err(|error| {
        BackendError::offline(
            "remote_socket_write_failed",
            format!("remote WebSocket pong write failed: {error}"),
        )
    })
}

#[cfg(not(target_family = "wasm"))]
async fn send_transport_pong(
    writer: &mut TransportSocketWriter,
    payload: Vec<u8>,
) -> BackendResult<()> {
    match writer {
        TransportSocketWriter::Direct { writer, .. }
        | TransportSocketWriter::Relay { writer, .. } => send_socket_pong(writer, payload).await,
    }
}

async fn send_transport_json(
    writer: &mut TransportSocketWriter,
    message: &RemoteJsonMessageV2,
) -> BackendResult<()> {
    send_transport_json_marked(writer, message, client_frame_compressible(message)).await
}

/// Whether a frame this client sends on its own may be compressed: device
/// answers and device events (the large client-to-server frames: a phone's
/// screen tree, a worker's command output) and control frames other than
/// the hello, which carries the Relay grant. An RPC request is compressed
/// only once its proof is left out ([`RemoteRpcRequestV2::strip_auth`]) and
/// it carries nothing else secret; `request_inner` decides that.
fn client_frame_compressible(message: &RemoteJsonMessageV2) -> bool {
    match message {
        RemoteJsonMessageV2::DeviceRpcResponse(_) | RemoteJsonMessageV2::DeviceEvent(_) => true,
        RemoteJsonMessageV2::Control(control) => {
            !matches!(control, vibex_core::RemoteControlMessageV2::Hello(_))
        }
        RemoteJsonMessageV2::RpcRequest(_)
        | RemoteJsonMessageV2::RpcResponse(_)
        | RemoteJsonMessageV2::RpcResponseChunk(_)
        | RemoteJsonMessageV2::Event(_)
        | RemoteJsonMessageV2::EventBatch(_)
        | RemoteJsonMessageV2::DeviceRpcRequest(_)
        | RemoteJsonMessageV2::Unknown => false,
    }
}

/// Sends one JSON frame. `compressible`: it carries no credential, so a
/// Direct socket that negotiated `frame_deflate_v1` may deflate it, and a
/// Relay session with `plaintext_deflate_v1` may deflate it inside its
/// encryption. Anything else goes uncompressed on both.
async fn send_transport_json_marked(
    writer: &mut TransportSocketWriter,
    message: &RemoteJsonMessageV2,
    compressible: bool,
) -> BackendResult<()> {
    match writer {
        TransportSocketWriter::Direct { writer, deflate } => {
            let text = serde_json::to_string(message).map_err(|_| {
                BackendError::failed(
                    "remote_frame_encode_failed",
                    "remote JSON frame could not be encoded",
                )
            })?;
            match direct_deflated_frame(&text, compressible && *deflate) {
                Some(frame) => send_writer_binary(writer, frame).await,
                None => send_socket_text(writer, &text).await,
            }
        }
        TransportSocketWriter::Relay {
            writer,
            room_id,
            local_peer_id,
            remote_peer_id,
            session,
        } => {
            let payload = serde_json::to_value(message).map_err(|_| {
                BackendError::failed(
                    "remote_frame_encode_failed",
                    "remote JSON frame could not be encoded",
                )
            })?;
            let correlation_id = relay_correlation_for_json(message);
            let encrypted = session
                .lock()
                .await
                .seal_json_with(
                    RELAY_REMOTE_JSON_KIND,
                    correlation_id,
                    payload,
                    compressible,
                )
                .map_err(BackendError::from)?;
            let peer = RelayPeerMessage {
                room_id: room_id.clone(),
                sender_peer_id: local_peer_id.clone(),
                recipient_peer_id: remote_peer_id.clone(),
                message: RelayControlMessage::Encrypted(encrypted),
            };
            let text = serde_json::to_string(&peer).map_err(|_| {
                BackendError::failed(
                    "relay_frame_encode_failed",
                    "relay peer frame could not be encoded",
                )
            })?;
            send_socket_text(writer, &text).await
        }
    }
}

/// The `frame_deflate_v1` frame for `text` on a Direct socket, or `None` to
/// send it as it is. `deflate`: the gateway negotiated it and the frame
/// carries no credential (see [`send_transport_json_marked`]); a frame must
/// never deflate a credential together with text an attacker can influence.
fn direct_deflated_frame(text: &str, deflate: bool) -> Option<Vec<u8>> {
    if !deflate {
        return None;
    }
    vibex_relay::deflate_frame(text.as_bytes(), vibex_core::REMOTE_FRAME_DEFLATE_MIN_BYTES)
}

async fn send_transport_binary(
    writer: &mut TransportSocketWriter,
    bytes: Vec<u8>,
) -> BackendResult<()> {
    match writer {
        TransportSocketWriter::Direct { writer, .. } => send_writer_binary(writer, bytes).await,
        TransportSocketWriter::Relay {
            writer,
            room_id,
            local_peer_id,
            remote_peer_id,
            session,
        } => {
            // Raw bytes once the desktop advertised `relay_binary_v1`; the
            // base64url envelope otherwise.
            let encrypted = session
                .lock()
                .await
                .seal_binary(RelayFrameKind::Event, None, &bytes)
                .map_err(BackendError::from)?;
            let peer = RelayPeerMessage {
                room_id: room_id.clone(),
                sender_peer_id: local_peer_id.clone(),
                recipient_peer_id: remote_peer_id.clone(),
                message: RelayControlMessage::Encrypted(encrypted),
            };
            let text = serde_json::to_string(&peer).map_err(|_| {
                BackendError::failed(
                    "relay_frame_encode_failed",
                    "relay binary envelope could not be encoded",
                )
            })?;
            send_socket_text(writer, &text).await
        }
    }
}

fn relay_correlation_for_json(message: &RemoteJsonMessageV2) -> Option<CorrelationId> {
    match message {
        RemoteJsonMessageV2::RpcRequest(request) => request
            .correlation_id
            .clone()
            .or_else(|| CorrelationId::parse(request.request_id.as_str()).ok()),
        RemoteJsonMessageV2::RpcResponse(response) => response.correlation_id.clone(),
        RemoteJsonMessageV2::Event(event) => event.correlation_id.clone(),
        RemoteJsonMessageV2::DeviceRpcRequest(request) => {
            CorrelationId::parse(request.request_id.as_str()).ok()
        }
        RemoteJsonMessageV2::DeviceRpcResponse(response) => {
            CorrelationId::parse(response.request_id.as_str()).ok()
        }
        RemoteJsonMessageV2::RpcResponseChunk(_)
        | RemoteJsonMessageV2::EventBatch(_)
        | RemoteJsonMessageV2::DeviceEvent(_)
        | RemoteJsonMessageV2::Control(_)
        | RemoteJsonMessageV2::Unknown => None,
    }
}

/// Relay limit and ban refusals that must not be retried on a transport's
/// fast backoff loop.
///
/// Retrying immediately against a refused Relay cannot succeed and can
/// accumulate IP penalty violations (especially on older Relays or under
/// rate/connection limits). Stopping immediately lets the caller surface the
/// refusal and apply its own long backoff (e.g. until 00:00 UTC or an
/// escalating cooldown).
fn is_relay_refusal_no_retry_code(code: &str) -> bool {
    code == RelayErrorCode::TrafficLimitExceeded.as_str()
        || code == vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE
        || code == vibex_core::RELAY_NETWORK_BLOCKED_CODE
        || code == vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE
        || code == RelayErrorCode::RateLimit.as_str()
        || code == RelayErrorCode::BandwidthLimit.as_str()
        || code == RelayErrorCode::QueueLimit.as_str()
        || code == RelayErrorCode::ConnectionLimit.as_str()
}

fn relay_traffic_limit_error(relay_url: &str) -> BackendError {
    if vibex_core::is_official_relay_origin(relay_url) {
        BackendError::offline(
            vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE,
            "official relay traffic limit has been reached",
        )
    } else {
        BackendError::offline(
            RelayErrorCode::TrafficLimitExceeded.as_str(),
            "relay traffic limit has been reached",
        )
    }
}

fn map_relay_error_for_url(relay_url: &str, error: RelayError) -> BackendError {
    if error.code == RelayErrorCode::TrafficLimitExceeded {
        let mut mapped = relay_traffic_limit_error(relay_url);
        mapped.correlation_id = error.correlation_id;
        return mapped;
    }
    map_relay_error(error)
}

fn upgrade_relay_error_for_url(relay_url: &str, mut error: BackendError) -> BackendError {
    if error.code == RelayErrorCode::TrafficLimitExceeded.as_str()
        && vibex_core::is_official_relay_origin(relay_url)
    {
        error.code = vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE.to_string();
        error.message = "official relay traffic limit has been reached".to_string();
    }
    error
}

fn map_relay_error(error: RelayError) -> BackendError {
    let mut mapped = match error.code {
        RelayErrorCode::UnsupportedProtocol => BackendError::unsupported(
            error.code.as_str(),
            "relay protocol or crypto suite is incompatible",
        ),
        RelayErrorCode::SessionRevoked => {
            BackendError::permission(error.code.as_str(), "relay session was revoked")
        }
        RelayErrorCode::TrafficLimitExceeded => {
            BackendError::offline(error.code.as_str(), "relay traffic limit has been reached")
        }
        RelayErrorCode::InvalidRoom => BackendError::offline(
            error.code.as_str(),
            "remote host is offline or not connected to this relay room",
        ),
        RelayErrorCode::RateLimit
        | RelayErrorCode::BandwidthLimit
        | RelayErrorCode::QueueLimit
        | RelayErrorCode::ConnectionLimit => match error.refusal() {
            vibex_core::RelayRefusal::NetworkBlocked => BackendError::offline(
                vibex_core::RELAY_NETWORK_BLOCKED_CODE,
                "the Relay has temporarily blocked this network after repeated limit violations; \
                 it lifts the block on its own, so try again later",
            ),
            vibex_core::RelayRefusal::DailyAllowanceExhausted => BackendError::offline(
                vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE,
                "the Relay's daily traffic allowance for this route is used up; \
                 it resets at 00:00 UTC",
            ),
            _ => BackendError::offline(
                error.code.as_str(),
                "the Relay rejected the connection at one of its limits",
            ),
        },
        _ => BackendError::offline(error.code.as_str(), "relay transport rejected a frame"),
    };
    mapped.correlation_id = error.correlation_id;
    mapped
}

fn close_requires_reselection(reason: &vibex_core::RemoteCloseReason) -> bool {
    !matches!(
        reason.code,
        RemoteCloseCode::AuthenticationRequired
            | RemoteCloseCode::DeviceRevoked
            | RemoteCloseCode::UnsupportedVersion
    )
}

fn auto_lifecycle_reselection(
    signal: &RemoteLifecycleSignal,
    state: RemoteConnectionState,
    resumed_from_background: bool,
) -> Option<bool> {
    match signal {
        RemoteLifecycleSignal::NetworkChanged => Some(true),
        RemoteLifecycleSignal::AppResumed
            if resumed_from_background
                && !matches!(
                    state,
                    RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                ) =>
        {
            Some(true)
        }
        RemoteLifecycleSignal::ComputerResumed
        | RemoteLifecycleSignal::AppResumed
        | RemoteLifecycleSignal::VisibilityChanged { visible: true }
            if !matches!(
                state,
                RemoteConnectionState::Online
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            ) =>
        {
            Some(false)
        }
        _ => None,
    }
}

async fn close_writer(writer: &mut SocketWriter) {
    #[cfg(not(target_family = "wasm"))]
    {
        // A peer that vanished during a network handoff may never complete the
        // WebSocket close handshake. Route selection must not hold its
        // transition lock indefinitely while waiting for that acknowledgement.
        with_runtime_context(async move {
            let _ = tokio::time::timeout(Duration::from_secs(1), writer.close()).await;
        })
        .await;
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = writer.socket.close();
    }
}

async fn close_transport_writer(writer: &mut TransportSocketWriter) {
    match writer {
        TransportSocketWriter::Direct { writer, .. }
        | TransportSocketWriter::Relay { writer, .. } => {
            close_writer(writer).await;
        }
    }
}

async fn install_socket<R>(
    inner: &Shared<TransportInner>,
    new_writer: TransportSocketWriter,
    reader: R,
) where
    R: WireReader + 'static,
{
    // A new reader gets a monotonically increasing generation.  The writer is
    // installed synchronously before returning so the first subscribe/RPC
    // cannot race a background writer-install task.  Replacing a connection
    // also closes the old writer before its dispatcher can affect the new
    // connection.
    let generation = inner
        .connection_generation
        .fetch_add(1, Ordering::AcqRel)
        .saturating_add(1);
    // `frame_deflate_v1` frames are inflated on a Direct socket only.
    let direct = matches!(new_writer, TransportSocketWriter::Direct { .. });
    let mut writer = inner.writer.lock().await;
    if let Some(old_writer) = writer.as_mut() {
        close_transport_writer(old_writer).await;
    }
    *writer = Some(new_writer);
    drop(writer);
    inner
        .control_queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    inner
        .events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    inner
        .binary_events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    inner
        .bot_events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    inner
        .chunks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    spawn_dispatcher(inner.clone(), reader, generation, direct);
}

/// Reads one connection's frames until it ends. `direct`: a Direct socket,
/// the only route whose binary frames may be `frame_deflate_v1` frames; on a
/// Relay session a binary frame is always a Remote v2 binary frame (one that
/// does not decode as such is dropped).
fn spawn_dispatcher<R>(inner: Shared<TransportInner>, mut reader: R, generation: u64, direct: bool)
where
    R: WireReader + 'static,
{
    spawn_background(async move {
        loop {
            if inner.connection_generation.load(Ordering::Acquire) != generation {
                break;
            }
            let incoming = reader.next_wire().await;
            if inner.connection_generation.load(Ordering::Acquire) != generation {
                break;
            }
            match incoming {
                Ok(Some(WireMessage::Text(text))) => {
                    if dispatch_text(&inner, &text) {
                        break;
                    }
                }
                // `frame_deflate_v1`: one JSON frame, compressed. A frame
                // that is corrupt or inflates past the message limit ends
                // the connection.
                Ok(Some(WireMessage::Binary(bytes)))
                    if direct && vibex_relay::is_deflate_frame(&bytes) =>
                {
                    match inflate_direct_frame(&bytes) {
                        Some(text) => {
                            if dispatch_text(&inner, &text) {
                                break;
                            }
                        }
                        None => {
                            inner
                                .state
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .record_error(&BackendError::failed(
                                    "remote_frame_invalid",
                                    "remote server sent a compressed frame that could not be inflated",
                                ));
                            break;
                        }
                    }
                }
                Ok(Some(WireMessage::Binary(bytes))) => dispatch_binary(&inner, &bytes),
                #[cfg(not(target_family = "wasm"))]
                Ok(Some(WireMessage::Ping(payload))) => {
                    let inner = inner.clone();
                    spawn_background(async move {
                        let result = {
                            let mut writer = inner.writer.lock().await;
                            if let Some(writer) = writer.as_mut() {
                                send_transport_pong(writer, payload).await
                            } else {
                                Ok(())
                            }
                        };
                        if let Err(error) = result
                            && error.kind == BackendErrorKind::Offline
                        {
                            invalidate_connection(&inner).await;
                        }
                    });
                }
                Ok(Some(WireMessage::Closed)) => break,
                Err(error) => {
                    let mut state = inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.record_error(&error);
                    if matches!(
                        error.code.as_str(),
                        "remote_device_revoked" | "relay_session_revoked"
                    ) {
                        state.transition(RemoteConnectionState::Revoked);
                    } else if error.code == "remote_protocol_incompatible"
                        || error.code == "relay_unsupported_protocol"
                    {
                        state.transition(RemoteConnectionState::Incompatible);
                    }
                    break;
                }
                // Native tungstenite uses `Ok(None)` for protocol-level ping /
                // pong frames.  Keep reading instead of treating those as a
                // socket close.
                Ok(None) => {}
            }
        }
        notify_disconnect_generation(&inner, generation).await;
    });
}

fn dispatch_text(inner: &Shared<TransportInner>, text: &str) -> bool {
    let Ok(message) = serde_json::from_str::<RemoteJsonMessageV2>(text) else {
        return false;
    };
    match message {
        RemoteJsonMessageV2::RpcResponse(response) => complete_request(inner, response),
        RemoteJsonMessageV2::RpcResponseChunk(chunk) => dispatch_response_chunk(inner, chunk),
        RemoteJsonMessageV2::Event(event) => dispatch_event(inner, event),
        // `event_batch_v1`: each event exactly as if it had arrived alone,
        // in order.
        RemoteJsonMessageV2::EventBatch(batch) => {
            for event in batch.events {
                dispatch_event(inner, event);
            }
        }
        RemoteJsonMessageV2::Control(control) => return dispatch_control(inner, control),
        RemoteJsonMessageV2::DeviceRpcRequest(request) => {
            if request.method == "device.phone.stream_start"
                && !inner
                    .relay_server_live_preview_allowed
                    .load(Ordering::Acquire)
            {
                let inner = inner.clone();
                let response = RemoteDeviceRpcResponseV2::failure(
                    request.request_id,
                    "remote_relay_server_live_preview_disabled",
                    "live phone preview is disabled by the Relay server",
                    false,
                );
                spawn_background(async move {
                    let mut writer = inner.writer.lock().await;
                    if let Some(writer) = writer.as_mut() {
                        let _ = send_transport_json(
                            writer,
                            &RemoteJsonMessageV2::DeviceRpcResponse(response),
                        )
                        .await;
                    }
                });
                return false;
            }
            let handler = inner
                .device_rpc_handler
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(handler) = handler {
                handler(request);
            } else {
                let inner = inner.clone();
                let response = RemoteDeviceRpcResponseV2::failure(
                    request.request_id,
                    "UNSUPPORTED",
                    "this client has no device RPC handler registered",
                    false,
                );
                spawn_background(async move {
                    let mut writer = inner.writer.lock().await;
                    if let Some(writer) = writer.as_mut() {
                        let _ = send_transport_json(
                            writer,
                            &RemoteJsonMessageV2::DeviceRpcResponse(response),
                        )
                        .await;
                    }
                });
            }
        }
        RemoteJsonMessageV2::Unknown
        | RemoteJsonMessageV2::RpcRequest(_)
        | RemoteJsonMessageV2::DeviceRpcResponse(_)
        | RemoteJsonMessageV2::DeviceEvent(_) => {}
    }
    false
}

/// Hands an RPC answer to the request waiting for it, if one still is.
fn complete_request(inner: &Shared<TransportInner>, response: RemoteRpcResponseV2) {
    let sender = inner
        .pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(response.request_id.as_str());
    if let Some(sender) = sender {
        let result = if let Some(error) = response.error.clone() {
            Err(BackendError::from(error.error))
        } else {
            Ok(response)
        };
        let _ = sender.send(result);
    }
}

/// Fails the request `request_id` with `error`, if it is still waited for.
fn fail_request(inner: &Shared<TransportInner>, request_id: &str, error: BackendError) {
    let sender = inner
        .pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(request_id);
    if let Some(sender) = sender {
        let _ = sender.send(Err(error));
    }
}

/// Adds one chunk of a chunked answer (`chunked_response_v1`). A chunk for a
/// request nobody waits for any more is dropped, with whatever its answer
/// held; a chunk that breaks the answer's bounds or order fails the request.
fn dispatch_response_chunk(inner: &Shared<TransportInner>, chunk: RemoteRpcResponseChunkV2) {
    let key = chunk.request_id.as_str().to_string();
    let waiting = inner
        .pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(&key);
    let mut chunks = inner
        .chunks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !waiting {
        chunks.remove(&key);
        return;
    }
    let now_ms = monotonic_ms();
    let expired = chunks.expire(now_ms);
    let outcome = chunks.accept(chunk, now_ms);
    drop(chunks);
    for request_id in expired {
        fail_request(inner, &request_id, crate::chunked::timed_out());
    }
    match outcome {
        crate::chunked::ChunkOutcome::Pending => {}
        crate::chunked::ChunkOutcome::Complete(response) => complete_request(inner, *response),
        crate::chunked::ChunkOutcome::Failed(error) => fail_request(inner, &key, error),
    }
}

/// Applies one live event.
fn dispatch_event(inner: &Shared<TransportInner>, event: RemoteEventV2) {
    let decision = {
        let mut sync = inner
            .sync
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if is_projection_invalidation_channel(&event.channel) {
            sync.observe_invalidation(event.clone())
        } else {
            sync.observe(event.clone())
        }
    };
    push_event(
        inner,
        RemoteTransportEvent::Event(RemoteInboundEvent { event, decision }),
    );
}

fn is_projection_invalidation_channel(channel: &str) -> bool {
    matches!(
        channel,
        "file" | "git" | "provider" | "device" | "sidebar" | "scheduled" | "automation"
    )
}

fn projection_invalidation_channel(event: &RemoteTransportEvent) -> Option<&str> {
    let RemoteTransportEvent::Event(inbound) = event else {
        return None;
    };
    is_projection_invalidation_channel(&inbound.event.channel)
        .then_some(inbound.event.channel.as_str())
}

/// The JSON text of a `frame_deflate_v1` frame, or `None` when it is corrupt,
/// inflates past the message limit, or is not UTF-8.
fn inflate_direct_frame(bytes: &[u8]) -> Option<String> {
    let inflated =
        vibex_relay::inflate_frame(bytes, vibex_core::REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES)
            .ok()?;
    String::from_utf8(inflated).ok()
}

fn dispatch_binary(inner: &Shared<TransportInner>, bytes: &[u8]) {
    if let Ok(frame) = RemoteBinaryFrame::decode(bytes) {
        push_event(inner, RemoteTransportEvent::Binary(frame));
    }
}

fn push_event(inner: &Shared<TransportInner>, event: RemoteTransportEvent) {
    match event {
        RemoteTransportEvent::Binary(_) => push_binary_event(inner, event),
        RemoteTransportEvent::Event(ref inbound) if inbound.event.channel == "bot" => {
            push_bot_event(inner, event);
        }
        RemoteTransportEvent::Closed => {
            push_domain_event(inner, RemoteTransportEvent::Closed);
            push_binary_event(inner, RemoteTransportEvent::Closed);
            push_bot_event(inner, RemoteTransportEvent::Closed);
        }
        event => push_domain_event(inner, event),
    }
}

fn push_bot_event(inner: &Shared<TransportInner>, event: RemoteTransportEvent) {
    let mut queue = inner
        .bot_events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut waiters = inner
        .bot_event_waiters
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if matches!(
        event,
        RemoteTransportEvent::Control(RemoteControlMessageV2::Close(_))
            | RemoteTransportEvent::Closed
    ) {
        queue.clear();
        let mut delivered = false;
        for waiter in waiters.drain(..) {
            if waiter.send(Some(event.clone())).is_ok() {
                delivered = true;
            }
        }
        if !delivered {
            queue.push_back(event);
        }
        return;
    }
    if !waiters.is_empty() {
        let mut delivered = false;
        for waiter in waiters.drain(..) {
            if waiter.send(Some(event.clone())).is_ok() {
                delivered = true;
            }
        }
        if delivered {
            return;
        }
    }
    if queue.len() >= inner.event_queue_capacity {
        queue.pop_front();
    }
    queue.push_back(event);
}

fn push_domain_event(inner: &Shared<TransportInner>, event: RemoteTransportEvent) {
    // Keep the same lock order as `next_event_inner`: events, then waiters.
    // This makes queue inspection and waiter registration atomic with respect
    // to an inbound frame.
    let mut queue = inner
        .events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut waiters = inner
        .event_waiters
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if matches!(
        event,
        RemoteTransportEvent::Control(RemoteControlMessageV2::Close(_))
            | RemoteTransportEvent::Closed
    ) {
        queue.clear();
        let mut delivered = false;
        for waiter in waiters.drain(..) {
            if waiter.send(Some(event.clone())).is_ok() {
                delivered = true;
            }
        }
        if !delivered {
            queue.push_back(event);
        }
        return;
    }
    if !waiters.is_empty() {
        let mut delivered = false;
        for waiter in waiters.drain(..) {
            if waiter.send(Some(event.clone())).is_ok() {
                delivered = true;
            }
        }
        if delivered {
            return;
        }
    }
    if let Some(channel) = projection_invalidation_channel(&event) {
        if let Some(index) = queue
            .iter()
            .position(|queued| projection_invalidation_channel(queued) == Some(channel))
        {
            queue[index] = event;
        } else {
            debug_assert!(
                queue
                    .iter()
                    .filter_map(projection_invalidation_channel)
                    .count()
                    < PROJECTION_INVALIDATION_CHANNEL_COUNT
            );
            queue.push_back(event);
        }
        return;
    }
    let retained_business_events = queue
        .iter()
        .filter(|queued| projection_invalidation_channel(queued).is_none())
        .count();
    if retained_business_events >= inner.event_queue_capacity {
        // A domain event was received but could not be retained.  The
        // cursor was already observed at the wire boundary, so retain a
        // single explicit resync marker instead of allowing later queued
        // events to look contiguous to a slow consumer. Projection-only
        // invalidations live in coalesced reserve slots and survive this
        // business-stream recovery marker.
        if let RemoteTransportEvent::Event(inbound) = &event {
            inner
                .sync
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pause_domain(&inbound.event.channel);
            // Projection invalidations and the resync notices already
            // queued (a handshake's, say) survive: dropping a notice
            // would leave its domain looking current.
            let projections = queue
                .iter()
                .filter(|queued| {
                    projection_invalidation_channel(queued).is_some()
                        || matches!(
                            queued,
                            RemoteTransportEvent::Control(RemoteControlMessageV2::ResyncRequired(
                                _
                            ))
                        )
                })
                .cloned()
                .collect::<Vec<_>>();
            queue.clear();
            queue.push_back(RemoteTransportEvent::Event(RemoteInboundEvent {
                event: inbound.event.clone(),
                decision: SyncDecision::Resync {
                    domain: inbound.event.channel.clone(),
                    generation: inbound.event.generation,
                    reason: "bounded domain event queue overflow".to_string(),
                    authoritative_operation: inbound.event.channel.clone(),
                },
            }));
            queue.extend(projections);
            return;
        }
        if let Some(index) = queue
            .iter()
            .position(|queued| projection_invalidation_channel(queued).is_none())
        {
            queue.remove(index);
        }
    }
    queue.push_back(event);
}

fn push_binary_event(inner: &Shared<TransportInner>, event: RemoteTransportEvent) {
    let mut queue = inner
        .binary_events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut waiters = inner
        .binary_event_waiters
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !waiters.is_empty() {
        let mut delivered = false;
        let mut remaining = VecDeque::with_capacity(waiters.len());
        for waiter in waiters.drain(..) {
            if binary_event_matches(waiter.stream_id.as_deref(), &event) {
                if waiter.sender.send(Some(event.clone())).is_ok() {
                    delivered = true;
                }
            } else {
                remaining.push_back(waiter);
            }
        }
        *waiters = remaining;
        if delivered {
            return;
        }
    }
    if queue.len() >= inner.binary_queue_capacity {
        queue.pop_front();
    }
    queue.push_back(event);
}

fn binary_event_matches(stream_id: Option<&str>, event: &RemoteTransportEvent) -> bool {
    match (stream_id, event) {
        (_, RemoteTransportEvent::Closed) => true,
        (None, RemoteTransportEvent::Binary(_)) => true,
        (Some(stream_id), RemoteTransportEvent::Binary(frame)) => {
            frame.header.stream_id == stream_id
        }
        _ => false,
    }
}

fn dispatch_control(inner: &Shared<TransportInner>, control: RemoteControlMessageV2) -> bool {
    if let RemoteControlMessageV2::Ping(ping) = &control {
        let writer = inner.writer.clone();
        let pong = RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(RemotePing {
            nonce: ping.nonce,
            sent_at_ms: unix_timestamp_ms(),
        }));
        spawn_background(async move {
            let mut writer = writer.lock().await;
            if let Some(writer) = writer.as_mut() {
                let _ = send_transport_json(writer, &pong).await;
            }
        });
        return false;
    }
    if let RemoteControlMessageV2::FrameAck(ack) = control {
        let handler = inner
            .phone_frame_ack_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(handler) = handler {
            handler(ack);
        }
        return false;
    }
    if deliver_control_to_waiter(inner, &control) {
        return false;
    }
    // A Pong is meaningful only to a matching heartbeat waiter.  Unsolicited
    // pongs are liveness noise and must not occupy the bounded control queue.
    if matches!(control, RemoteControlMessageV2::Pong(_)) {
        return false;
    }
    let is_close = matches!(control, RemoteControlMessageV2::Close(_));
    if let RemoteControlMessageV2::Close(reason) = &control {
        let mut state = inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(
            reason.code,
            vibex_core::RemoteCloseCode::AuthenticationRequired
                | vibex_core::RemoteCloseCode::DeviceRevoked
        ) {
            state.transition(RemoteConnectionState::Revoked);
        } else if matches!(reason.code, vibex_core::RemoteCloseCode::UnsupportedVersion) {
            state.transition(RemoteConnectionState::Incompatible);
        } else {
            state.transition(RemoteConnectionState::Offline);
        }
    }
    push_domain_event(inner, RemoteTransportEvent::Control(control.clone()));
    {
        let mut queue = inner
            .control_queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let capacity = inner.event_queue_capacity.max(16);
        if queue.len() >= capacity {
            queue.pop_front();
        }
        queue.push_back(control);
    }
    is_close
}

fn deliver_control_to_waiter(
    inner: &Shared<TransportInner>,
    control: &RemoteControlMessageV2,
) -> bool {
    let _queue_guard = inner
        .control_queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let waiter = {
        let mut waiters = inner
            .control_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        waiters
            .iter()
            .position(|waiter| waiter.kind.matches(control))
            .map(|index| waiters.remove(index).expect("waiter index was found"))
    };
    if let Some(waiter) = waiter {
        let _ = waiter.sender.send(Ok(control.clone()));
        true
    } else {
        false
    }
}

async fn notify_disconnect_generation(inner: &Shared<TransportInner>, generation: u64) {
    if inner.connection_generation.load(Ordering::Acquire) != generation {
        return;
    }
    let mut writer = inner.writer.lock().await;
    if inner.connection_generation.load(Ordering::Acquire) != generation {
        return;
    }
    if let Some(writer) = writer.as_mut() {
        close_transport_writer(writer).await;
    }
    *writer = None;
    drop(writer);
    mark_disconnected(inner);
}

async fn invalidate_connection(inner: &Shared<TransportInner>) {
    inner.connection_generation.fetch_add(1, Ordering::AcqRel);
    let mut writer = inner.writer.lock().await;
    if let Some(writer) = writer.as_mut() {
        close_transport_writer(writer).await;
    }
    *writer = None;
    drop(writer);
    mark_disconnected(inner);
}

fn mark_disconnected(inner: &Shared<TransportInner>) {
    {
        let mut state = inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !matches!(
            state.state,
            RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
        ) {
            state.transition(RemoteConnectionState::Offline);
        }
    }
    inner
        .sync
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .reset_for_reconnect();
    let pending = std::mem::take(
        &mut *inner
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    );
    inner
        .chunks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    for (request_id, sender) in pending {
        {
            let mut mutations = inner
                .pending_mutations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(mutation) = mutations.get_mut(&request_id) {
                mutation.unknown = true;
            }
        }
        let _ = sender.send(Err(BackendError::offline(
            "remote_rpc_result_unknown",
            "remote RPC result is unknown after the socket closed",
        )));
    }
    {
        let mut queue = inner
            .control_queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.clear();
        let mut waiters = inner
            .control_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for waiter in waiters.drain(..) {
            let _ = waiter.sender.send(Err(BackendError::offline(
                "remote_socket_down",
                "remote WebSocket closed while waiting for control",
            )));
        }
    }
    {
        let mut queue = inner
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut waiters = inner
            .event_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for sender in waiters.drain(..) {
            let _ = sender.send(Some(RemoteTransportEvent::Closed));
        }
        if queue.len() >= inner.event_queue_capacity {
            queue.pop_front();
        }
        queue.push_back(RemoteTransportEvent::Closed);
    }
    {
        let mut queue = inner
            .binary_events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut waiters = inner
            .binary_event_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for waiter in waiters.drain(..) {
            let _ = waiter.sender.send(Some(RemoteTransportEvent::Closed));
        }
        if queue.len() >= inner.binary_queue_capacity {
            queue.pop_front();
        }
        queue.push_back(RemoteTransportEvent::Closed);
    }
    {
        let mut queue = inner
            .bot_events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut waiters = inner
            .bot_event_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for sender in waiters.drain(..) {
            let _ = sender.send(Some(RemoteTransportEvent::Closed));
        }
        if queue.len() >= inner.event_queue_capacity {
            queue.pop_front();
        }
        queue.push_back(RemoteTransportEvent::Closed);
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn spawn_background<F>(future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let _ = spawn_background_abortable(future);
}

#[cfg(not(target_family = "wasm"))]
fn spawn_background_abortable<F>(future: F) -> Option<tokio::task::AbortHandle>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    // A host may deliver a lifecycle signal synchronously from a thread that is
    // not a runtime worker — Android's `onResume` runs on the render thread, and
    // iOS's app delegate on the main thread. A bare `tokio::spawn` there panics
    // with "there is no reactor running", and a panic on Android's render thread
    // unwinds into a looper callback that cannot unwind, which aborts the
    // process: the app closes, or repaints black, the moment a phone returns to
    // a connection that had already dropped.
    background_handle().map(|handle| handle.spawn(future).abort_handle())
}

/// Polls `future` inside a Tokio runtime context whenever the calling executor
/// does not already carry one (such as GPUI's foreground/background executors
/// or a mobile UI thread).
///
/// If an ambient Tokio runtime is already active, `future` is polled directly
/// on it with no extra context switch. Otherwise `background_handle()` is
/// entered for the duration of `poll` and dropped before returning, so timers
/// (`tokio::time::timeout` / `sleep`) and I/O never panic with "there is no
/// reactor running".
#[cfg(not(target_family = "wasm"))]
struct WithRuntimeContext<F> {
    future: Pin<Box<F>>,
}

#[cfg(not(target_family = "wasm"))]
impl<F: std::future::Future> std::future::Future for WithRuntimeContext<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let future = self.get_mut().future.as_mut();
        if tokio::runtime::Handle::try_current().is_ok() {
            return future.poll(cx);
        }
        let handle = background_handle();
        let _entered = handle.as_ref().map(tokio::runtime::Handle::enter);
        future.poll(cx)
    }
}

#[cfg(not(target_family = "wasm"))]
fn with_runtime_context<F: std::future::Future>(future: F) -> WithRuntimeContext<F> {
    WithRuntimeContext {
        future: Box::pin(future),
    }
}

/// The runtime the transport hands background work to.
///
/// The ambient runtime wins, so work a connection started from its own
/// reactor stays on it. A host thread has none, which is why
/// [`install_background_runtime`] exists: a client that owns a process-lifetime
/// runtime — the mobile app does — registers it once, and every later signal
/// lands on that one runtime instead of a second one.
#[cfg(not(target_family = "wasm"))]
fn background_handle() -> Option<tokio::runtime::Handle> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        return Some(handle);
    }
    if let Some(handle) = INSTALLED_RUNTIME.get() {
        return Some(handle.clone());
    }
    // No ambient reactor and nothing installed: recovery must still run. This
    // is the last resort, not the intended path — a client with its own runtime
    // installs it through [`install_background_runtime`].
    FALLBACK_RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .thread_name("vibex-remote-background")
                .build()
                .ok()
        })
        .as_ref()
        .map(|runtime| runtime.handle().clone())
}

#[cfg(not(target_family = "wasm"))]
static INSTALLED_RUNTIME: std::sync::OnceLock<tokio::runtime::Handle> = std::sync::OnceLock::new();

#[cfg(not(target_family = "wasm"))]
static FALLBACK_RUNTIME: std::sync::OnceLock<Option<tokio::runtime::Runtime>> =
    std::sync::OnceLock::new();

/// Registers the runtime background recovery should use when the caller is not
/// already inside one.
///
/// `apply_lifecycle_signal` is synchronous and is called from UI threads, while
/// the recovery it starts needs a reactor. A host that owns a process-lifetime
/// runtime calls this once at startup so recovery rides the same runtime as the
/// connection it is recovering, rather than a second one this crate would
/// otherwise have to build. Later calls are ignored: one runtime owns recovery
/// for the life of the process.
#[cfg(not(target_family = "wasm"))]
pub fn install_background_runtime(handle: tokio::runtime::Handle) {
    let _ = INSTALLED_RUNTIME.set(handle);
}

async fn sleep_for(duration: Duration) {
    #[cfg(not(target_family = "wasm"))]
    {
        with_runtime_context(async move {
            tokio::time::sleep(duration).await;
        })
        .await;
    }
    #[cfg(target_family = "wasm")]
    {
        use wasm_bindgen::JsCast;
        let promise = js_sys::Promise::new(&mut |resolve, _reject| {
            let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
                let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
            });
            let _ = web_sys::window().and_then(|window| {
                window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                        callback.unchecked_ref(),
                        i32::try_from(duration.as_millis()).unwrap_or(i32::MAX),
                    )
                    .ok()
            });
        });
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
    }
}

fn timeout_duration(class: RemoteTimeoutClass) -> Duration {
    match class {
        RemoteTimeoutClass::Interactive => Duration::from_secs(10),
        RemoteTimeoutClass::Standard | RemoteTimeoutClass::Unknown => Duration::from_secs(30),
        RemoteTimeoutClass::LongRunning => Duration::from_secs(120),
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) async fn timeout_future<F, T>(duration: Duration, future: F) -> Option<T>
where
    F: std::future::Future<Output = T> + Send,
{
    with_runtime_context(async move { tokio::time::timeout(duration, future).await.ok() }).await
}

#[cfg(target_family = "wasm")]
pub(crate) async fn timeout_future<F, T>(duration: Duration, future: F) -> Option<T>
where
    F: std::future::Future<Output = T> + 'static,
{
    use futures_util::future::{Either, select};
    match select(Box::pin(future), Box::pin(sleep_for(duration))).await {
        Either::Left((value, _)) => Some(value),
        Either::Right((_unit, _)) => None,
    }
}

#[cfg(target_family = "wasm")]
pub(crate) fn spawn_background<F>(future: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    wasm_bindgen_futures::spawn_local(future);
}

/// Candidate metadata used by Auto mode.  Probing only calls `/api/v2/info`;
/// it never consumes a pairing offer or changes the device grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectCandidate {
    pub url: String,
    pub label: String,
    pub priority: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_certificate_der: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateProbeResult {
    pub candidate: DirectCandidate,
    pub latency_ms: u32,
    pub info: RemoteGatewayInfo,
}

pub fn choose_direct_candidate(
    mut candidates: Vec<CandidateProbeResult>,
) -> Option<CandidateProbeResult> {
    candidates.sort_by_key(|result| (result.latency_ms, result.candidate.priority));
    candidates.into_iter().next()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveRemoteRoute {
    None,
    Direct,
    Relay,
}

/// Ensures a partially-connected transport created during a Happy Eyeballs
/// route race is disconnected cleanly if its future is dropped after the
/// sibling route wins or the caller cancels.
struct PendingRouteDisconnectGuard {
    transport: Option<Shared<dyn RemoteTransport>>,
}

impl PendingRouteDisconnectGuard {
    fn new(transport: Shared<dyn RemoteTransport>) -> Self {
        Self {
            transport: Some(transport),
        }
    }

    fn disarm(&mut self) {
        self.transport = None;
    }
}

impl Drop for PendingRouteDisconnectGuard {
    fn drop(&mut self) {
        if let Some(transport) = self.transport.take() {
            spawn_background(async move {
                let _ = transport.disconnect().await;
            });
        }
    }
}

#[derive(Clone)]
pub struct AutoRemoteTransport {
    config: AutoRemoteTransportConfig,
    active: Shared<Mutex<ActiveRemoteRoute>>,
    selected: Shared<AsyncMutex<Option<Shared<dyn RemoteTransport>>>>,
    selected_close_reported: Shared<AtomicBool>,
    transition: Shared<AsyncMutex<()>>,
    state: Shared<Mutex<RemoteConnectionSnapshot>>,
    last_server_info: Shared<Mutex<Option<RemoteServerInfoV2>>>,
    last_gateway_info: Shared<Mutex<Option<RemoteGatewayInfo>>>,
    cursors: Shared<Mutex<Vec<RemoteStreamCursor>>>,
    reselection_active_id: Shared<AtomicU64>,
    reselection_next_id: Shared<AtomicU64>,
    reselection_enabled: Shared<AtomicBool>,
    reselection_generation: Shared<AtomicU64>,
    #[cfg(not(target_family = "wasm"))]
    reselection_abort: Shared<Mutex<Option<(u64, tokio::task::AbortHandle)>>>,
    app_backgrounded: Shared<AtomicBool>,
    device_rpc_handler: Shared<Mutex<Option<DeviceRpcHandler>>>,
    phone_frame_ack_handler: Shared<Mutex<Option<PhoneFrameAckHandler>>>,
    #[cfg(not(target_family = "wasm"))]
    rpc_gate: Arc<RemoteRpcGate>,
    session_catalog: Arc<crate::SessionCatalogMirror>,
    /// Handed to each route's handshake, with this transport's catalogue
    /// position (`event_replay_v1`).
    replay_timelines: Shared<Mutex<Vec<vibex_core::RemoteAgentTimelineCursor>>>,
}

impl fmt::Debug for AutoRemoteTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AutoRemoteTransport")
            .field("config", &self.config)
            .field("active_route", &self.active_route())
            .field("state", &self.state())
            .finish()
    }
}

impl AutoRemoteTransport {
    pub fn new(config: AutoRemoteTransportConfig) -> BackendResult<Self> {
        config.remote.validate()?;
        if config.direct_candidates.len() > MAX_DIRECT_CANDIDATES
            || (config.direct_candidates.is_empty() && config.relay.is_none())
        {
            return Err(BackendError::failed(
                "remote_candidate_count_invalid",
                "Auto mode requires a bounded Direct and/or self-hosted Relay candidate",
            ));
        }
        if let Some(relay) = &config.relay {
            relay.validate()?;
        }
        Ok(Self {
            config,
            active: Shared::new(Mutex::new(ActiveRemoteRoute::None)),
            selected: Shared::new(AsyncMutex::new(None)),
            selected_close_reported: Shared::new(AtomicBool::new(false)),
            transition: Shared::new(AsyncMutex::new(())),
            state: Shared::new(Mutex::new(RemoteConnectionSnapshot::default())),
            last_server_info: Shared::new(Mutex::new(None)),
            last_gateway_info: Shared::new(Mutex::new(None)),
            cursors: Shared::new(Mutex::new(Vec::new())),
            reselection_active_id: Shared::new(AtomicU64::new(0)),
            reselection_next_id: Shared::new(AtomicU64::new(1)),
            reselection_enabled: Shared::new(AtomicBool::new(false)),
            reselection_generation: Shared::new(AtomicU64::new(0)),
            #[cfg(not(target_family = "wasm"))]
            reselection_abort: Shared::new(Mutex::new(None)),
            app_backgrounded: Shared::new(AtomicBool::new(false)),
            device_rpc_handler: Shared::new(Mutex::new(None)),
            phone_frame_ack_handler: Shared::new(Mutex::new(None)),
            #[cfg(not(target_family = "wasm"))]
            rpc_gate: Arc::new(RemoteRpcGate::default()),
            session_catalog: Arc::default(),
            replay_timelines: Shared::new(Mutex::new(Vec::new())),
        })
    }

    /// What a route's handshake asks to replay: the timelines the caller set
    /// and the catalogue position of the mirror the backends on this
    /// transport share (each route has a mirror of its own nobody reads).
    fn route_replay(&self) -> vibex_core::RemoteReplayCursors {
        vibex_core::RemoteReplayCursors {
            timelines: self
                .replay_timelines
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            catalog: match self.session_catalog.cursor() {
                (Some(catalog_epoch), Some(revision)) => Some(vibex_core::RemoteCatalogCursor {
                    catalog_epoch,
                    revision,
                }),
                _ => None,
            },
        }
    }

    pub fn active_route(&self) -> ActiveRemoteRoute {
        *self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn config(&self) -> &AutoRemoteTransportConfig {
        &self.config
    }

    async fn selected(&self) -> BackendResult<Shared<dyn RemoteTransport>> {
        self.selected.lock().await.clone().ok_or_else(|| {
            BackendError::offline(
                "remote_transport_not_selected",
                "Auto mode has not selected a reachable transport",
            )
        })
    }

    async fn selected_for_operation(&self) -> BackendResult<Shared<dyn RemoteTransport>> {
        let terminal_state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state;
        if matches!(
            terminal_state,
            RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
        ) {
            return Err(match terminal_state {
                RemoteConnectionState::Revoked => BackendError::permission(
                    "remote_device_revoked",
                    "remote device access has been revoked",
                ),
                RemoteConnectionState::Incompatible => BackendError::unsupported(
                    "remote_protocol_incompatible",
                    "remote protocol version is incompatible",
                ),
                _ => unreachable!(),
            });
        }
        if let Some(selected) = self.selected.lock().await.clone() {
            let snapshot = selected.state();
            if snapshot.state == RemoteConnectionState::Online {
                return Ok(selected);
            }
            if snapshot.state == RemoteConnectionState::Revoked {
                return Err(BackendError::permission(
                    "remote_device_revoked",
                    "remote device access has been revoked",
                ));
            }
            if snapshot.state == RemoteConnectionState::Incompatible {
                return Err(BackendError::unsupported(
                    "remote_protocol_incompatible",
                    "remote protocol version is incompatible",
                ));
            }
        }
        let generation = self.reselection_generation.load(Ordering::Acquire);
        self.reselect_with_backoff(false, generation).await?;
        self.selected().await
    }

    async fn selected_for_event_wait(&self) -> BackendResult<Shared<dyn RemoteTransport>> {
        let terminal_state = matches!(
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .state,
            RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
        );
        if terminal_state {
            return self.selected_for_operation().await;
        }
        if let Some(selected) = self.selected.lock().await.clone() {
            let snapshot = selected.state();
            if snapshot.state == RemoteConnectionState::Online {
                return Ok(selected);
            }
            if matches!(
                snapshot.state,
                RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
            ) {
                return self.selected_for_operation().await;
            }
            // If the underlying transport closed before the consumer polled
            // `next_domain_event` / `next_event`, still drain its queued
            // close event once so disconnect listeners and recovery start
            // immediately instead of blocking across the full backoff budget.
            if !self.selected_close_reported.load(Ordering::Acquire) {
                return Ok(selected);
            }
        }
        self.selected_for_operation().await
    }

    async fn reselect_inner(&self, force: bool) -> BackendResult<RemoteServerInfoV2> {
        let _guard = self.transition.lock().await;
        let current_state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state;
        if matches!(
            current_state,
            RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
        ) {
            return Err(match current_state {
                RemoteConnectionState::Revoked => BackendError::permission(
                    "remote_device_revoked",
                    "remote device access has been revoked",
                ),
                RemoteConnectionState::Incompatible => BackendError::unsupported(
                    "remote_protocol_incompatible",
                    "remote protocol version is incompatible",
                ),
                _ => unreachable!(),
            });
        }
        let selected = { self.selected.lock().await.clone() };
        if let Some(selected) = selected {
            let snapshot = selected.state();
            if !force
                && snapshot.state == RemoteConnectionState::Online
                && let Some(info) = selected.server_info()
            {
                return Ok(info);
            }
            if snapshot.state == RemoteConnectionState::Revoked {
                return Err(BackendError::permission(
                    "remote_device_revoked",
                    "remote device access has been revoked",
                ));
            }
            if snapshot.state == RemoteConnectionState::Incompatible {
                return Err(BackendError::unsupported(
                    "remote_protocol_incompatible",
                    "remote protocol version is incompatible",
                ));
            }
            *self
                .cursors
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = selected.cursors();
            let _ = selected.disconnect().await;
            *self.selected.lock().await = None;
        }
        *self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = ActiveRemoteRoute::None;
        self.connect_route().await
    }

    async fn install_selected(
        &self,
        route: ActiveRemoteRoute,
        transport: Shared<dyn RemoteTransport>,
        info: RemoteServerInfoV2,
    ) -> BackendResult<RemoteServerInfoV2> {
        let handler = self
            .device_rpc_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        transport.set_device_rpc_handler(handler);
        let frame_ack_handler = self
            .phone_frame_ack_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        transport.set_phone_frame_ack_handler(frame_ack_handler);
        *self.selected.lock().await = Some(transport.clone());
        self.selected_close_reported.store(false, Ordering::Release);
        *self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = route;
        *self
            .cursors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = transport.cursors();
        *self
            .last_server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(info.clone());
        *self
            .last_gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = transport.gateway_info();
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.session_epoch = Some(info.session_epoch);
            state.transition(RemoteConnectionState::Online);
        }
        Ok(info)
    }

    async fn connect_direct_route(
        &self,
        handoff_cursors: Vec<RemoteStreamCursor>,
    ) -> BackendResult<(Shared<dyn RemoteTransport>, RemoteServerInfoV2)> {
        let probe = DirectWebSocketTransport::new(self.config.remote.clone())?;
        let candidate = probe
            .select_direct_candidate(self.config.direct_candidates.clone())
            .await?;
        let mut config = self.config.remote.clone();
        config.base_url = candidate.candidate.url;
        config.pinned_tls_certificate_der = candidate.candidate.tls_certificate_der;
        let direct = DirectWebSocketTransport::new(config)?;
        direct.seed_gateway_info(candidate.info);
        let transport = Shared::new(direct) as Shared<dyn RemoteTransport>;
        transport.seed_cursors(handoff_cursors);
        transport.seed_replay(self.route_replay());
        let mut cancel_guard = PendingRouteDisconnectGuard::new(transport.clone());
        let info = transport.connect().await?;
        cancel_guard.disarm();
        Ok((transport, info))
    }

    async fn connect_relay_route(
        &self,
        relay: RelayClientConfig,
        handoff_cursors: Vec<RemoteStreamCursor>,
    ) -> BackendResult<(Shared<dyn RemoteTransport>, RemoteServerInfoV2)> {
        let transport = Shared::new(RelayE2eeTransport::new(relay)?) as Shared<dyn RemoteTransport>;
        transport.seed_cursors(handoff_cursors);
        transport.seed_replay(self.route_replay());
        let mut cancel_guard = PendingRouteDisconnectGuard::new(transport.clone());
        let info = transport.connect().await?;
        cancel_guard.disarm();
        Ok((transport, info))
    }

    fn is_fatal_direct_route_error(error: &BackendError) -> bool {
        matches!(
            error.code.as_str(),
            "remote_device_revoked" | "remote_protocol_incompatible"
        )
    }

    async fn connect_route(&self) -> BackendResult<RemoteServerInfoV2> {
        use futures_util::future::{Either, select};

        set_state(&self.state, RemoteConnectionState::Probing, None);
        let handoff_cursors = self
            .cursors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let has_direct = !self.config.direct_candidates.is_empty();
        let relay_config = self.config.relay.clone();

        if has_direct && let Some(relay) = relay_config {
            let direct_fut = std::pin::pin!(self.connect_direct_route(handoff_cursors.clone()));
            let head_start = std::pin::pin!(sleep_for(AUTO_DIRECT_HEAD_START));
            match select(direct_fut, head_start).await {
                Either::Left((Ok((transport, info)), _)) => {
                    return self
                        .install_selected(ActiveRemoteRoute::Direct, transport, info)
                        .await;
                }
                Either::Left((Err(error), _)) if Self::is_fatal_direct_route_error(&error) => {
                    return Err(error);
                }
                Either::Left((Err(_), _)) => {
                    let (transport, info) =
                        self.connect_relay_route(relay, handoff_cursors).await?;
                    return self
                        .install_selected(ActiveRemoteRoute::Relay, transport, info)
                        .await;
                }
                Either::Right(((), direct_fut)) => {
                    let relay_fut =
                        std::pin::pin!(self.connect_relay_route(relay, handoff_cursors));
                    match select(direct_fut, relay_fut).await {
                        Either::Left((Ok((transport, info)), _relay_fut)) => {
                            return self
                                .install_selected(ActiveRemoteRoute::Direct, transport, info)
                                .await;
                        }
                        Either::Left((Err(error), _relay_fut))
                            if Self::is_fatal_direct_route_error(&error) =>
                        {
                            return Err(error);
                        }
                        Either::Left((Err(_), relay_fut)) => {
                            let (transport, info) = relay_fut.await?;
                            return self
                                .install_selected(ActiveRemoteRoute::Relay, transport, info)
                                .await;
                        }
                        Either::Right((Ok((transport, info)), _direct_fut)) => {
                            return self
                                .install_selected(ActiveRemoteRoute::Relay, transport, info)
                                .await;
                        }
                        Either::Right((Err(relay_error), direct_fut)) => match direct_fut.await {
                            Ok((transport, info)) => {
                                return self
                                    .install_selected(ActiveRemoteRoute::Direct, transport, info)
                                    .await;
                            }
                            Err(error) if Self::is_fatal_direct_route_error(&error) => {
                                return Err(error);
                            }
                            Err(_) => return Err(relay_error),
                        },
                    }
                }
            }
        }

        if has_direct {
            match self.connect_direct_route(handoff_cursors).await {
                Ok((transport, info)) => {
                    return self
                        .install_selected(ActiveRemoteRoute::Direct, transport, info)
                        .await;
                }
                Err(error) => {
                    if matches!(
                        error.code.as_str(),
                        "remote_rate_limited"
                            | "remote_gateway_connection_limit"
                            | "remote_device_revoked"
                            | "remote_protocol_incompatible"
                            | "remote_server_identity_mismatch"
                            | "remote_client_identity_mismatch"
                            | "remote_auth_invalid"
                    ) {
                        return Err(error);
                    }
                    let detail = if error.code == "remote_candidates_unreachable" {
                        format!(" ({})", error.message)
                    } else {
                        format!(" ({}: {})", error.code, error.message)
                    };
                    return Err(BackendError::offline(
                        "remote_candidates_unreachable",
                        format!(
                            "Direct candidates were unreachable and no self-hosted Relay was configured{detail}"
                        ),
                    ));
                }
            }
        }

        let Some(relay) = relay_config else {
            return Err(BackendError::offline(
                "remote_candidates_unreachable",
                "Direct candidates were unreachable and no self-hosted Relay was configured",
            ));
        };
        let (transport, info) = self.connect_relay_route(relay, handoff_cursors).await?;
        self.install_selected(ActiveRemoteRoute::Relay, transport, info)
            .await
    }

    async fn connect_inner(&self) -> BackendResult<RemoteServerInfoV2> {
        // Initial selection and post-disconnect selection use one path so an
        // offline route is always closed, its cursors are handed off, and only
        // one replacement can be installed.
        self.reselect_inner(false).await
    }

    fn reselection_backoff_delay(&self, attempt: u32) -> Duration {
        let initial_ms = self.config.remote.reconnect_initial.as_millis();
        let max_ms = self.config.remote.reconnect_max.as_millis();
        let multiplier = 1u128.checked_shl(attempt.min(20)).unwrap_or(u128::MAX);
        let base = initial_ms.saturating_mul(multiplier).min(max_ms);
        let seed = Sha256::digest(format!("{}:{attempt}", self.config.remote.client_id).as_bytes());
        let spread = u128::from(seed[0] % 41);
        let jittered = base
            .saturating_mul(80 + spread)
            .checked_div(100)
            .unwrap_or(base)
            .min(max_ms);
        Duration::from_millis(u64::try_from(jittered).unwrap_or(u64::MAX))
    }

    async fn reselect_with_backoff(
        &self,
        force: bool,
        generation: u64,
    ) -> BackendResult<RemoteServerInfoV2> {
        let mut last_error = None;
        for attempt in 0..=self.config.remote.max_reconnect_attempts {
            if !self.reselection_enabled.load(Ordering::Acquire)
                || self.reselection_generation.load(Ordering::Acquire) != generation
            {
                return Err(BackendError::offline(
                    "remote_reselection_canceled",
                    "automatic remote route recovery was canceled",
                ));
            }
            if attempt > 0 {
                let delay = self.reselection_backoff_delay(attempt - 1);
                {
                    let mut state = self
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.reconnect_attempt = attempt;
                    state.next_retry_at_ms = Some(
                        unix_timestamp_ms() + i64::try_from(delay.as_millis()).unwrap_or(i64::MAX),
                    );
                    state.transition(RemoteConnectionState::Reconnecting);
                }
                sleep_for(delay).await;
                if !self.reselection_enabled.load(Ordering::Acquire)
                    || self.reselection_generation.load(Ordering::Acquire) != generation
                {
                    return Err(BackendError::offline(
                        "remote_reselection_canceled",
                        "automatic remote route recovery was canceled",
                    ));
                }
            }
            match self.reselect_inner(force && attempt == 0).await {
                Ok(info) => return Ok(info),
                Err(error) => {
                    let terminal = if matches!(
                        error.code.as_str(),
                        "remote_device_revoked" | "relay_session_revoked"
                    ) {
                        Some(RemoteConnectionState::Revoked)
                    } else if error.code.contains("protocol") {
                        Some(RemoteConnectionState::Incompatible)
                    } else if is_relay_refusal_no_retry_code(error.code.as_str()) {
                        Some(RemoteConnectionState::Offline)
                    } else {
                        None
                    };
                    {
                        let mut state = self
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.record_error(&error);
                        state.transition(terminal.unwrap_or(RemoteConnectionState::Reconnecting));
                    }
                    if terminal.is_some() {
                        return Err(error);
                    }
                    last_error = Some(error);
                }
            }
        }
        let error = last_error.unwrap_or_else(|| {
            BackendError::offline(
                "remote_reselection_failed",
                "automatic remote route recovery failed",
            )
        });
        set_state(&self.state, RemoteConnectionState::Offline, Some(&error));
        Err(error)
    }

    fn cancel_reselection(&self) {
        self.reselection_generation.fetch_add(1, Ordering::AcqRel);
        self.reselection_active_id.store(0, Ordering::Release);
        #[cfg(not(target_family = "wasm"))]
        if let Some((_, handle)) = self
            .reselection_abort
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            handle.abort();
        }
    }

    /// Schedules background route recovery unless the disconnect was caused by
    /// a Relay limit or ban refusal. A refused Relay route must not trigger a
    /// competing background retry loop alongside the caller's own backoff.
    fn schedule_reselection_after_disconnect(
        &self,
        selected: &Shared<dyn RemoteTransport>,
        error: Option<&BackendError>,
        force: bool,
    ) {
        if let Some(error) = error
            && is_relay_refusal_no_retry_code(error.code.as_str())
        {
            set_state(&self.state, RemoteConnectionState::Offline, Some(error));
            return;
        }
        let snapshot = selected.state();
        if snapshot
            .last_error_code
            .as_deref()
            .is_some_and(is_relay_refusal_no_retry_code)
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.last_error_code = snapshot.last_error_code;
            state.last_error_message = snapshot.last_error_message;
            state.transition(RemoteConnectionState::Offline);
            return;
        }
        self.schedule_reselection(force);
    }

    fn schedule_reselection(&self, force: bool) {
        if !self.reselection_enabled.load(Ordering::Acquire) {
            return;
        }
        if force {
            // Supersede any stale background backoff loop that may still be
            // probing or waiting on the previous network interface.
            self.cancel_reselection();
        }
        let mut task_id = self.reselection_next_id.fetch_add(1, Ordering::AcqRel);
        if task_id == 0 {
            task_id = self.reselection_next_id.fetch_add(1, Ordering::AcqRel);
        }
        if force {
            self.reselection_active_id.store(task_id, Ordering::Release);
        } else if self
            .reselection_active_id
            .compare_exchange(0, task_id, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        struct ActiveReselectionGuard<'a> {
            active_id: &'a AtomicU64,
            task_id: u64,
            #[cfg(not(target_family = "wasm"))]
            abort_slot: &'a Mutex<Option<(u64, tokio::task::AbortHandle)>>,
        }
        impl Drop for ActiveReselectionGuard<'_> {
            fn drop(&mut self) {
                let _ = self.active_id.compare_exchange(
                    self.task_id,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                #[cfg(not(target_family = "wasm"))]
                {
                    let mut slot = self
                        .abort_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if slot.as_ref().is_some_and(|(id, _)| *id == self.task_id) {
                        *slot = None;
                    }
                }
            }
        }
        let transport = self.clone();
        let generation = self.reselection_generation.load(Ordering::Acquire);
        let task = async move {
            let _guard = ActiveReselectionGuard {
                active_id: transport.reselection_active_id.as_ref(),
                task_id,
                #[cfg(not(target_family = "wasm"))]
                abort_slot: transport.reselection_abort.as_ref(),
            };
            if let Ok(selected) = transport.selected().await
                && matches!(
                    selected.state().state,
                    RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                )
            {
                return;
            }
            let _ = transport.reselect_with_backoff(force, generation).await;
        };
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(handle) = spawn_background_abortable(task) else {
                let _ = self.reselection_active_id.compare_exchange(
                    task_id,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                return;
            };
            let mut slot = self
                .reselection_abort
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.reselection_active_id.load(Ordering::Acquire) == task_id {
                if let Some((_, previous)) = slot.replace((task_id, handle)) {
                    previous.abort();
                }
            } else {
                handle.abort();
            }
        }
        #[cfg(target_family = "wasm")]
        {
            spawn_background(task);
        }
    }
}

impl RemoteTransport for AutoRemoteTransport {
    /// One gate for the Auto connection whichever route it is on, so a
    /// Direct-to-Relay switch does not hand a backend a second set of slots.
    #[cfg(not(target_family = "wasm"))]
    fn rpc_gate(&self) -> Option<Arc<RemoteRpcGate>> {
        Some(self.rpc_gate.clone())
    }

    /// One catalogue mirror whichever route it is on: both routes reach the
    /// same runtime, and its catalogue epoch says when that stops being true.
    fn session_catalog(&self) -> Option<Arc<crate::SessionCatalogMirror>> {
        Some(self.session_catalog.clone())
    }

    fn update_subscription(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            selected.update_subscription(request).await
        })
    }

    fn probe_online(&self) -> BackendFuture<'_, bool> {
        Box::pin(async move {
            // The bounded candidate probe Auto mode chooses a Direct route
            // with, so a host that answers here is one this phone could
            // actually connect to. A route this phone cannot even build is not
            // an error to report: it is a route that did not answer.
            if !self.config.direct_candidates.is_empty()
                && let Ok(probe) = DirectWebSocketTransport::new(self.config.remote.clone())
                && probe
                    .probe_direct_candidates(self.config.direct_candidates.clone())
                    .await
                    .is_ok()
            {
                return Ok(true);
            }
            let Some(relay) = self.config.relay.clone() else {
                return Ok(false);
            };
            let Ok(transport) = RelayE2eeTransport::new(relay) else {
                return Ok(false);
            };
            Ok(transport.probe().await.is_ok())
        })
    }

    fn can_upgrade_to_direct(&self) -> BackendFuture<'_, bool> {
        Box::pin(async move {
            if self.active_route() != ActiveRemoteRoute::Relay
                || self.config.direct_candidates.is_empty()
            {
                return Ok(false);
            }
            let Ok(probe) = DirectWebSocketTransport::new(self.config.remote.clone()) else {
                return Ok(false);
            };
            Ok(probe
                .probe_direct_candidates(self.config.direct_candidates.clone())
                .await
                .is_ok())
        })
    }

    fn state(&self) -> RemoteConnectionSnapshot {
        // The selected transport owns its live connection lifecycle. Keep the
        // Auto wrapper's snapshot for probing/fallback only, so terminal
        // states such as a revoked device are never hidden by a stale Online
        // wrapper state.
        let wrapper_state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if matches!(
            wrapper_state.state,
            RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
        ) {
            return wrapper_state;
        }
        if let Some(selected) = self.selected.try_lock()
            && let Some(transport) = selected.as_ref()
        {
            return transport.state();
        }
        wrapper_state
    }

    fn server_info(&self) -> Option<RemoteServerInfoV2> {
        self.last_server_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn gateway_info(&self) -> Option<RemoteGatewayInfo> {
        self.last_gateway_info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
        Box::pin(async move {
            self.cancel_reselection();
            self.reselection_enabled.store(true, Ordering::Release);
            match self.connect_inner().await {
                Ok(info) => Ok(info),
                Err(error) => {
                    let state = if matches!(
                        error.code.as_str(),
                        "remote_device_revoked" | "relay_session_revoked"
                    ) {
                        RemoteConnectionState::Revoked
                    } else if error.code.contains("protocol") {
                        RemoteConnectionState::Incompatible
                    } else {
                        RemoteConnectionState::Offline
                    };
                    set_state(&self.state, state, Some(&error));
                    Err(error)
                }
            }
        })
    }

    fn disconnect(&self) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            self.reselection_enabled.store(false, Ordering::Release);
            self.cancel_reselection();
            let _guard = self.transition.lock().await;
            if let Some(selected) = self.selected.lock().await.take() {
                *self
                    .cursors
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = selected.cursors();
                selected.disconnect().await?;
            }
            *self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = ActiveRemoteRoute::None;
            set_state(&self.state, RemoteConnectionState::Offline, None);
            Ok(())
        })
    }

    fn request(&self, request: RemoteRpcRequestV2) -> BackendFuture<'_, RemoteRpcResponseV2> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.request(request).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }

    fn subscribe(
        &self,
        request: RemoteSubscribeRequestV2,
    ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.subscribe(request).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }

    fn attach(
        &self,
        request: RemoteAttachRequestV2,
    ) -> BackendFuture<'_, RemoteAttachmentAcceptedV2> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.attach(request).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }

    fn detach(&self, attachment_id: String) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.detach(attachment_id).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }

    fn send_binary(&self, frame: RemoteBinaryFrame) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.send_binary(frame).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }

    fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move {
            let selected = self.selected_for_event_wait().await?;
            let result = selected.next_event().await;
            match &result {
                Ok(Some(RemoteTransportEvent::Closed)) | Ok(None) => {
                    self.selected_close_reported.store(true, Ordering::Release);
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Ok(Some(RemoteTransportEvent::Control(RemoteControlMessageV2::Close(reason))))
                    if close_requires_reselection(reason) =>
                {
                    self.selected_close_reported.store(true, Ordering::Release);
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Ok(Some(RemoteTransportEvent::Control(RemoteControlMessageV2::Close(reason)))) => {
                    self.selected_close_reported.store(true, Ordering::Release);
                    let state = match reason.code {
                        RemoteCloseCode::UnsupportedVersion => RemoteConnectionState::Incompatible,
                        RemoteCloseCode::AuthenticationRequired
                        | RemoteCloseCode::DeviceRevoked => RemoteConnectionState::Revoked,
                        _ => RemoteConnectionState::Offline,
                    };
                    set_state(&self.state, state, None);
                }
                Err(error) if error.kind == BackendErrorKind::Offline => {
                    self.selected_close_reported.store(true, Ordering::Release);
                    self.schedule_reselection_after_disconnect(&selected, Some(error), false);
                }
                _ => {}
            }
            result
        })
    }

    fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move {
            let selected = self.selected_for_event_wait().await?;
            let result = selected.next_domain_event().await;
            match &result {
                Ok(Some(RemoteTransportEvent::Closed)) | Ok(None) => {
                    self.selected_close_reported.store(true, Ordering::Release);
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Ok(Some(RemoteTransportEvent::Control(RemoteControlMessageV2::Close(reason))))
                    if close_requires_reselection(reason) =>
                {
                    self.selected_close_reported.store(true, Ordering::Release);
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Ok(Some(RemoteTransportEvent::Control(RemoteControlMessageV2::Close(reason)))) => {
                    self.selected_close_reported.store(true, Ordering::Release);
                    let state = match reason.code {
                        RemoteCloseCode::UnsupportedVersion => RemoteConnectionState::Incompatible,
                        RemoteCloseCode::AuthenticationRequired
                        | RemoteCloseCode::DeviceRevoked => RemoteConnectionState::Revoked,
                        _ => RemoteConnectionState::Offline,
                    };
                    set_state(&self.state, state, None);
                }
                Err(error) if error.kind == BackendErrorKind::Offline => {
                    self.selected_close_reported.store(true, Ordering::Release);
                    self.schedule_reselection_after_disconnect(&selected, Some(error), false);
                }
                _ => {}
            }
            result
        })
    }

    fn next_binary_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.next_binary_event().await;
            match &result {
                Ok(Some(RemoteTransportEvent::Closed)) | Ok(None) => {
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Err(error) if error.kind == BackendErrorKind::Offline => {
                    self.schedule_reselection_after_disconnect(&selected, Some(error), false);
                }
                _ => {}
            }
            result
        })
    }

    fn next_binary_event_for(
        &self,
        stream_id: Option<String>,
    ) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.next_binary_event_for(stream_id).await;
            match &result {
                Ok(Some(RemoteTransportEvent::Closed)) | Ok(None) => {
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Err(error) if error.kind == BackendErrorKind::Offline => {
                    self.schedule_reselection_after_disconnect(&selected, Some(error), false);
                }
                _ => {}
            }
            result
        })
    }

    fn next_bot_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.next_bot_event().await;
            match &result {
                Ok(Some(RemoteTransportEvent::Closed)) | Ok(None) => {
                    self.schedule_reselection_after_disconnect(&selected, None, false);
                }
                Err(error) if error.kind == BackendErrorKind::Offline => {
                    self.schedule_reselection_after_disconnect(&selected, Some(error), false);
                }
                _ => {}
            }
            result
        })
    }

    fn heartbeat(&self) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.heartbeat().await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), true);
            }
            result
        })
    }

    fn heartbeat_with_timeout(&self, timeout: Duration) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.heartbeat_with_timeout(timeout).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), true);
            }
            result
        })
    }

    fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal) {
        let resumed_from_background = match &signal {
            RemoteLifecycleSignal::AppBackgrounded => {
                self.app_backgrounded.store(true, Ordering::Release);
                false
            }
            RemoteLifecycleSignal::AppResumed => {
                self.app_backgrounded.swap(false, Ordering::AcqRel)
            }
            _ => false,
        };
        let is_recovery_signal = matches!(
            &signal,
            RemoteLifecycleSignal::NetworkChanged
                | RemoteLifecycleSignal::ComputerResumed
                | RemoteLifecycleSignal::AppResumed
                | RemoteLifecycleSignal::VisibilityChanged { visible: true }
        );
        if is_recovery_signal {
            if let Some(force) =
                auto_lifecycle_reselection(&signal, self.state().state, resumed_from_background)
            {
                // A real network change probes Direct before Relay. Resume
                // signals only recover a degraded route, so an initial or
                // duplicate visibility event cannot invalidate an in-flight
                // mutation on a healthy socket.
                self.schedule_reselection(force);
            }
            return;
        }
        let transport = self.clone();
        spawn_background(async move {
            if let Ok(selected) = transport.selected().await {
                // Background/suspend signals only degrade the active route;
                // forwarding a reconnecting signal and then replacing the
                // route would start two competing reconnect loops.
                selected.apply_lifecycle_signal(signal);
            }
        });
    }

    fn cursors(&self) -> Vec<RemoteStreamCursor> {
        self.cursors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn seed_cursors(&self, cursors: Vec<RemoteStreamCursor>) {
        *self
            .cursors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cursors;
    }

    fn set_replay_timelines(&self, cursors: Vec<vibex_core::RemoteAgentTimelineCursor>) {
        *self
            .replay_timelines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cursors;
    }

    fn clear_unknown_mutation(&self, request_id: &RequestId) {
        let transport = self.clone();
        let request_id = request_id.clone();
        spawn_background(async move {
            if let Ok(selected) = transport.selected().await {
                selected.clear_unknown_mutation(&request_id);
            }
        });
    }

    fn acknowledge_domain_resync(&self, domain: &str, generation: u64, sequence: u64) {
        let transport = self.clone();
        let domain = domain.to_string();
        spawn_background(async move {
            if let Ok(selected) = transport.selected().await {
                selected.acknowledge_domain_resync(&domain, generation, sequence);
            }
        });
    }

    fn set_device_rpc_handler(&self, handler: Option<DeviceRpcHandler>) {
        *self
            .device_rpc_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler.clone();
        let transport = self.clone();
        spawn_background(async move {
            if let Ok(selected) = transport.selected().await {
                selected.set_device_rpc_handler(handler);
            }
        });
    }

    fn set_phone_frame_ack_handler(&self, handler: Option<PhoneFrameAckHandler>) {
        *self
            .phone_frame_ack_handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handler.clone();
        let transport = self.clone();
        spawn_background(async move {
            if let Ok(selected) = transport.selected().await {
                selected.set_phone_frame_ack_handler(handler);
            }
        });
    }

    fn is_relay_route(&self) -> bool {
        matches!(self.active_route(), ActiveRemoteRoute::Relay)
    }

    fn send_device_rpc_response(
        &self,
        response: RemoteDeviceRpcResponseV2,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.send_device_rpc_response(response).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }

    fn send_device_event(&self, event: RemoteDeviceEventV2) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            let selected = self.selected_for_operation().await?;
            let result = selected.send_device_event(event).await;
            if let Err(error) = &result
                && error.kind == BackendErrorKind::Offline
            {
                self.schedule_reselection_after_disconnect(&selected, Some(error), false);
            }
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        DeviceId, ErrorCategory, RemoteProtocolError, RemoteProtocolVersion,
        RemoteRpcResultMetadata,
    };

    fn test_config(url: &str) -> RemoteClientConfig {
        RemoteClientConfig::new(
            url,
            RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "token".to_string(),
            },
        )
    }

    fn replay_server_info(capabilities: &[&str]) -> RemoteServerInfoV2 {
        RemoteServerInfoV2 {
            server_id: "srv-test".to_string(),
            server_identity_public_key: "pub-test".to_string(),
            desktop_version: "0.1.16".to_string(),
            protocol_range: vibex_core::RemoteProtocolVersionRange::v2(),
            selected_protocol: vibex_core::RemoteProtocolVersion::foundation(),
            server_ephemeral_public_key: "eph-test".to_string(),
            session_key_confirmation: "conf-test".to_string(),
            capabilities: capabilities.iter().map(|value| value.to_string()).collect(),
            enabled_features: Vec::new(),
            device_permissions: Vec::new(),
            server_kind: vibex_core::RemoteServerKind::Desktop,
            server_display_name: "Test Server".to_string(),
            device_display_name: "Test Device".to_string(),
            session_epoch: 1,
            connection_id: vibex_core::RequestId::new(),
            server_time_ms: 0,
        }
    }

    /// A handshake names what it holds only to a server that replays; an
    /// older one is sent the subscription it always was, without the field.
    #[test]
    fn a_handshake_asks_for_replay_only_from_a_server_that_replays() {
        let config = test_config("http://127.0.0.1:1");
        let transport = DirectWebSocketTransport {
            inner: Shared::new(TransportInner::new(&config)),
            config,
        };
        let session = vibex_core::VibexSessionId::new();
        let cursor = vibex_core::RemoteAgentTimelineCursor {
            session_id: session,
            after_sequence: 41,
        };
        // A transport that holds nothing asks for nothing, so the server keeps
        // every handoff resync.
        let replaying = replay_server_info(&[vibex_core::REMOTE_CAPABILITY_EVENT_REPLAY_V1]);
        assert_eq!(transport.inner.replay_request(&replaying), None);
        transport.set_replay_timelines(vec![cursor.clone()]);

        let old_server = replay_server_info(&[vibex_core::REMOTE_CAPABILITY_CATALOG_DELTA_V1]);
        assert_eq!(transport.inner.replay_request(&old_server), None);
        let request = RemoteSubscribeRequestV2 {
            subscription_id: "s".to_string(),
            topics: Vec::new(),
            session_ids: None,
            cursors: Vec::new(),
            replay: transport.inner.replay_request(&old_server),
        };
        assert!(
            serde_json::to_value(&request)
                .unwrap()
                .get("replay")
                .is_none()
        );

        let new_server = replay_server_info(&[vibex_core::REMOTE_CAPABILITY_EVENT_REPLAY_V1]);
        let replay = transport.inner.replay_request(&new_server).unwrap();
        assert_eq!(replay.timelines, vec![cursor.clone()]);
        assert_eq!(replay.catalog, None, "no committed catalogue yet");

        transport
            .session_catalog()
            .unwrap()
            .seed(vibex_backend::SessionCatalogSnapshot {
                catalog_epoch: 9,
                revision: 12,
                sessions: Vec::new(),
            });
        let replay = transport.inner.replay_request(&new_server).unwrap();
        assert_eq!(
            replay.catalog,
            Some(vibex_core::RemoteCatalogCursor {
                catalog_epoch: 9,
                revision: 12
            })
        );

        // An owner's seed (Auto) names the catalogue for one handshake only.
        transport.seed_replay(vibex_core::RemoteReplayCursors {
            timelines: vec![cursor],
            catalog: Some(vibex_core::RemoteCatalogCursor {
                catalog_epoch: 3,
                revision: 4,
            }),
        });
        let seeded = transport.inner.replay_request(&new_server).unwrap();
        assert_eq!(seeded.catalog.map(|catalog| catalog.revision), Some(4));
        let next = transport.inner.replay_request(&new_server).unwrap();
        assert_eq!(next.catalog.map(|catalog| catalog.revision), Some(12));
    }

    #[test]
    fn a_final_handshake_close_surfaces_instead_of_reading_as_a_dropped_socket() {
        let close = |code, retry| RemoteCloseReason {
            code,
            message: "closed".to_string(),
            retry,
        };
        assert_eq!(
            handshake_close_error(&close(
                RemoteCloseCode::PolicyViolation,
                RemoteRetryClass::Never
            ))
            .unwrap()
            .code,
            "remote_handshake_refused"
        );
        assert_eq!(
            handshake_close_error(&close(
                RemoteCloseCode::DeviceRevoked,
                RemoteRetryClass::Never
            ))
            .unwrap()
            .code,
            "remote_device_revoked"
        );
        // A close that invites a retry keeps the transient path.
        for (code, retry) in [
            (
                RemoteCloseCode::AuthenticationRequired,
                RemoteRetryClass::RefreshAuthentication,
            ),
            (
                RemoteCloseCode::PolicyViolation,
                RemoteRetryClass::Reconnect,
            ),
            (RemoteCloseCode::ProtocolError, RemoteRetryClass::Never),
        ] {
            assert!(handshake_close_error(&close(code, retry)).is_none());
        }
    }

    #[test]
    fn remote_client_defaults_to_the_installed_mobile_product_identity() {
        let config = test_config("https://desktop.example");
        assert_eq!(config.client_id, "vibex-mobile");
        assert_eq!(config.client_type, vibex_core::RemoteClientType::Mobile);
    }

    /// A host delivers lifecycle signals synchronously from its UI thread, and
    /// that thread is not a Tokio worker. Recovery work the signal starts must
    /// still be scheduled: a bare `tokio::spawn` there panics with "there is no
    /// reactor running", and on Android a panic on the render thread aborts the
    /// process — the app closes, or paints black, the moment a phone returns to
    /// a connection that had already dropped.
    #[test]
    fn lifecycle_signal_from_a_host_thread_schedules_recovery_without_panicking() {
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote: test_config("https://desktop.example"),
            direct_candidates: vec![DirectCandidate {
                url: "https://desktop.example".to_string(),
                label: "direct".to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: None,
        })
        .expect("a bounded Direct candidate is a valid Auto configuration");
        // A connection that was live marks automatic recovery enabled; that is
        // what turns a resume into the reselection this test exercises.
        transport.reselection_enabled.store(true, Ordering::Release);
        // Every state but `Online` reaches the reselection arm, and that is the
        // arm a phone takes when it comes back to a socket that had gone away.
        assert_ne!(transport.state().state, RemoteConnectionState::Online);
        transport.apply_lifecycle_signal(RemoteLifecycleSignal::AppResumed);
    }

    /// A Relay limit error must neither call the Relay "self-hosted" (the
    /// official one sends the same codes) nor hide an address ban behind a
    /// generic rate limit.
    #[test]
    fn relay_limit_errors_name_the_relay_and_recognise_bans() {
        let official = vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN;
        let banned = map_relay_error_for_url(
            official,
            RelayError::new(
                RelayErrorCode::RateLimit,
                vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
            ),
        );
        assert_eq!(banned.code, vibex_core::RELAY_NETWORK_BLOCKED_CODE);
        assert!(banned.message.contains("temporarily blocked this network"));

        let daily = map_relay_error(RelayError::new(
            RelayErrorCode::BandwidthLimit,
            vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
        ));
        assert_eq!(daily.code, vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE);
        assert!(daily.message.contains("00:00 UTC"));

        for code in [
            RelayErrorCode::RateLimit,
            RelayErrorCode::BandwidthLimit,
            RelayErrorCode::QueueLimit,
            RelayErrorCode::ConnectionLimit,
        ] {
            let limited = map_relay_error_for_url(
                official,
                RelayError::new(code, "relay connection attempts are rate limited"),
            );
            assert_eq!(limited.code, code.as_str());
            assert_eq!(
                limited.message,
                "the Relay rejected the connection at one of its limits"
            );
            assert!(!limited.message.contains("self-hosted"));
        }
    }

    #[test]
    fn relay_invalid_room_reports_host_not_connected_to_room() {
        let mapped = map_relay_error(RelayError::new(
            RelayErrorCode::InvalidRoom,
            "room does not exist",
        ));
        assert_eq!(mapped.code, RelayErrorCode::InvalidRoom.as_str());
        assert_eq!(
            mapped.message,
            "remote host is offline or not connected to this relay room"
        );
    }

    #[tokio::test]
    async fn next_server_info_preserves_transient_handshake_close_reason() {
        struct ScriptedReader(std::collections::VecDeque<Option<WireMessage>>);
        impl WireReader for ScriptedReader {
            fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>> {
                let next = self.0.pop_front().flatten();
                Box::pin(async move { Ok(next) })
            }
        }

        let close_frame = serde_json::to_string(&RemoteJsonMessageV2::Control(
            RemoteControlMessageV2::Close(RemoteCloseReason {
                code: RemoteCloseCode::ProtocolError,
                message: "RemoteGateway connection limit was reached".to_string(),
                retry: RemoteRetryClass::Never,
            }),
        ))
        .unwrap();
        let mut reader = ScriptedReader(std::collections::VecDeque::from([
            Some(WireMessage::Text(close_frame)),
            Some(WireMessage::Closed),
        ]));
        let err = next_server_info(&mut reader).await.unwrap_err();
        assert_eq!(err.code, "remote_socket_closed");
        assert!(
            err.message
                .contains("RemoteGateway connection limit was reached"),
            "close reason should not be discarded: {}",
            err.message
        );
    }

    /// Every backend on one connection must draw from one gate: clones of a
    /// transport share it, and an Auto transport keeps one across routes.
    #[test]
    fn transport_clones_share_one_rpc_gate() {
        let direct = DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();
        let direct_clone = direct.clone();
        assert!(Arc::ptr_eq(
            &direct.rpc_gate().unwrap(),
            &direct_clone.rpc_gate().unwrap()
        ));
        let other = DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();
        assert!(!Arc::ptr_eq(
            &direct.rpc_gate().unwrap(),
            &other.rpc_gate().unwrap()
        ));

        let auto = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote: test_config("https://desktop.example"),
            direct_candidates: vec![DirectCandidate {
                url: "https://desktop.example".to_string(),
                label: "direct".to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: None,
        })
        .unwrap();
        let auto_clone = auto.clone();
        assert!(Arc::ptr_eq(
            &auto.rpc_gate().unwrap(),
            &auto_clone.rpc_gate().unwrap()
        ));
    }

    #[tokio::test]
    async fn rpc_gate_keeps_reserved_slots_for_critical_rpcs() {
        let gate = RemoteRpcGate::default();
        let mut held = Vec::new();
        for _ in 0..DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS - CLIENT_PRIORITY_RESERVED_RPCS {
            held.push(gate.acquire(RemoteRpcPriority::Normal).await.unwrap());
        }
        // Ordinary work has filled its share; it waits, critical work does not.
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                gate.acquire(RemoteRpcPriority::Normal)
            )
            .await
            .is_err()
        );
        for _ in 0..CLIENT_PRIORITY_RESERVED_RPCS {
            held.push(
                tokio::time::timeout(
                    Duration::from_millis(20),
                    gate.acquire(RemoteRpcPriority::Critical),
                )
                .await
                .expect("a critical RPC must get a reserved slot")
                .unwrap(),
            );
        }
        assert_eq!(gate.available(), 0);
        drop(held);
        assert_eq!(gate.available(), DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS);
    }

    #[test]
    fn secure_context_policy_allows_only_explicit_loopback_exception() {
        let auth = test_config("https://desktop.example").auth;
        let config = RemoteClientConfig::new("http://192.168.1.5:8080", auth.clone());
        assert_eq!(
            config.validate().unwrap_err().code,
            "remote_secure_context_required"
        );
        let mut local = RemoteClientConfig::new("http://localhost:8080", auth);
        assert!(local.validate().is_err());
        local.allow_insecure_local_dev = true;
        assert!(local.validate().is_ok());

        let query = test_config("https://desktop.example?authToken=secret");
        assert_eq!(
            query.validate().unwrap_err().code,
            "remote_url_secret_boundary_invalid"
        );
    }

    #[test]
    fn endpoint_paths_normalize_ws_schemes_and_absolute_gateway_paths() {
        let base = Url::parse("wss://desktop.example/prefix").unwrap();
        assert_eq!(
            endpoint_url(&base, "/api/v2/ws-ticket").unwrap().as_str(),
            "https://desktop.example/api/v2/ws-ticket"
        );
        assert_eq!(
            websocket_endpoint(&base, "/ws/v2").unwrap().as_str(),
            "wss://desktop.example/ws/v2"
        );
    }

    #[test]
    fn rejected_http_pairing_error_does_not_masquerade_as_offline() {
        let body = serde_json::json!({
            "error": VibexError::new(
                ErrorCategory::Remote,
                "remote_pairing_offer_already_claimed",
                "pairing offer has already been claimed",
            )
        });

        let error = map_http_error(400, Some(body));

        assert_eq!(error.kind, BackendErrorKind::Failed);
        assert_eq!(error.code, "remote_pairing_offer_already_claimed");
    }

    #[test]
    fn rejected_relay_pairing_error_does_not_masquerade_as_offline() {
        let request_id = RequestId::new();
        let correlation_id = CorrelationId::new();
        let value = serde_json::to_value(RemoteRpcResponseV2 {
            request_id: request_id.clone(),
            correlation_id: Some(correlation_id.clone()),
            payload: None,
            error: Some(RemoteProtocolError::from_error(VibexError::new(
                ErrorCategory::Remote,
                "remote_pairing_offer_already_claimed",
                "pairing offer has already been claimed",
            ))),
            metadata: RemoteRpcResultMetadata::default(),
            completed_at_ms: unix_timestamp_ms(),
        })
        .unwrap();

        let error =
            decode_relay_pairing_claim_response(value, &request_id, &correlation_id).unwrap_err();

        assert_eq!(error.kind, BackendErrorKind::Failed);
        assert_eq!(error.code, "remote_pairing_offer_already_claimed");
    }

    #[test]
    fn control_waiters_do_not_accept_unrelated_pongs() {
        let pong = RemoteControlMessageV2::Pong(RemotePing {
            nonce: 7,
            sent_at_ms: 0,
        });
        assert!(!ControlWaitKind::Subscribe("subscription".to_string()).matches(&pong));
        assert!(!ControlWaitKind::Heartbeat(8).matches(&pong));
        assert!(ControlWaitKind::Heartbeat(7).matches(&pong));
    }

    #[test]
    fn inbound_events_fan_out_to_all_waiting_consumers() {
        let config = test_config("https://desktop.example");
        let inner = Shared::new(TransportInner::new(&config));
        let (first_sender, first_receiver) = oneshot::channel();
        let (second_sender, second_receiver) = oneshot::channel();
        inner
            .event_waiters
            .lock()
            .unwrap()
            .extend([first_sender, second_sender]);
        push_event(&inner, RemoteTransportEvent::Closed);

        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert!(matches!(
            runtime.block_on(first_receiver).unwrap(),
            Some(RemoteTransportEvent::Closed)
        ));
        assert!(matches!(
            runtime.block_on(second_receiver).unwrap(),
            Some(RemoteTransportEvent::Closed)
        ));
    }

    #[test]
    fn binary_queue_selects_the_requested_stream_without_stealing_another() {
        let config = test_config("https://desktop.example");
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let first = RemoteBinaryFrame {
            header: vibex_core::RemoteBinaryFrameHeader {
                protocol_version: RemoteProtocolVersionRange::v2().max,
                kind: vibex_core::RemoteBinaryFrameKind::TerminalOutput,
                stream_id: "terminal-a".to_string(),
                request_id: None,
                generation: 1,
                sequence: 1,
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: false,
                checksum_sha256: None,
                payload_length: 1,
            },
            payload: vec![b'a'],
        };
        let second = RemoteBinaryFrame {
            header: vibex_core::RemoteBinaryFrameHeader {
                stream_id: "terminal-b".to_string(),
                sequence: 1,
                ..first.header.clone()
            },
            payload: vec![b'b'],
        };
        push_event(
            &transport.inner,
            RemoteTransportEvent::Binary(first.clone()),
        );
        push_event(
            &transport.inner,
            RemoteTransportEvent::Binary(second.clone()),
        );

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let selected = runtime
            .block_on(transport.next_binary_event_for(Some("terminal-b".to_string())))
            .unwrap();
        assert!(matches!(
            selected,
            Some(RemoteTransportEvent::Binary(frame)) if frame.header.stream_id == "terminal-b"
        ));
        let remaining = runtime
            .block_on(transport.next_binary_event_for(Some("terminal-a".to_string())))
            .unwrap();
        assert!(matches!(
            remaining,
            Some(RemoteTransportEvent::Binary(frame)) if frame.header.stream_id == "terminal-a"
        ));
    }

    #[test]
    fn failed_control_send_removes_waiter() {
        let config = test_config("https://desktop.example");
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let result = runtime.block_on(transport.send_and_wait_control(
            ControlWaitKind::Heartbeat(42),
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::Ping(RemotePing {
                nonce: 42,
                sent_at_ms: 0,
            })),
        ));
        assert_eq!(result.unwrap_err().code, "remote_socket_down");
        assert!(transport.inner.control_waiters.lock().unwrap().is_empty());
    }

    #[test]
    fn domain_queue_overflow_publishes_resync_instead_of_a_false_contiguous_event() {
        let mut config = test_config("https://desktop.example");
        config.event_queue_capacity = 1;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let make_event = |sequence| {
            RemoteTransportEvent::Event(RemoteInboundEvent {
                event: RemoteEventV2 {
                    event_id: vibex_core::EventId::new(),
                    channel: "agent_session".to_string(),
                    generation: 1,
                    sequence,
                    correlation_id: None,
                    payload: None,
                    emitted_at_ms: 0,
                },
                decision: SyncDecision::Apply,
            })
        };
        push_event(&transport.inner, make_event(1));
        push_event(&transport.inner, make_event(2));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let event = runtime
            .block_on(transport.next_domain_event())
            .unwrap()
            .expect("resync marker");
        assert!(matches!(
            event,
            RemoteTransportEvent::Event(RemoteInboundEvent {
                decision: SyncDecision::Resync { .. },
                ..
            })
        ));
    }

    /// A replay that overflows the queue before the app drains it must not
    /// take the handshake's resync notices with it.
    #[test]
    fn domain_queue_overflow_keeps_queued_resync_notices() {
        let mut config = test_config("https://desktop.example");
        config.event_queue_capacity = 2;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        push_event(
            &transport.inner,
            RemoteTransportEvent::Control(RemoteControlMessageV2::ResyncRequired(
                vibex_core::RemoteResyncRequired {
                    domain: "git".to_string(),
                    generation: 1,
                    reason: "route handoff".to_string(),
                    authoritative_operation: "git".to_string(),
                },
            )),
        );
        for sequence in 1..=3 {
            push_event(
                &transport.inner,
                RemoteTransportEvent::Event(RemoteInboundEvent {
                    event: RemoteEventV2 {
                        event_id: vibex_core::EventId::new(),
                        channel: "agent_session".to_string(),
                        generation: 1,
                        sequence,
                        correlation_id: None,
                        payload: None,
                        emitted_at_ms: 0,
                    },
                    decision: SyncDecision::Apply,
                }),
            );
        }
        let queued = transport.inner.events.lock().unwrap();
        assert!(queued.iter().any(|event| matches!(
            event,
            RemoteTransportEvent::Control(RemoteControlMessageV2::ResyncRequired(resync))
                if resync.domain == "git"
        )));
        assert!(queued.iter().any(|event| matches!(
            event,
            RemoteTransportEvent::Event(RemoteInboundEvent {
                decision: SyncDecision::Resync { .. },
                ..
            })
        )));
    }

    #[test]
    fn projection_invalidation_burst_coalesces_without_pausing_agent_events() {
        let mut config = test_config("https://desktop.example");
        config.event_queue_capacity = 1;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let dispatch = |channel: &str, sequence: u64| {
            let message = RemoteJsonMessageV2::Event(RemoteEventV2 {
                event_id: vibex_core::EventId::new(),
                channel: channel.to_string(),
                generation: 1,
                sequence,
                correlation_id: None,
                payload: None,
                emitted_at_ms: 0,
            });
            dispatch_text(&transport.inner, &serde_json::to_string(&message).unwrap());
        };

        dispatch("agent_session", 1);
        dispatch("file", 1);
        dispatch("file", 3);
        dispatch("sidebar", 2);
        dispatch("sidebar", 4);
        dispatch("git", 7);

        assert!(!transport.inner.sync.lock().unwrap().is_paused());
        let queued = transport.inner.events.lock().unwrap();
        assert_eq!(queued.len(), 4);
        let channels = queued
            .iter()
            .filter_map(|event| match event {
                RemoteTransportEvent::Event(inbound) => {
                    Some((inbound.event.channel.as_str(), inbound.event.sequence))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            channels,
            vec![
                ("agent_session", 1),
                ("file", 3),
                ("sidebar", 4),
                ("git", 7)
            ]
        );
    }

    #[test]
    fn a_reconnected_agent_stream_is_not_read_as_a_duplicate_replay() {
        let config = test_config("https://desktop.example");
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let dispatch = |channel: &str, generation: u64, sequence: u64| {
            let message = RemoteJsonMessageV2::Event(RemoteEventV2 {
                event_id: vibex_core::EventId::new(),
                channel: channel.to_string(),
                generation,
                sequence,
                correlation_id: None,
                payload: None,
                emitted_at_ms: 0,
            });
            dispatch_text(&transport.inner, &serde_json::to_string(&message).unwrap());
        };
        // The first connection carried the timeline up to sequence 40.
        dispatch("agent_session", 7, 1);
        {
            let mut sync = transport.inner.sync.lock().unwrap();
            sync.apply_snapshot("agent_session", 7, 40, None).unwrap();
        }
        // The next socket numbers its first timeline event 1 again, exactly as
        // both Gateway pumps start their per-connection counter over.
        transport.inner.events.lock().unwrap().clear();
        {
            let mut sync = transport.inner.sync.lock().unwrap();
            sync.rewind_connection_channel("agent_session");
        }
        dispatch("agent_session", 7, 1);

        let queued = transport.inner.events.lock().unwrap();
        assert!(
            matches!(
                queued.front(),
                Some(RemoteTransportEvent::Event(RemoteInboundEvent {
                    decision: SyncDecision::Apply,
                    ..
                }))
            ),
            "an event of the new connection must be applied, not dropped as a replay"
        );
    }

    #[test]
    fn auto_candidate_selection_prefers_latency_then_priority() {
        let info = RemoteGatewayInfo {
            server_id: "server_1".to_string(),
            server_identity_public_key: "key".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            ws_path: "/ws/v2".to_string(),
            pairing_claim_path: "/api/v2/pairing/claim".to_string(),
            ws_ticket_path: "/api/v2/ws-ticket".to_string(),
            deployment_mode: "lan".to_string(),
            server_kind: vibex_core::RemoteServerKind::Desktop,
            server_display_name: "dev".to_string(),
            tls_policy: "trusted_https_proxy".to_string(),
            session_epoch: 1,
            enabled_features: vec![],
            proof_challenge: String::new(),
        };
        let result = choose_direct_candidate(vec![
            CandidateProbeResult {
                candidate: DirectCandidate {
                    url: "https://tailnet".to_string(),
                    label: "tailnet".to_string(),
                    priority: 0,
                    tls_certificate_der: None,
                },
                latency_ms: 12,
                info: info.clone(),
            },
            CandidateProbeResult {
                candidate: DirectCandidate {
                    url: "https://lan".to_string(),
                    label: "lan".to_string(),
                    priority: 5,
                    tls_certificate_der: None,
                },
                latency_ms: 4,
                info: info.clone(),
            },
        ])
        .unwrap();
        assert_eq!(result.candidate.label, "lan");
        assert_eq!(
            RemoteProtocolVersion { major: 2, minor: 0 },
            info.protocol_range.max
        );
    }

    #[test]
    fn backoff_is_deterministic_and_bounded() {
        let mut config = test_config("https://desktop.example");
        config.reconnect_initial = Duration::from_millis(100);
        config.reconnect_max = Duration::from_millis(500);
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let first = transport.backoff_delay(4);
        assert_eq!(first, transport.backoff_delay(4));
        assert!(first <= Duration::from_millis(500));
        assert!(transport.backoff_delay(0) >= Duration::from_millis(80));
    }

    #[test]
    fn auto_lifecycle_keeps_online_socket_for_resume_signals() {
        for signal in [
            RemoteLifecycleSignal::VisibilityChanged { visible: true },
            RemoteLifecycleSignal::ComputerResumed,
            RemoteLifecycleSignal::AppResumed,
        ] {
            assert_eq!(
                auto_lifecycle_reselection(&signal, RemoteConnectionState::Online, false),
                None
            );
            assert_eq!(
                auto_lifecycle_reselection(&signal, RemoteConnectionState::Degraded, false),
                Some(false)
            );
        }
        assert_eq!(
            auto_lifecycle_reselection(
                &RemoteLifecycleSignal::NetworkChanged,
                RemoteConnectionState::Online,
                false,
            ),
            Some(true)
        );
    }

    #[test]
    fn auto_lifecycle_reselects_online_route_after_mobile_background() {
        assert_eq!(
            auto_lifecycle_reselection(
                &RemoteLifecycleSignal::AppResumed,
                RemoteConnectionState::Online,
                true,
            ),
            Some(true)
        );
        assert_eq!(
            auto_lifecycle_reselection(
                &RemoteLifecycleSignal::AppResumed,
                RemoteConnectionState::Revoked,
                true,
            ),
            None
        );
    }

    #[test]
    fn relay_transport_requires_mobile_protocol_capabilities() {
        let mut info = RelayEndpointInfo {
            service_name: "Relay".to_string(),
            server_version: "0.1.1".to_string(),
            protocol_version: vibex_core::RelayProtocolVersion::foundation(),
            features: RelayEndpointFeatures {
                pc_websocket: true,
                device_websocket: true,
                websocket_frames: true,
                http_pair_bridge: true,
                http_command_bridge: true,
                phone_live_preview: true,
            },
            limits: RelayEndpointLimits {
                max_total_connections: 10,
                max_body_bytes: 1024,
                max_queue_bytes_per_connection: 1024,
                max_bandwidth_bytes_per_window: 1024,
            },
            traffic_quota: vibex_core::RelayTrafficQuotaStatus::default(),
        };
        info.validate_transport_capabilities().unwrap();

        info.traffic_quota.exceeded = true;
        assert_eq!(
            info.validate_transport_capabilities().unwrap_err().code,
            RelayErrorCode::TrafficLimitExceeded.as_str()
        );
        info.traffic_quota.exceeded = false;

        info.features.websocket_frames = false;
        assert_eq!(
            info.validate_transport_capabilities().unwrap_err().code,
            "relay_transport_unavailable"
        );
    }

    #[test]
    fn relay_endpoint_info_defaults_phone_live_preview_true_when_omitted() {
        let legacy: RelayEndpointInfo = serde_json::from_value(serde_json::json!({
            "serviceName": "Relay",
            "serverVersion": "0.1.13",
            "protocolVersion": { "major": 0, "minor": 5 },
            "features": {
                "pcWebsocket": true,
                "deviceWebsocket": true,
                "websocketFrames": true,
                "httpPairBridge": true,
                "httpCommandBridge": true
            },
            "limits": {
                "maxBodyBytes": 1024
            }
        }))
        .unwrap();
        assert!(legacy.features.phone_live_preview);

        let restricted: RelayEndpointInfo = serde_json::from_value(serde_json::json!({
            "serviceName": "Relay",
            "serverVersion": "0.1.13",
            "protocolVersion": { "major": 0, "minor": 5 },
            "features": {
                "pcWebsocket": true,
                "deviceWebsocket": true,
                "websocketFrames": true,
                "httpPairBridge": true,
                "httpCommandBridge": true,
                "phoneLivePreview": false
            },
            "limits": {
                "maxBodyBytes": 1024
            }
        }))
        .unwrap();
        assert!(!restricted.features.phone_live_preview);
    }

    #[test]
    fn relay_traffic_limit_error_distinguishes_official_and_self_hosted_origins() {
        let official = relay_traffic_limit_error(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN);
        assert_eq!(
            official.code,
            vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE
        );
        assert_eq!(official.kind, BackendErrorKind::Offline);

        let self_hosted = relay_traffic_limit_error("https://relay.example.com");
        assert_eq!(
            self_hosted.code,
            RelayErrorCode::TrafficLimitExceeded.as_str()
        );
        assert_eq!(self_hosted.kind, BackendErrorKind::Offline);

        let http_err = map_http_error(
            503,
            Some(
                serde_json::to_value(RelayError::new(
                    RelayErrorCode::TrafficLimitExceeded,
                    "Relay traffic limit has been reached",
                ))
                .unwrap(),
            ),
        );
        assert_eq!(http_err.code, RelayErrorCode::TrafficLimitExceeded.as_str());
        let upgraded =
            upgrade_relay_error_for_url(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN, http_err);
        assert_eq!(
            upgraded.code,
            vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE
        );
    }

    /// Drives a future on the calling thread, which — like GPUI's foreground
    /// (`main`) and background executors — has no ambient Tokio runtime.
    #[cfg(not(target_family = "wasm"))]
    fn drive_outside_tokio<F: std::future::Future>(future: F) -> F::Output {
        struct ThreadWaker(std::thread::Thread);
        impl std::task::Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }

            fn wake_by_ref(self: &Arc<Self>) {
                self.0.unpark();
            }
        }

        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test must run outside any Tokio runtime"
        );
        let waker = std::task::Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut context = TaskContext::from_waker(&waker);
        let mut future = Box::pin(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn timeout_future_and_sleep_run_when_polled_from_a_foreign_executor() {
        let ready = drive_outside_tokio(timeout_future(Duration::from_secs(1), async { 42u8 }));
        assert_eq!(ready, Some(42));

        let expired: Option<()> = drive_outside_tokio(timeout_future(
            Duration::from_millis(10),
            std::future::pending(),
        ));
        assert_eq!(expired, None);

        drive_outside_tokio(sleep_for(Duration::from_millis(10)));
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn auto_transport_surfaces_explicit_direct_errors_without_relay() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = serde_json::json!({
                    "error": VibexError::new(
                        vibex_core::ErrorCategory::Remote,
                        "remote_rate_limited",
                        "too many auth attempts",
                    )
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });

        let mut remote = test_config(&format!("http://{addr}"));
        remote.allow_insecure_local_dev = true;
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote,
            direct_candidates: vec![DirectCandidate {
                url: format!("http://{addr}"),
                label: "direct".to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: None,
        })
        .unwrap();

        let err = transport.connect().await.unwrap_err();
        let _ = server.await;
        assert_eq!(err.code, "remote_rate_limited");
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn auto_transport_heartbeat_offline_forces_disconnect_of_stale_online_selected_transport()
    {
        struct StaleOnlineHeartbeatTransport {
            disconnected: Arc<AtomicBool>,
        }

        impl RemoteTransport for StaleOnlineHeartbeatTransport {
            fn probe_online(&self) -> BackendFuture<'_, bool> {
                Box::pin(async { Ok(true) })
            }

            fn state(&self) -> RemoteConnectionSnapshot {
                let mut snapshot = RemoteConnectionSnapshot::default();
                snapshot.transition(if self.disconnected.load(Ordering::Acquire) {
                    RemoteConnectionState::Offline
                } else {
                    RemoteConnectionState::Online
                });
                snapshot
            }

            fn server_info(&self) -> Option<RemoteServerInfoV2> {
                Some(RemoteServerInfoV2 {
                    server_id: "srv-test".to_string(),
                    server_identity_public_key: "pub-test".to_string(),
                    desktop_version: "0.1.11".to_string(),
                    protocol_range: vibex_core::RemoteProtocolVersionRange::v2(),
                    selected_protocol: vibex_core::RemoteProtocolVersion::foundation(),
                    server_ephemeral_public_key: "eph-test".to_string(),
                    session_key_confirmation: "conf-test".to_string(),
                    capabilities: Vec::new(),
                    enabled_features: Vec::new(),
                    device_permissions: Vec::new(),
                    server_kind: vibex_core::RemoteServerKind::Desktop,
                    server_display_name: "Test Server".to_string(),
                    device_display_name: "Test Device".to_string(),
                    session_epoch: 1,
                    connection_id: vibex_core::RequestId::new(),
                    server_time_ms: 0,
                })
            }

            fn gateway_info(&self) -> Option<RemoteGatewayInfo> {
                None
            }

            fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
                Box::pin(async move { Ok(self.server_info().unwrap()) })
            }

            fn disconnect(&self) -> BackendFuture<'_, ()> {
                Box::pin(async move {
                    self.disconnected.store(true, Ordering::Release);
                    Ok(())
                })
            }

            fn request(
                &self,
                _request: RemoteRpcRequestV2,
            ) -> BackendFuture<'_, RemoteRpcResponseV2> {
                Box::pin(async {
                    Err(BackendError::offline(
                        "remote_socket_down",
                        "not implemented",
                    ))
                })
            }

            fn subscribe(
                &self,
                _request: RemoteSubscribeRequestV2,
            ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
                Box::pin(async {
                    Err(BackendError::offline(
                        "remote_socket_down",
                        "not implemented",
                    ))
                })
            }

            fn attach(
                &self,
                _request: RemoteAttachRequestV2,
            ) -> BackendFuture<'_, RemoteAttachmentAcceptedV2> {
                Box::pin(async {
                    Err(BackendError::offline(
                        "remote_socket_down",
                        "not implemented",
                    ))
                })
            }

            fn detach(&self, _attachment_id: String) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn send_binary(&self, _frame: RemoteBinaryFrame) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn next_binary_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn next_binary_event_for(
                &self,
                _stream_id: Option<String>,
            ) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn heartbeat(&self) -> BackendFuture<'_, ()> {
                // Intentionally return an offline timeout error while leaving
                // `state()` as `Online` to assert `AutoRemoteTransport` forces
                // reselection instead of short-circuiting.
                Box::pin(async {
                    Err(BackendError::offline(
                        "remote_heartbeat_timeout",
                        "simulated half-open socket heartbeat timeout",
                    ))
                })
            }

            fn apply_lifecycle_signal(&self, _signal: RemoteLifecycleSignal) {}

            fn cursors(&self) -> Vec<RemoteStreamCursor> {
                Vec::new()
            }

            fn seed_cursors(&self, _cursors: Vec<RemoteStreamCursor>) {}

            fn clear_unknown_mutation(&self, _request_id: &RequestId) {}

            fn acknowledge_domain_resync(&self, _domain: &str, _generation: u64, _sequence: u64) {}
        }

        let mut remote = test_config("http://127.0.0.1:1");
        remote.allow_insecure_local_dev = true;
        remote.max_reconnect_attempts = 0;
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote,
            direct_candidates: vec![DirectCandidate {
                url: "http://127.0.0.1:1".to_string(),
                label: "direct".to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: None,
        })
        .unwrap();

        let disconnected = Arc::new(AtomicBool::new(false));
        let stale = Shared::new(StaleOnlineHeartbeatTransport {
            disconnected: disconnected.clone(),
        }) as Shared<dyn RemoteTransport>;
        let info = stale.server_info().unwrap();
        transport.reselection_enabled.store(true, Ordering::Release);
        transport
            .install_selected(ActiveRemoteRoute::Direct, stale, info)
            .await
            .unwrap();

        let error = transport.heartbeat().await.unwrap_err();
        assert_eq!(error.code, "remote_heartbeat_timeout");

        // Forced reselection scheduled by `heartbeat()` must disconnect the
        // stale `Online` selected transport instead of short-circuiting.
        for _ in 0..50 {
            if disconnected.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            disconnected.load(Ordering::Acquire),
            "AutoRemoteTransport::heartbeat must force-disconnect a stale Online transport"
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn send_and_wait_control_with_timeout_returns_offline_timeout_instead_of_hanging() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await
                && let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await
            {
                // Read one frame and hold the socket open without replying to
                // simulate a half-open network drop right after handshake.
                let _ = ws.next().await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let mut config = test_config(&format!("http://{addr}"));
        config.allow_insecure_local_dev = true;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let ws_url = Url::parse(&format!("ws://{addr}")).unwrap();
        let (writer, reader) = open_socket(&ws_url, "", 32, None).await.unwrap();
        install_socket(
            &transport.inner,
            TransportSocketWriter::Direct {
                writer,
                deflate: false,
            },
            reader,
        )
        .await;
        set_state(&transport.inner.state, RemoteConnectionState::Syncing, None);

        let err = transport
            .send_and_wait_control_with_timeout(
                ControlWaitKind::Subscribe("sub-timeout".to_string()),
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(
                    RemoteSubscribeRequestV2 {
                        subscription_id: "sub-timeout".to_string(),
                        topics: vec!["agent_session".to_string()],
                        session_ids: None,
                        cursors: Vec::new(),
                        replay: None,
                    },
                )),
                Duration::from_millis(80),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, BackendErrorKind::Offline);
        assert_eq!(err.code, "remote_control_timeout");
        assert!(
            transport.inner.control_waiters.lock().unwrap().is_empty(),
            "timed-out control waiter must be cleaned up on drop"
        );

        transport.disconnect().await.unwrap();
        server.abort();
    }

    /// `frame_deflate_v1` on a Direct socket: the client inflates deflated
    /// frames from the gateway, deflates only device answers and events
    /// itself (an RPC request carries the auth proof), and drops a socket
    /// whose frame inflates past the limit.
    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn direct_socket_inflates_and_deflates_only_credential_free_frames() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            // The subscription, answered deflated.
            let subscribe = ws.next().await.unwrap().unwrap();
            let accepted = serde_json::to_vec(&RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Subscribed(RemoteSubscriptionAcceptedV2 {
                    subscription_id: "deflated".to_string(),
                    topics: vec!["agent_session".to_string(); 64],
                    resync_required: Vec::new(),
                }),
            ))
            .unwrap();
            let frame = vibex_relay::deflate_frame(&accepted, 1024).unwrap();
            ws.send(Message::Binary(frame.into())).await.unwrap();
            seen_tx.send(subscribe).unwrap();
            // A device answer and an RPC request, as the client sent them.
            for _ in 0..2 {
                seen_tx.send(ws.next().await.unwrap().unwrap()).unwrap();
            }
            // Then a decompression bomb.
            let bomb = vibex_relay::deflate_frame(
                &vec![b' '; vibex_core::REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES + 1],
                0,
            )
            .unwrap();
            let _ = ws.send(Message::Binary(bomb.into())).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let mut config = test_config(&format!("http://{addr}"));
        config.allow_insecure_local_dev = true;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let ws_url = Url::parse(&format!("ws://{addr}")).unwrap();
        let (writer, reader) = open_socket(&ws_url, "", 32, None).await.unwrap();
        install_socket(
            &transport.inner,
            TransportSocketWriter::Direct {
                writer,
                deflate: true,
            },
            reader,
        )
        .await;
        set_state(&transport.inner.state, RemoteConnectionState::Syncing, None);

        // The deflated answer resolves the waiter like a text one would.
        let accepted = transport
            .send_and_wait_control_with_timeout(
                ControlWaitKind::Subscribe("deflated".to_string()),
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Subscribe(
                    RemoteSubscribeRequestV2 {
                        subscription_id: "deflated".to_string(),
                        topics: vec!["agent_session".to_string()],
                        session_ids: None,
                        cursors: Vec::new(),
                        replay: None,
                    },
                )),
                Duration::from_secs(3),
            )
            .await
            .unwrap();
        assert!(matches!(
            accepted,
            RemoteControlMessageV2::Subscribed(RemoteSubscriptionAcceptedV2 { topics, .. })
                if topics.len() == 64
        ));
        assert!(matches!(seen_rx.recv().await, Some(Message::Text(_))));

        let large = serde_json::json!({ "text": "the same screen text again ".repeat(100) });
        let answer = RemoteJsonMessageV2::DeviceRpcResponse(RemoteDeviceRpcResponseV2 {
            request_id: RequestId::new(),
            ok: true,
            result: Some(large.clone()),
            error: None,
            frame_attached: false,
            completed_at_ms: 1,
        });
        let request = RemoteJsonMessageV2::RpcRequest(RemoteRpcRequestV2::new(
            vibex_core::RemoteOperationKind::AgentSession,
            Some(large),
        ));
        {
            let mut writer = transport.inner.writer.lock().await;
            let writer = writer.as_mut().unwrap();
            send_transport_json(writer, &answer).await.unwrap();
            send_transport_json(writer, &request).await.unwrap();
        }
        let Some(Message::Binary(deflated)) = seen_rx.recv().await else {
            panic!("a large device answer goes deflated");
        };
        let text = inflate_direct_frame(&deflated).unwrap();
        assert!(deflated.len() * 4 < text.len());
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&text).unwrap(),
            answer
        );
        assert!(
            matches!(seen_rx.recv().await, Some(Message::Text(_))),
            "an RPC request carries the auth proof and is never deflated"
        );

        // The bomb ends the connection instead of being inflated.
        for _ in 0..100 {
            if transport.state().last_error_code.as_deref() == Some("remote_frame_invalid") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            transport.state().last_error_code.as_deref(),
            Some("remote_frame_invalid")
        );
        transport.disconnect().await.unwrap();
        server.abort();
    }

    /// `relay_binary_v1` on the device side: uploads go base64url-encoded
    /// until the desktop's `ServerInfo` advertises it, raw afterwards.
    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn relay_uploads_go_raw_only_to_a_desktop_that_opens_them() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                if let tokio_tungstenite::tungstenite::Message::Text(text) = message {
                    let _ = seen_tx.send(text.to_string());
                }
            }
        });
        let (writer, _reader) =
            open_socket(&Url::parse(&format!("ws://{addr}")).unwrap(), "", 8, None)
                .await
                .unwrap();
        let device_key = RelayKeypair::generate();
        let desktop_key = RelayKeypair::generate();
        let room_id = RelayRoomId::new();
        let session_id = vibex_core::RelaySessionId::new();
        let (device_peer, desktop_peer) = (RelayPeerId::new(), RelayPeerId::new());
        let device = RelaySession::establish(
            &device_key,
            &desktop_key.public_key_base64(),
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id: session_id.clone(),
                local_peer_id: device_peer.clone(),
                remote_peer_id: desktop_peer.clone(),
            },
        )
        .unwrap();
        let mut desktop = RelaySession::establish(
            &desktop_key,
            &device_key.public_key_base64(),
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id,
                local_peer_id: desktop_peer.clone(),
                remote_peer_id: device_peer.clone(),
            },
        )
        .unwrap();
        let session = Shared::new(AsyncMutex::new(device));
        let mut writer = TransportSocketWriter::Relay {
            writer,
            room_id,
            local_peer_id: device_peer,
            remote_peer_id: desktop_peer,
            session: session.clone(),
        };
        let bytes = b"VBX2 upload chunk".repeat(64);
        let mut opened = Vec::new();
        for raw in [false, true] {
            session.lock().await.set_binary_outbound(raw);
            send_transport_binary(&mut writer, bytes.clone())
                .await
                .unwrap();
            let text = seen_rx.recv().await.unwrap();
            let peer: RelayPeerMessage = serde_json::from_str(&text).unwrap();
            let RelayControlMessage::Encrypted(frame) = peer.message else {
                panic!("an encrypted frame");
            };
            opened.push(desktop.open_frame(&frame).unwrap());
        }
        assert_eq!(opened[0].binary, None);
        assert_eq!(
            decode_relay_binary(&opened[0].envelope.business_payload_json).unwrap(),
            Some(bytes.clone())
        );
        assert_eq!(opened[1].binary.as_deref(), Some(bytes.as_slice()));
        server.abort();
    }

    #[test]
    fn frame_deflate_is_advertised_only_in_the_direct_hello() {
        let config = test_config("https://desktop.example");
        let frame_deflate = vibex_core::REMOTE_CAPABILITY_FRAME_DEFLATE_V1.to_string();
        assert!(direct_hello_capabilities(&config).contains(&frame_deflate));
        assert!(!config.hello_capabilities().contains(&frame_deflate));
        // No `frame_deflate_v1` from the server: nothing is deflated.
        let answer = RemoteJsonMessageV2::DeviceEvent(vibex_core::RemoteDeviceEventV2::new(
            "screen",
            Some(serde_json::json!("y".repeat(4096))),
        ));
        let text = serde_json::to_string(&answer).unwrap();
        assert!(client_frame_compressible(&answer));
        assert!(direct_deflated_frame(&text, false).is_none());
        assert!(direct_deflated_frame(&text, true).is_some());
        // What a client sends on its own: an RPC request (it may carry the
        // proof) and the hello (it carries the Relay grant) never compress.
        let request = RemoteJsonMessageV2::RpcRequest(RemoteRpcRequestV2::new(
            vibex_core::RemoteOperationKind::AgentSession,
            Some(serde_json::json!({ "type": "list_sessions", "data": {} })),
        ));
        assert!(!client_frame_compressible(&request));
        let hello = RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(
            serde_json::from_value(serde_json::json!({
                "clientId": "client",
                "clientType": "desktop",
                "appVersion": "0",
                "protocolRange": RemoteProtocolVersionRange::v2(),
                "deviceId": vibex_core::DeviceId::new(),
                "deviceIdentityPublicKey": "",
                "clientEphemeralPublicKey": "",
                "identityProof": "",
                "lastSessionEpoch": null,
            }))
            .unwrap(),
        ));
        assert!(!client_frame_compressible(&hello));
        let ping = RemoteJsonMessageV2::Control(RemoteControlMessageV2::Ping(RemotePing {
            nonce: 1,
            sent_at_ms: 0,
        }));
        assert!(client_frame_compressible(&ping));
    }

    /// A reader that yields `messages`, then nothing: the connection stays
    /// open.
    #[cfg(not(target_family = "wasm"))]
    struct ScriptedReader(VecDeque<WireMessage>);

    #[cfg(not(target_family = "wasm"))]
    impl WireReader for ScriptedReader {
        fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>> {
            Box::pin(async move {
                match self.0.pop_front() {
                    Some(message) => Ok(Some(message)),
                    None => std::future::pending().await,
                }
            })
        }
    }

    fn timeline_event(sequence: u64) -> RemoteEventV2 {
        RemoteEventV2 {
            event_id: vibex_core::EventId::new(),
            channel: "agent_session".to_string(),
            generation: 1,
            sequence,
            correlation_id: None,
            payload: Some(serde_json::json!({ "text": "delta" })),
            emitted_at_ms: 0,
        }
    }

    fn queued_sequences(transport: &DirectWebSocketTransport) -> Vec<(String, u64)> {
        transport
            .inner
            .events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                RemoteTransportEvent::Event(inbound) => {
                    Some((inbound.event.channel.clone(), inbound.event.sequence))
                }
                _ => None,
            })
            .collect()
    }

    /// `frame_deflate_v1` is a Direct capability: on a Relay session a binary
    /// frame that looks like a deflate frame is not inflated (it is not a
    /// Remote v2 binary frame either, so it is dropped), and the session
    /// goes on. The same frame on a Direct socket is inflated.
    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn only_direct_readers_inflate_deflate_frames() {
        let deflated = |sequence| {
            let text = serde_json::to_vec(&RemoteJsonMessageV2::Event(RemoteEventV2 {
                payload: Some(serde_json::json!({ "text": "x".repeat(4096) })),
                ..timeline_event(sequence)
            }))
            .unwrap();
            vibex_relay::deflate_frame(&text, 1024).unwrap()
        };
        let plain = |sequence| {
            serde_json::to_string(&RemoteJsonMessageV2::Event(timeline_event(sequence))).unwrap()
        };
        for direct in [false, true] {
            let transport =
                DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();
            let generation = transport
                .inner
                .connection_generation
                .load(Ordering::Acquire);
            spawn_dispatcher(
                transport.inner.clone(),
                ScriptedReader(VecDeque::from([
                    WireMessage::Binary(deflated(1)),
                    WireMessage::Text(plain(2)),
                ])),
                generation,
                direct,
            );
            tokio::time::timeout(Duration::from_secs(3), async {
                while !queued_sequences(&transport)
                    .iter()
                    .any(|(_, sequence)| *sequence == 2)
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the text frame after it is read");
            let sequences: Vec<u64> = queued_sequences(&transport)
                .into_iter()
                .map(|(_, sequence)| sequence)
                .collect();
            if direct {
                assert_eq!(sequences, vec![1, 2]);
            } else {
                assert_eq!(sequences, vec![2], "a Relay reader never inflates");
            }
            assert!(transport.state().last_error_code.is_none());
        }
    }

    /// An `event_batch` frame is applied event by event, in order, exactly
    /// as the same events arriving one frame each.
    #[test]
    fn event_batches_apply_like_their_events_one_by_one() {
        let events: Vec<RemoteEventV2> = [1, 2, 4, 5]
            .into_iter()
            .map(timeline_event)
            .chain([RemoteEventV2 {
                channel: "sidebar".to_string(),
                ..timeline_event(9)
            }])
            .collect();
        let batched =
            DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();
        dispatch_text(
            &batched.inner,
            &serde_json::to_string(&RemoteJsonMessageV2::EventBatch(
                vibex_core::RemoteEventBatchV2 {
                    events: events.clone(),
                },
            ))
            .unwrap(),
        );
        let single = DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();
        for event in events {
            dispatch_text(
                &single.inner,
                &serde_json::to_string(&RemoteJsonMessageV2::Event(event)).unwrap(),
            );
        }
        let decisions = |transport: &DirectWebSocketTransport| {
            transport
                .inner
                .events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    RemoteTransportEvent::Event(inbound) => Some((
                        inbound.event.channel.clone(),
                        inbound.event.sequence,
                        format!("{:?}", inbound.decision),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let applied = decisions(&batched);
        assert_eq!(applied.len(), 5);
        assert_eq!(applied, decisions(&single));
        assert_eq!(
            applied
                .iter()
                .map(|(_, sequence, _)| *sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 4, 5, 9]
        );
    }

    /// Chunks resolve their request once whole; a chunk for a request nobody
    /// waits for is dropped without being held; a hostile sequence fails the
    /// request; a closed connection drops what was held.
    #[test]
    fn chunked_answers_resolve_their_request_and_hold_nothing_else() {
        let transport =
            DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();
        let wait = |request_id: &RequestId| {
            let (sender, receiver) = oneshot::channel();
            transport
                .inner
                .pending
                .lock()
                .unwrap()
                .insert(request_id.as_str().to_string(), sender);
            receiver
        };
        let chunk_frames = |response: RemoteRpcResponseV2, size: usize| {
            let text =
                serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(response.clone())).unwrap();
            vibex_core::split_rpc_response_chunks(&response.request_id, &text, size)
                .unwrap()
                .into_iter()
                .map(|chunk| {
                    serde_json::to_string(&RemoteJsonMessageV2::RpcResponseChunk(chunk)).unwrap()
                })
                .collect::<Vec<_>>()
        };
        let response = |request_id: &RequestId| RemoteRpcResponseV2 {
            request_id: request_id.clone(),
            correlation_id: None,
            payload: Some(serde_json::json!({ "files": vec!["src/lib.rs"; 500] })),
            error: None,
            metadata: Default::default(),
            completed_at_ms: 0,
        };

        let request_id = RequestId::new();
        let mut receiver = wait(&request_id);
        let frames = chunk_frames(response(&request_id), 1000);
        assert!(frames.len() > 5);
        for frame in &frames {
            assert!(
                receiver.try_recv().unwrap().is_none(),
                "not before the last chunk"
            );
            dispatch_text(&transport.inner, frame);
        }
        assert_eq!(
            receiver.try_recv().unwrap().unwrap().unwrap(),
            response(&request_id)
        );
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 0);

        // Nobody waits for this one (cancelled, timed out): nothing is held.
        let gone = RequestId::new();
        for frame in chunk_frames(response(&gone), 1000).iter().take(3) {
            dispatch_text(&transport.inner, frame);
        }
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 0);

        // Out of order: the request fails, and later chunks are dropped.
        let hostile = RequestId::new();
        let mut receiver = wait(&hostile);
        let frames = chunk_frames(response(&hostile), 1000);
        dispatch_text(&transport.inner, &frames[0]);
        dispatch_text(&transport.inner, &frames[2]);
        assert_eq!(
            receiver.try_recv().unwrap().unwrap().unwrap_err().code,
            "remote_chunked_response_invalid"
        );
        for frame in &frames[3..] {
            dispatch_text(&transport.inner, frame);
        }
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 0);

        // The connection closes part-way: the request fails as every pending
        // request does, and the partial answer is dropped.
        let cut = RequestId::new();
        let mut receiver = wait(&cut);
        dispatch_text(&transport.inner, &chunk_frames(response(&cut), 1000)[0]);
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 1);
        mark_disconnected(&transport.inner);
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 0);
        assert_eq!(
            receiver.try_recv().unwrap().unwrap().unwrap_err().code,
            "remote_rpc_result_unknown"
        );
    }

    /// Against a gateway with `connection_auth_v1`, requests go without their
    /// proof, and a read-only one large enough is deflated
    /// (`frame_deflate_v1`); a mutation still goes as text. Without the
    /// capability the proof stays and nothing is deflated. A request whose
    /// caller gives up part-way through a chunked answer keeps nothing of it.
    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn requests_leave_their_proof_out_only_for_a_connection_auth_gateway() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // What the gateway saw: the request, and whether it came deflated.
        let (seen_tx, mut seen_rx) =
            tokio::sync::mpsc::unbounded_channel::<(RemoteRpcRequestV2, bool)>();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                let (text, deflated) = match message {
                    Message::Text(text) => (text.to_string(), false),
                    Message::Binary(bytes) => (inflate_direct_frame(&bytes).unwrap(), true),
                    _ => continue,
                };
                let Ok(RemoteJsonMessageV2::RpcRequest(request)) = serde_json::from_str(&text)
                else {
                    continue;
                };
                let request_id = request.request_id.clone();
                let cancelled = request
                    .payload
                    .as_ref()
                    .is_some_and(|payload| payload.to_string().contains("give-up"));
                seen_tx.send((request, deflated)).unwrap();
                let answer = RemoteJsonMessageV2::RpcResponse(RemoteRpcResponseV2 {
                    request_id: request_id.clone(),
                    correlation_id: None,
                    payload: Some(serde_json::json!({ "ok": "y".repeat(4000) })),
                    error: None,
                    metadata: Default::default(),
                    completed_at_ms: 0,
                });
                let text = serde_json::to_string(&answer).unwrap();
                if cancelled {
                    // Only the first chunk: the caller gives up meanwhile.
                    let chunk = vibex_core::split_rpc_response_chunks(&request_id, &text, 1000)
                        .unwrap()
                        .remove(0);
                    let frame =
                        serde_json::to_string(&RemoteJsonMessageV2::RpcResponseChunk(chunk))
                            .unwrap();
                    ws.send(Message::Text(frame.into())).await.unwrap();
                } else {
                    ws.send(Message::Text(text.into())).await.unwrap();
                }
            }
        });

        let mut config = test_config(&format!("http://{addr}"));
        config.allow_insecure_local_dev = true;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let (writer, reader) =
            open_socket(&Url::parse(&format!("ws://{addr}")).unwrap(), "", 32, None)
                .await
                .unwrap();
        install_socket(
            &transport.inner,
            TransportSocketWriter::Direct {
                writer,
                deflate: true,
            },
            reader,
        )
        .await;
        set_state(&transport.inner.state, RemoteConnectionState::Online, None);
        let set_server_capabilities = |capabilities: &[&str]| {
            *transport.inner.server_info.lock().unwrap() = Some(RemoteServerInfoV2 {
                capabilities: capabilities.iter().map(|value| value.to_string()).collect(),
                ..replay_server_info(&[])
            });
        };
        let proof = RemoteAuthProof {
            device_id: vibex_core::DeviceId::new(),
            auth_token: "device-token".to_string(),
        };
        let read = |query: &str| {
            RemoteRpcRequestV2::new(
                vibex_core::RemoteOperationKind::AgentSession,
                Some(
                    serde_json::to_value(vibex_core::RemoteAgentRequest::DiscoverCommands(
                        vibex_core::RemoteAgentDiscoverCommandsRequest {
                            auth: proof.clone(),
                            request: vibex_core::AgentCommandDiscoverRequest {
                                agent_id: None,
                                provider_profile_id: None,
                                session_id: None,
                                workspace_id: None,
                                trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                                query: Some(query.to_string()),
                                limit: Some(5),
                            },
                        },
                    ))
                    .unwrap(),
                ),
            )
        };
        let has_proof = |request: &RemoteRpcRequestV2| {
            request.payload.as_ref().unwrap()["data"]
                .get("auth")
                .is_some()
        };
        let long_query = "/review the changes in this file ".repeat(64);

        set_server_capabilities(&[
            vibex_core::REMOTE_CAPABILITY_CONNECTION_AUTH_V1,
            vibex_core::REMOTE_CAPABILITY_FRAME_DEFLATE_V1,
        ]);
        transport.request_inner(read(&long_query)).await.unwrap();
        let (seen, deflated) = seen_rx.recv().await.unwrap();
        assert!(!has_proof(&seen), "the proof is left out");
        assert!(deflated, "a large proof-free read is deflated");
        let mut delete = RemoteRpcRequestV2::new(
            vibex_core::RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(vibex_core::RemoteAgentRequest::DeleteSession(
                    vibex_core::RemoteAgentSessionActionRequest {
                        auth: proof.clone(),
                        session_id: vibex_core::VibexSessionId::new(),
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
        transport.request_inner(delete).await.unwrap();
        let (seen, deflated) = seen_rx.recv().await.unwrap();
        assert!(!has_proof(&seen));
        assert!(!deflated, "a mutation is never deflated");

        // The caller gives up while the answer is still arriving in chunks.
        let request = read(&format!("give-up {long_query}"));
        assert!(
            tokio::time::timeout(Duration::from_millis(500), transport.request_inner(request))
                .await
                .is_err()
        );
        seen_rx.recv().await.unwrap();
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 0);
        assert!(transport.inner.pending.lock().unwrap().is_empty());

        // An older gateway: the proof stays, and nothing carrying it is
        // deflated.
        set_server_capabilities(&[vibex_core::REMOTE_CAPABILITY_FRAME_DEFLATE_V1]);
        transport.request_inner(read(&long_query)).await.unwrap();
        let (seen, deflated) = seen_rx.recv().await.unwrap();
        assert!(has_proof(&seen));
        assert!(!deflated);
        server.abort();
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn auto_transport_disconnect_cancels_inflight_background_reselection() {
        use tokio::net::TcpListener;

        // Accept TCP connections and never reply to simulate a blackholed
        // unfamiliar Wi-Fi that stalls /api/v2/info probes.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
            }
        });

        let mut remote = test_config(&format!("http://{addr}"));
        remote.allow_insecure_local_dev = true;
        remote.max_reconnect_attempts = 4;
        remote.reconnect_initial = Duration::from_secs(5);
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote,
            direct_candidates: vec![DirectCandidate {
                url: format!("http://{addr}"),
                label: "blackholed-wifi".to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: None,
        })
        .unwrap();

        transport.reselection_enabled.store(true, Ordering::Release);
        transport.schedule_reselection(true);

        // Give the background reselection task a moment to acquire `transition`
        // and block inside the blackholed HTTP probe.
        tokio::time::sleep(Duration::from_millis(60)).await;

        let result = tokio::time::timeout(Duration::from_millis(500), transport.disconnect()).await;
        server.abort();
        assert!(
            result.is_ok(),
            "disconnect() must abort an in-flight background reselection instead of blocking on transition lock"
        );
        result.unwrap().unwrap();
        assert_eq!(transport.reselection_active_id.load(Ordering::Acquire), 0);
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn server_control_close_breaks_dispatcher_and_closes_socket_without_tcp_eof() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (peer_closed_tx, peer_closed_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let close_frame = serde_json::to_string(&RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Close(vibex_core::RemoteCloseReason {
                    code: RemoteCloseCode::Normal,
                    message: "remote session timed out after inactivity".to_string(),
                    retry: vibex_core::RemoteRetryClass::Reconnect,
                }),
            ))
            .unwrap();
            // Send Control(Close) while intentionally keeping the TCP socket open
            // (matching Relay, where PC's Encrypted(Close) does not close the
            // client<->Relay WebSocket).
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                close_frame.into(),
            ))
            .await
            .unwrap();
            while let Some(frame) = ws.next().await {
                match frame {
                    Ok(tokio_tungstenite::tungstenite::Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            let _ = peer_closed_tx.send(());
        });

        let mut config = test_config(&format!("http://{addr}"));
        config.allow_insecure_local_dev = true;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let ws_url = Url::parse(&format!("ws://{addr}")).unwrap();
        let (writer, reader) = open_socket(&ws_url, "", 32, None).await.unwrap();

        let (rpc_tx, rpc_rx) = oneshot::channel();
        transport
            .inner
            .pending
            .lock()
            .unwrap()
            .insert("req-inflight".to_string(), rpc_tx);
        set_state(&transport.inner.state, RemoteConnectionState::Online, None);
        install_socket(
            &transport.inner,
            TransportSocketWriter::Direct {
                writer,
                deflate: false,
            },
            reader,
        )
        .await;

        tokio::time::timeout(Duration::from_secs(2), peer_closed_rx)
            .await
            .expect("client must close its socket promptly upon Control(Close) without waiting for TCP EOF")
            .unwrap();

        let rpc_err = tokio::time::timeout(Duration::from_secs(1), rpc_rx)
            .await
            .expect("in-flight RPC must fail promptly after Control(Close)")
            .unwrap()
            .unwrap_err();
        assert_eq!(rpc_err.code, "remote_rpc_result_unknown");
        assert_eq!(transport.state().state, RemoteConnectionState::Offline);

        let domain_event =
            tokio::time::timeout(Duration::from_secs(1), transport.next_domain_event())
                .await
                .expect("Control(Close) must be delivered to domain event consumers")
                .unwrap();
        assert!(matches!(
            domain_event,
            Some(RemoteTransportEvent::Control(
                RemoteControlMessageV2::Close(reason)
            )) if reason.code == RemoteCloseCode::Normal
        ));

        let _ = server.await;
    }

    #[test]
    fn dispatch_control_routes_frame_ack_without_polluting_queues() {
        let mut config = test_config("http://127.0.0.1:9");
        config.allow_insecure_local_dev = true;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let seen = Arc::new(Mutex::new(Vec::<RemotePhoneFrameAckV2>::new()));
        let seen_clone = Arc::clone(&seen);
        transport.set_phone_frame_ack_handler(Some(Arc::new(move |ack| {
            seen_clone.lock().unwrap().push(ack);
        })));

        let is_close = dispatch_control(
            &transport.inner,
            RemoteControlMessageV2::FrameAck(RemotePhoneFrameAckV2 {
                stream_id: "phone-stream-1".to_string(),
                sequence: 42,
            }),
        );
        assert!(!is_close);
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[RemotePhoneFrameAckV2 {
                stream_id: "phone-stream-1".to_string(),
                sequence: 42,
            }]
        );
        assert!(transport.inner.events.lock().unwrap().is_empty());
        assert!(transport.inner.control_queue.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn configure_tcp_keepalive_enables_so_keepalive_on_tcp_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.unwrap() });
        let client = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (_server, _) = accept.await.unwrap();

        configure_tcp_keepalive(&client).expect("TCP keepalive should succeed on loopback socket");
        let enabled = socket2::SockRef::from(&client).keepalive().unwrap();
        assert!(enabled, "SO_KEEPALIVE should be enabled on socket");
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn select_direct_candidate_returns_fast_without_waiting_for_blackholed_sibling() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let blackhole_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let blackhole_addr = blackhole_listener.local_addr().unwrap();
        let blackhole_server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = blackhole_listener.accept().await {
                held.push(stream);
            }
        });

        let ok_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ok_addr = ok_listener.local_addr().unwrap();
        let ok_server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = ok_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let info = RemoteGatewayInfo {
                    server_id: "srv-fast".to_string(),
                    server_identity_public_key: "pub-fast".to_string(),
                    protocol_range: RemoteProtocolVersionRange::v2(),
                    ws_path: "/ws/v2".to_string(),
                    pairing_claim_path: "/api/v2/pairing/claim".to_string(),
                    ws_ticket_path: "/api/v2/ws-ticket".to_string(),
                    deployment_mode: "lan".to_string(),
                    server_kind: vibex_core::RemoteServerKind::Desktop,
                    server_display_name: "Fast LAN".to_string(),
                    tls_policy: "trusted_https_proxy".to_string(),
                    session_epoch: 1,
                    enabled_features: vec![],
                    proof_challenge: String::new(),
                };
                let body = serde_json::to_string(&info).unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });

        let mut config = test_config(&format!("http://{ok_addr}"));
        config.allow_insecure_local_dev = true;
        let probe = DirectWebSocketTransport::new(config).unwrap();
        let selected = tokio::time::timeout(
            Duration::from_secs(1),
            probe.select_direct_candidate(vec![
                DirectCandidate {
                    url: format!("http://{blackhole_addr}"),
                    label: "blackholed-stale-lan".to_string(),
                    priority: 0,
                    tls_certificate_der: None,
                },
                DirectCandidate {
                    url: format!("http://{ok_addr}"),
                    label: "reachable-lan".to_string(),
                    priority: 1,
                    tls_certificate_der: None,
                },
            ]),
        )
        .await
        .expect("select_direct_candidate must not wait for a blackholed sibling candidate")
        .unwrap();

        blackhole_server.abort();
        let _ = ok_server.await;
        assert_eq!(selected.candidate.label, "reachable-lan");
        assert_eq!(selected.info.server_id, "srv-fast");
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn heartbeat_with_timeout_invalidates_half_open_socket_within_custom_budget() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await
                && let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await
            {
                let _ = ws.next().await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let mut config = test_config(&format!("http://{addr}"));
        config.allow_insecure_local_dev = true;
        let transport = DirectWebSocketTransport::new(config).unwrap();
        let ws_url = Url::parse(&format!("ws://{addr}")).unwrap();
        let (writer, reader) = open_socket(&ws_url, "", 32, None).await.unwrap();
        install_socket(
            &transport.inner,
            TransportSocketWriter::Direct {
                writer,
                deflate: false,
            },
            reader,
        )
        .await;
        set_state(&transport.inner.state, RemoteConnectionState::Online, None);

        let err = tokio::time::timeout(
            Duration::from_secs(1),
            transport.heartbeat_with_timeout(Duration::from_millis(80)),
        )
        .await
        .expect(
            "heartbeat_with_timeout must fail within custom timeout instead of HEARTBEAT_TIMEOUT",
        )
        .unwrap_err();
        assert_eq!(err.kind, BackendErrorKind::Offline);
        assert_eq!(err.code, "remote_heartbeat_timeout");
        assert_eq!(transport.state().state, RemoteConnectionState::Offline);

        server.abort();
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn auto_connect_starts_relay_after_head_start_when_direct_blackholes() {
        use tokio::net::TcpListener;

        let blackhole_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let blackhole_addr = blackhole_listener.local_addr().unwrap();
        let blackhole_server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = blackhole_listener.accept().await {
                held.push(stream);
            }
        });

        let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = relay_listener.local_addr().unwrap();
        let (relay_hit_tx, relay_hit_rx) = oneshot::channel::<()>();
        let relay_server = tokio::spawn(async move {
            if let Ok((_stream, _)) = relay_listener.accept().await {
                let _ = relay_hit_tx.send(());
            }
        });

        let mut remote = test_config(&format!("http://{blackhole_addr}"));
        remote.allow_insecure_local_dev = true;
        remote.max_reconnect_attempts = 0;
        let relay = RelayClientConfig {
            relay_url: format!("http://{relay_addr}"),
            room_id: RelayRoomId::new(),
            local_peer_id: RelayPeerId::new(),
            pc_peer_id: RelayPeerId::new(),
            pc_public_key: Some(RelayKeypair::generate().public_key_base64()),
            remote: remote.clone(),
        };
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote,
            direct_candidates: vec![DirectCandidate {
                url: format!("http://{blackhole_addr}"),
                label: "blackholed-lan".to_string(),
                priority: 0,
                tls_certificate_der: None,
            }],
            relay: Some(relay),
        })
        .unwrap();

        let connect_handle = tokio::spawn({
            let transport = transport.clone();
            async move { transport.connect().await }
        });

        // Relay must be contacted shortly after AUTO_DIRECT_HEAD_START (350ms),
        // well before DIRECT_CANDIDATE_PROBE_TIMEOUT (3s) expires.
        tokio::time::timeout(Duration::from_millis(1200), relay_hit_rx)
            .await
            .expect("Auto mode must start Relay after head-start instead of waiting for blackholed Direct probe timeout")
            .unwrap();

        connect_handle.abort();
        blackhole_server.abort();
        let _ = relay_server.await;
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn next_server_info_skips_unknown_permissions_and_surfaces_parse_error() {
        struct StaticReader {
            messages: VecDeque<WireMessage>,
        }

        impl WireReader for StaticReader {
            fn next_wire(&mut self) -> BackendFuture<'_, Option<WireMessage>> {
                let next = self.messages.pop_front();
                Box::pin(async move { Ok(next) })
            }
        }

        let valid_with_unknown_perm = serde_json::json!({
            "kind": "control",
            "body": {
                "type": "server_info",
                "data": {
                    "serverId": "srv_1",
                    "serverIdentityPublicKey": "pub_1",
                    "desktopVersion": "0.1.17",
                    "protocolRange": { "min": { "major": 2, "minor": 0 }, "max": { "major": 2, "minor": 0 } },
                    "selectedProtocol": { "major": 2, "minor": 0 },
                    "serverEphemeralPublicKey": "eph_1",
                    "sessionKeyConfirmation": "mac_1",
                    "devicePermissions": ["read_project", "future_permission_v99"],
                    "sessionEpoch": 1,
                    "connectionId": RequestId::new(),
                    "serverTimeMs": 1234
                }
            }
        })
        .to_string();
        let mut reader = StaticReader {
            messages: VecDeque::from([WireMessage::Text(valid_with_unknown_perm)]),
        };
        let info = next_server_info(&mut reader).await.unwrap();
        assert_eq!(
            info.device_permissions,
            vec![vibex_core::RemoteActionClass::ReadProject]
        );

        let invalid_frame = serde_json::json!({
            "kind": "control",
            "body": {
                "type": "server_info",
                "data": { "serverId": "srv_1" }
            }
        })
        .to_string();
        let mut bad_reader = StaticReader {
            messages: VecDeque::from([WireMessage::Text(invalid_frame)]),
        };
        let err = next_server_info(&mut bad_reader).await.unwrap_err();
        assert_eq!(err.code, "remote_frame_invalid");
        assert!(
            err.message
                .starts_with("remote handshake frame is invalid:"),
            "unexpected message: {}",
            err.message
        );
        assert!(
            err.message.contains("missing field"),
            "expected underlying serde parse detail in error message, got: {}",
            err.message
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[derive(Clone)]
    enum MockRelayRefusalStage {
        WsUpgrade(RelayError),
        WsHello(RelayError),
    }

    #[cfg(not(target_family = "wasm"))]
    async fn spawn_refusing_relay_server(
        stage: MockRelayRefusalStage,
    ) -> (
        std::net::SocketAddr,
        Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ws_attempts = Arc::new(AtomicUsize::new(0));
        let counter = ws_attempts.clone();
        let info_body = serde_json::json!({
            "serviceName": "Test Relay",
            "serverVersion": "0.1.17",
            "protocolVersion": { "major": 0, "minor": 5 },
            "features": {
                "pcWebsocket": true,
                "deviceWebsocket": true,
                "websocketFrames": true,
                "httpPairBridge": true,
                "httpCommandBridge": true,
                "phoneLivePreview": true
            },
            "limits": {
                "maxBodyBytes": 1048576
            }
        })
        .to_string();

        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let stage = stage.clone();
                let counter = counter.clone();
                let info_body = info_body.clone();
                tokio::spawn(async move {
                    let mut peek = [0u8; 64];
                    let Ok(n) = stream.peek(&mut peek).await else {
                        return;
                    };
                    let head = std::str::from_utf8(&peek[..n]).unwrap_or_default();
                    if head.starts_with("GET /api/info ") {
                        let mut req = [0u8; 2048];
                        let _ = stream.read(&mut req).await;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            info_body.len(),
                            info_body
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                        let _ = stream.shutdown().await;
                        return;
                    }
                    if head.starts_with("GET /ws ") {
                        counter.fetch_add(1, Ordering::AcqRel);
                        match stage {
                            MockRelayRefusalStage::WsUpgrade(err) => {
                                let mut req = [0u8; 4096];
                                let _ = stream.read(&mut req).await;
                                let body = serde_json::to_string(&err).unwrap();
                                let response = format!(
                                    "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                );
                                let _ = stream.write_all(response.as_bytes()).await;
                                let _ = stream.shutdown().await;
                            }
                            MockRelayRefusalStage::WsHello(err) => {
                                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await
                                else {
                                    return;
                                };
                                let _ = ws.next().await;
                                let encoded =
                                    serde_json::to_string(&RelayControlMessage::Error(err))
                                        .unwrap();
                                let _ = ws.send(Message::Text(encoded.into())).await;
                                let _ = ws.send(Message::Close(None)).await;
                            }
                        }
                    }
                });
            }
        });
        (addr, ws_attempts, server)
    }

    #[cfg(not(target_family = "wasm"))]
    fn test_relay_client_config(addr: std::net::SocketAddr) -> RelayClientConfig {
        let mut remote = test_config(&format!("http://{addr}"));
        let identity =
            crate::credentials::ClientDeviceIdentity::generate(remote.auth.device_id.clone())
                .unwrap();
        remote.device_identity = Some(identity);
        remote.allow_insecure_local_dev = true;
        remote.max_reconnect_attempts = 4;
        remote.reconnect_initial = Duration::from_millis(5);
        remote.reconnect_max = Duration::from_millis(10);
        RelayClientConfig {
            relay_url: format!("http://{addr}"),
            room_id: RelayRoomId::new(),
            local_peer_id: RelayPeerId::new(),
            pc_peer_id: RelayPeerId::new(),
            pc_public_key: Some(RelayKeypair::generate().public_key_base64()),
            remote,
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn relay_reconnect_and_auto_reselection_short_circuit_on_relay_refusals() {
        let cases = vec![
            (
                "room_daily_allowance_hello",
                MockRelayRefusalStage::WsHello(RelayError::new(
                    RelayErrorCode::BandwidthLimit,
                    vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
                )),
                vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE,
            ),
            (
                "ip_banned_upgrade",
                MockRelayRefusalStage::WsUpgrade(RelayError::new(
                    RelayErrorCode::RateLimit,
                    vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
                )),
                vibex_core::RELAY_NETWORK_BLOCKED_CODE,
            ),
            (
                "rate_limit_upgrade",
                MockRelayRefusalStage::WsUpgrade(RelayError::new(
                    RelayErrorCode::RateLimit,
                    "relay connection attempts from this address are rate limited",
                )),
                RelayErrorCode::RateLimit.as_str(),
            ),
        ];

        for (label, stage, expected_code) in cases {
            let (addr, ws_attempts, server) = spawn_refusing_relay_server(stage).await;
            let relay_config = test_relay_client_config(addr);

            let relay_transport = RelayE2eeTransport::new(relay_config.clone()).unwrap();
            let err = relay_transport.reconnect().await.unwrap_err();
            assert_eq!(
                err.code, expected_code,
                "{label}: RelayE2eeTransport::reconnect code"
            );
            assert_eq!(
                relay_transport.state().state,
                RemoteConnectionState::Offline,
                "{label}: RelayE2eeTransport state must become Offline"
            );
            assert_eq!(
                ws_attempts.load(Ordering::Acquire),
                1,
                "{label}: RelayE2eeTransport::reconnect must stop on attempt 0 instead of retrying"
            );

            ws_attempts.store(0, Ordering::Release);
            let auto_transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
                remote: relay_config.remote.clone(),
                direct_candidates: Vec::new(),
                relay: Some(relay_config),
            })
            .unwrap();
            auto_transport
                .reselection_enabled
                .store(true, Ordering::Release);
            let generation = auto_transport
                .reselection_generation
                .load(Ordering::Acquire);
            let err = auto_transport
                .reselect_with_backoff(false, generation)
                .await
                .unwrap_err();
            assert_eq!(err.code, expected_code, "{label}: AutoRemoteTransport code");
            assert_eq!(
                auto_transport.state().state,
                RemoteConnectionState::Offline,
                "{label}: AutoRemoteTransport state must become Offline"
            );
            assert_eq!(
                ws_attempts.load(Ordering::Acquire),
                1,
                "{label}: AutoRemoteTransport::reselect_with_backoff must stop on attempt 0 instead of retrying"
            );

            server.abort();
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn auto_transport_skips_background_reselection_after_relay_refusal_disconnect() {
        struct RefusedSelectedTransport {
            snapshot: RemoteConnectionSnapshot,
        }

        impl RemoteTransport for RefusedSelectedTransport {
            fn state(&self) -> RemoteConnectionSnapshot {
                self.snapshot.clone()
            }

            fn server_info(&self) -> Option<RemoteServerInfoV2> {
                Some(replay_server_info(&[]))
            }

            fn gateway_info(&self) -> Option<RemoteGatewayInfo> {
                None
            }

            fn connect(&self) -> BackendFuture<'_, RemoteServerInfoV2> {
                Box::pin(async { Err(BackendError::offline("unused", "unused")) })
            }

            fn disconnect(&self) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn request(
                &self,
                _request: RemoteRpcRequestV2,
            ) -> BackendFuture<'_, RemoteRpcResponseV2> {
                Box::pin(async { Err(BackendError::offline("unused", "unused")) })
            }

            fn subscribe(
                &self,
                _request: RemoteSubscribeRequestV2,
            ) -> BackendFuture<'_, RemoteSubscriptionAcceptedV2> {
                Box::pin(async { Err(BackendError::offline("unused", "unused")) })
            }

            fn attach(
                &self,
                _request: RemoteAttachRequestV2,
            ) -> BackendFuture<'_, RemoteAttachmentAcceptedV2> {
                Box::pin(async { Err(BackendError::offline("unused", "unused")) })
            }

            fn detach(&self, _attachment_id: String) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn send_binary(&self, _frame: RemoteBinaryFrame) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(Some(RemoteTransportEvent::Closed)) })
            }

            fn next_domain_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(Some(RemoteTransportEvent::Closed)) })
            }

            fn next_binary_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(Some(RemoteTransportEvent::Closed)) })
            }

            fn next_bot_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(Some(RemoteTransportEvent::Closed)) })
            }

            fn heartbeat(&self) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn apply_lifecycle_signal(&self, _signal: RemoteLifecycleSignal) {}

            fn cursors(&self) -> Vec<RemoteStreamCursor> {
                Vec::new()
            }

            fn seed_cursors(&self, _cursors: Vec<RemoteStreamCursor>) {}

            fn clear_unknown_mutation(&self, _request_id: &RequestId) {}

            fn acknowledge_domain_resync(&self, _domain: &str, _generation: u64, _sequence: u64) {}
        }

        let (addr, ws_attempts, server) =
            spawn_refusing_relay_server(MockRelayRefusalStage::WsHello(RelayError::new(
                RelayErrorCode::BandwidthLimit,
                vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
            )))
            .await;
        let relay_config = test_relay_client_config(addr);
        let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
            remote: relay_config.remote.clone(),
            direct_candidates: Vec::new(),
            relay: Some(relay_config),
        })
        .unwrap();

        let mut refused_snapshot = RemoteConnectionSnapshot::default();
        refused_snapshot.record_error(&BackendError::offline(
            vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE,
            "the Relay's daily traffic allowance for this route is used up; it resets at 00:00 UTC",
        ));
        refused_snapshot.transition(RemoteConnectionState::Offline);
        let selected = Shared::new(RefusedSelectedTransport {
            snapshot: refused_snapshot,
        }) as Shared<dyn RemoteTransport>;
        let info = selected.server_info().unwrap();
        transport.reselection_enabled.store(true, Ordering::Release);
        transport
            .install_selected(ActiveRemoteRoute::Relay, selected, info)
            .await
            .unwrap();

        let event = transport.next_event().await.unwrap();
        assert!(matches!(event, Some(RemoteTransportEvent::Closed)));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(transport.reselection_active_id.load(Ordering::Acquire), 0);
        assert_eq!(
            ws_attempts.load(Ordering::Acquire),
            0,
            "closing due to a Relay refusal must not spawn background Relay reselection"
        );
        assert_eq!(
            transport.state().last_error_code.as_deref(),
            Some(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE)
        );
        assert_eq!(transport.state().state, RemoteConnectionState::Offline);

        server.abort();
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn remote_http_clients_reuse_shared_pools_and_cache_pinned_certs() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn spawn_keep_alive_server() -> (
            std::net::SocketAddr,
            Arc<AtomicUsize>,
            tokio::task::JoinHandle<()>,
        ) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let accepts = Arc::new(AtomicUsize::new(0));
            let accepts_task = Arc::clone(&accepts);
            let handle = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    accepts_task.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 1024];
                        loop {
                            match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    if let Some(pos) =
                                        buf.windows(4).position(|window| window == b"\r\n\r\n")
                                    {
                                        buf.drain(..pos + 4);
                                        let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                                        if stream.write_all(response).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
            });
            (addr, accepts, handle)
        }

        // Direct (no_proxy) pool reuses a single keep-alive TCP connection across calls.
        let (direct_addr, direct_accepts, direct_server) = spawn_keep_alive_server().await;
        let direct_url = Url::parse(&format!("http://{direct_addr}/ping")).unwrap();
        let direct_client_a = remote_http_client_for_url(&direct_url).unwrap();
        let body_a = direct_client_a
            .get(direct_url.clone())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body_a, "ok");

        let direct_client_b = remote_http_client_for_url(&direct_url).unwrap();
        let body_b = direct_client_b
            .get(direct_url.clone())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body_b, "ok");
        assert_eq!(
            direct_accepts.load(Ordering::SeqCst),
            1,
            "direct remote HTTP client must reuse pooled keep-alive connections across calls"
        );
        #[cfg(not(target_os = "android"))]
        assert!(DIRECT_REMOTE_HTTP_CLIENT.get().is_some());
        direct_server.abort();

        // Default pool caches a single client and reuses keep-alive connections when not proxied.
        let default_client_a = remote_http_client().unwrap();
        let default_client_b =
            remote_http_client_for_url(&Url::parse("https://relay.example.com").unwrap()).unwrap();
        #[cfg(not(target_os = "android"))]
        assert!(REMOTE_HTTP_CLIENT.get().is_some());
        let has_http_proxy = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()));
        if !has_http_proxy {
            let (default_addr, default_accepts, default_server) = spawn_keep_alive_server().await;
            let url = format!("http://{default_addr}/ping");
            assert_eq!(
                default_client_a
                    .get(&url)
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap(),
                "ok"
            );
            assert_eq!(
                default_client_b
                    .get(&url)
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap(),
                "ok"
            );
            assert_eq!(
                default_accepts.load(Ordering::SeqCst),
                1,
                "default remote HTTP client must reuse pooled keep-alive connections across calls"
            );
            default_server.abort();
        }

        // Pinned TLS client rejects invalid DER without caching it, caches hits by DER bytes,
        // and bounds cache size.
        let invalid_err = pinned_remote_http_client(b"invalid-der").unwrap_err();
        assert!(
            matches!(
                invalid_err.code.as_str(),
                "remote_tls_certificate_invalid" | "remote_http_client_build_failed"
            ),
            "unexpected invalid DER error code: {}",
            invalid_err.code
        );
        assert!(
            !PINNED_REMOTE_HTTP_CLIENT_CACHE
                .get()
                .unwrap()
                .lock()
                .unwrap()
                .iter()
                .any(|(der, _)| der.as_slice() == b"invalid-der"),
            "failed pinned client build must not populate cache"
        );

        let cert0 = webpki_root_certs::TLS_SERVER_ROOT_CERTS[0].as_ref();
        let cert1 = webpki_root_certs::TLS_SERVER_ROOT_CERTS[1].as_ref();
        let _ = pinned_remote_http_client(cert0).unwrap();
        let builds_after_cert0 = PINNED_HTTP_CLIENT_BUILD_COUNT.load(Ordering::SeqCst);
        let _ = pinned_remote_http_client(cert0).unwrap();
        assert_eq!(
            PINNED_HTTP_CLIENT_BUILD_COUNT.load(Ordering::SeqCst),
            builds_after_cert0,
            "repeat pinned_remote_http_client call for the same DER must hit cache"
        );

        let _ = pinned_remote_http_client(cert1).unwrap();
        let builds_after_cert1 = PINNED_HTTP_CLIENT_BUILD_COUNT.load(Ordering::SeqCst);
        let _ = pinned_remote_http_client(cert1).unwrap();
        assert_eq!(
            PINNED_HTTP_CLIENT_BUILD_COUNT.load(Ordering::SeqCst),
            builds_after_cert1,
            "repeat pinned_remote_http_client call for a second DER must hit cache"
        );

        for cert in webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .take(MAX_PINNED_HTTP_CLIENT_CACHE + 3)
        {
            let _ = pinned_remote_http_client(cert.as_ref()).unwrap();
        }
        let cached_len = PINNED_REMOTE_HTTP_CLIENT_CACHE
            .get()
            .unwrap()
            .lock()
            .unwrap()
            .len();
        assert!(
            cached_len <= MAX_PINNED_HTTP_CLIENT_CACHE,
            "pinned client cache must remain bounded, got {cached_len}"
        );
    }

    #[test]
    fn is_proxy_bypassed_remote_url_bypasses_tailscale_magic_dns_and_local_hosts() {
        for bypassed in [
            "https://dev-home.tail525c5d.ts.net:8444/api/v2/pairing/claim",
            "https://ts.net/api/v2/info",
            "https://DEV-HOME.TAIL525C5D.TS.NET./api/v2/info",
            "https://100.78.36.59:8444/api/v2/info",
            "https://vibex-lan.local:1429/api/v2/info",
            "http://127.0.0.1:1428/api/v2/info",
            "https://localhost:8443/api/v2/info",
        ] {
            let url = Url::parse(bypassed).unwrap();
            assert!(
                is_proxy_bypassed_remote_url(&url),
                "expected proxy bypass for {bypassed}"
            );
        }
        for proxied in [
            "https://relay.vibex-ai.dev/api/rooms/r1/pair",
            "https://example.ts.net.invalid/api/v2/info",
            "https://notts.net/api/v2/info",
        ] {
            let url = Url::parse(proxied).unwrap();
            assert!(
                !is_proxy_bypassed_remote_url(&url),
                "expected system proxy eligibility for {proxied}"
            );
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn direct_remote_http_client_reuses_pool_and_does_not_follow_redirects() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let followed_hits = Arc::new(AtomicUsize::new(0));
        let accepts_task = Arc::clone(&accepts);
        let followed_task = Arc::clone(&followed_hits);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                accepts_task.fetch_add(1, Ordering::SeqCst);
                let followed_conn = Arc::clone(&followed_task);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if let Some(pos) =
                                    buf.windows(4).position(|window| window == b"\r\n\r\n")
                                {
                                    let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                                    buf.drain(..pos + 4);
                                    let response: &[u8] = if head.starts_with("GET /redirect ") {
                                        b"HTTP/1.1 302 Found\r\nLocation: /followed\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
                                    } else if head.starts_with("GET /followed ") {
                                        followed_conn.fetch_add(1, Ordering::SeqCst);
                                        b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: keep-alive\r\n\r\nfollowed"
                                    } else {
                                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok"
                                    };
                                    if stream.write_all(response).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                });
            }
        });

        let client_a = direct_remote_http_client().unwrap();
        let ok_res = client_a
            .get(format!("http://{addr}/ping"))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_res.status(), reqwest::StatusCode::OK);
        assert_eq!(ok_res.text().await.unwrap(), "ok");

        let client_b = direct_remote_http_client().unwrap();
        let redirect_res = client_b
            .get(format!("http://{addr}/redirect"))
            .send()
            .await
            .unwrap();
        assert_eq!(redirect_res.status(), reqwest::StatusCode::FOUND);
        assert_eq!(
            followed_hits.load(Ordering::SeqCst),
            0,
            "direct_remote_http_client must never follow HTTP redirects"
        );
        assert_eq!(
            accepts.load(Ordering::SeqCst),
            1,
            "direct_remote_http_client must reuse its OnceLock-pooled keep-alive connection"
        );
        #[cfg(not(target_os = "android"))]
        assert!(DIRECT_REMOTE_HTTP_CLIENT.get().is_some());

        server.abort();
    }

    #[cfg(all(not(target_os = "android"), not(target_family = "wasm")))]
    #[tokio::test]
    async fn remote_http_client_does_not_follow_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                                    let _ = stream
                                        .write_all(
                                            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                        )
                                        .await;
                                    let _ = stream.shutdown().await;
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });

        let url = format!("http://{addr}/redirect");
        let client = build_default_remote_http_client(true).unwrap();
        let response = client.get(&url).send().await.unwrap();
        assert_eq!(
            response.status(),
            reqwest::StatusCode::FOUND,
            "default remote HTTP client builder must return 302 directly without following redirects"
        );
        assert_eq!(
            response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("http://127.0.0.1:9/redirected")
        );

        let has_http_proxy = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()));
        if !has_http_proxy {
            let shared_client = remote_http_client().unwrap();
            let shared_response = shared_client.get(&url).send().await.unwrap();
            assert_eq!(
                shared_response.status(),
                reqwest::StatusCode::FOUND,
                "remote_http_client must return 302 directly without following redirects"
            );
            assert!(REMOTE_HTTP_CLIENT.get().is_some());
        }

        server.abort();
    }

    #[test]
    fn poisoned_transport_mutexes_recover_in_pending_request_guard_and_disconnect_cleanup() {
        fn poison_mutex<T>(mutex: &Mutex<T>) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _guard = mutex.lock().unwrap();
                panic!("simulated panic while holding transport mutex");
            }));
            assert!(mutex.is_poisoned());
        }

        let transport =
            DirectWebSocketTransport::new(test_config("https://desktop.example")).unwrap();

        // 1. Seed a pending request + partial chunk assembly, poison both
        //    `pending` and `chunks`, then verify `PendingRequestGuard::drop`
        //    still removes both entries cleanly.
        let guarded_id = RequestId::new();
        let (guarded_tx, _guarded_rx) = oneshot::channel();
        transport
            .inner
            .pending
            .lock()
            .unwrap()
            .insert(guarded_id.as_str().to_string(), guarded_tx);
        let response = RemoteRpcResponseV2 {
            request_id: guarded_id.clone(),
            correlation_id: None,
            payload: Some(serde_json::json!({ "files": vec!["src/lib.rs"; 500] })),
            error: None,
            metadata: Default::default(),
            completed_at_ms: 0,
        };
        let encoded =
            serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(response.clone())).unwrap();
        let chunks = vibex_core::split_rpc_response_chunks(&guarded_id, &encoded, 1000).unwrap();
        assert!(chunks.len() > 1);
        dispatch_text(
            &transport.inner,
            &serde_json::to_string(&RemoteJsonMessageV2::RpcResponseChunk(chunks[0].clone()))
                .unwrap(),
        );
        assert_eq!(transport.inner.chunks.lock().unwrap().len(), 1);

        poison_mutex(&transport.inner.pending);
        poison_mutex(&transport.inner.chunks);
        {
            let _guard = PendingRequestGuard {
                pending: transport.inner.pending.clone(),
                chunks: transport.inner.chunks.clone(),
                key: guarded_id.as_str().to_string(),
            };
        }
        assert!(
            transport
                .inner
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty(),
            "PendingRequestGuard::drop must remove pending entry even when poisoned"
        );
        assert_eq!(
            transport
                .inner
                .chunks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .len(),
            0,
            "PendingRequestGuard::drop must remove partial chunks even when poisoned"
        );

        // 2. Seed an in-flight mutation, chunk assembly, control waiter,
        //    event waiter, and Online state; poison all transport mutexes and
        //    verify `mark_disconnected`, `ControlWaiterGuard::drop`, and
        //    transport getters/setters recover cleanly without stranding waiters.
        let inflight_id = RequestId::new();
        let (inflight_tx, mut inflight_rx) = oneshot::channel();
        transport
            .inner
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(inflight_id.as_str().to_string(), inflight_tx);
        transport.inner.pending_mutations.lock().unwrap().insert(
            inflight_id.as_str().to_string(),
            PendingMutation {
                idempotency_key: "idem-poison-1".to_string(),
                unknown: false,
            },
        );
        let inflight_response = RemoteRpcResponseV2 {
            request_id: inflight_id.clone(),
            ..response
        };
        let inflight_encoded =
            serde_json::to_string(&RemoteJsonMessageV2::RpcResponse(inflight_response)).unwrap();
        let inflight_chunks =
            vibex_core::split_rpc_response_chunks(&inflight_id, &inflight_encoded, 1000).unwrap();
        dispatch_text(
            &transport.inner,
            &serde_json::to_string(&RemoteJsonMessageV2::RpcResponseChunk(
                inflight_chunks[0].clone(),
            ))
            .unwrap(),
        );
        let (control_tx, mut control_rx) = oneshot::channel();
        let (guarded_control_tx, _guarded_control_rx) = oneshot::channel();
        transport.inner.control_waiters.lock().unwrap().extend([
            ControlWaiter {
                id: 1,
                kind: ControlWaitKind::Heartbeat(42),
                sender: control_tx,
            },
            ControlWaiter {
                id: 2,
                kind: ControlWaitKind::Heartbeat(43),
                sender: guarded_control_tx,
            },
        ]);
        let (event_tx, mut event_rx) = oneshot::channel();
        transport
            .inner
            .event_waiters
            .lock()
            .unwrap()
            .push_back(event_tx);
        transport
            .inner
            .state
            .lock()
            .unwrap()
            .transition(RemoteConnectionState::Online);

        poison_mutex(&transport.inner.state);
        poison_mutex(&transport.inner.sync);
        poison_mutex(&transport.inner.replay);
        poison_mutex(&transport.inner.pending_mutations);
        poison_mutex(&transport.inner.control_queue);
        poison_mutex(&transport.inner.control_waiters);
        poison_mutex(&transport.inner.events);
        poison_mutex(&transport.inner.event_waiters);
        poison_mutex(&transport.inner.server_info);
        poison_mutex(&transport.inner.gateway_info);
        poison_mutex(&transport.inner.seeded_gateway_info);
        poison_mutex(&transport.inner.device_rpc_handler);
        poison_mutex(&transport.inner.phone_frame_ack_handler);

        {
            let _waiter_guard = ControlWaiterGuard {
                inner: transport.inner.clone(),
                id: 2,
            };
        }
        assert_eq!(
            transport
                .inner
                .control_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .len(),
            1,
            "ControlWaiterGuard::drop must remove its waiter when poisoned"
        );

        mark_disconnected(&transport.inner);

        assert_eq!(transport.state().state, RemoteConnectionState::Offline);
        assert_eq!(
            inflight_rx.try_recv().unwrap().unwrap().unwrap_err().code,
            "remote_rpc_result_unknown"
        );
        assert_eq!(
            control_rx.try_recv().unwrap().unwrap().unwrap_err().code,
            "remote_socket_down"
        );
        assert!(matches!(
            event_rx.try_recv().unwrap(),
            Some(Some(RemoteTransportEvent::Closed))
        ));
        assert_eq!(
            transport.unknown_mutations(),
            vec!["idem-poison-1".to_string()]
        );
        assert_eq!(
            transport
                .inner
                .chunks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .len(),
            0
        );

        // Verify setters/getters on poisoned metadata/handler mutexes still work.
        transport.set_replay_timelines(vec![vibex_core::RemoteAgentTimelineCursor {
            session_id: vibex_core::VibexSessionId::new(),
            after_sequence: 7,
        }]);
        assert_eq!(
            transport
                .inner
                .replay
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .timelines
                .len(),
            1
        );
        transport.set_device_rpc_handler(Some(Arc::new(|_| {})));
        assert!(
            transport
                .inner
                .device_rpc_handler
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_some()
        );
        transport.set_phone_frame_ack_handler(Some(Arc::new(|_| {})));
        assert!(
            transport
                .inner
                .phone_frame_ack_handler
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_some()
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn scrub_ws_url_credentials_redacts_proxy_userinfo() {
        assert_eq!(
            scrub_ws_url_credentials("proxy error for http://alice:s3cr3t@127.0.0.1:7890"),
            "proxy error for http://127.0.0.1:7890"
        );
        assert_eq!(
            scrub_ws_url_credentials("socks5h://a@b:pw@proxy.local:1080/ws"),
            "socks5h://proxy.local:1080/ws"
        );
        assert_eq!(
            scrub_ws_url_credentials("https://relay.vibex-ai.dev/ws"),
            "https://relay.vibex-ai.dev/ws"
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn open_reqwest_websocket_dials_through_socks5h_proxy_preserving_origin_and_subprotocol()
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = ws_listener.local_addr().unwrap();
        let (headers_tx, headers_rx) = oneshot::channel::<(Option<String>, Option<String>)>();
        let ws_server = tokio::spawn(async move {
            let (stream, _) = ws_listener.accept().await.unwrap();
            let mut headers_tx = Some(headers_tx);
            #[allow(clippy::result_large_err)]
            let mut socket = tokio_tungstenite::accept_hdr_async(
                stream,
                move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                      mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    let origin = req
                        .headers()
                        .get("origin")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let protocol = req
                        .headers()
                        .get("sec-websocket-protocol")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    if let Some(tx) = headers_tx.take() {
                        let _ = tx.send((origin, protocol));
                    }
                    resp.headers_mut().insert(
                        "sec-websocket-protocol",
                        tokio_tungstenite::tungstenite::http::HeaderValue::from_static("vibex-v2"),
                    );
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let frame = socket.next().await.unwrap().unwrap();
            assert_eq!(frame.into_text().unwrap(), "hello-via-proxy");
            socket
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    "ack-via-proxy".into(),
                ))
                .await
                .unwrap();
        });

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let (domain_tx, domain_rx) = oneshot::channel::<String>();
        let proxy_task = tokio::spawn(async move {
            let Ok((mut client, _)) = proxy_listener.accept().await else {
                return;
            };
            let mut greeting = [0_u8; 2];
            if client.read_exact(&mut greeting).await.is_err() || greeting[0] != 0x05 {
                return;
            }
            let mut methods = vec![0_u8; usize::from(greeting[1])];
            if client.read_exact(&mut methods).await.is_err() {
                return;
            }
            if client.write_all(&[0x05, 0x00]).await.is_err() {
                return;
            }
            let mut req_head = [0_u8; 4];
            if client.read_exact(&mut req_head).await.is_err()
                || req_head[0] != 0x05
                || req_head[1] != 0x01
                || req_head[3] != 0x03
            {
                return;
            }
            let mut len_buf = [0_u8; 1];
            if client.read_exact(&mut len_buf).await.is_err() {
                return;
            }
            let mut domain = vec![0_u8; usize::from(len_buf[0])];
            if client.read_exact(&mut domain).await.is_err() {
                return;
            }
            let mut port = [0_u8; 2];
            if client.read_exact(&mut port).await.is_err() {
                return;
            }
            let _ = domain_tx.send(String::from_utf8_lossy(&domain).into_owned());
            let Ok(mut upstream) = tokio::net::TcpStream::connect(ws_addr).await else {
                return;
            };
            if client
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .is_err()
            {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        });

        let ws_url = Url::parse("ws://remote.socks.invalid:8080/ws").unwrap();
        let builder = reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("socks5h://{proxy_addr}")).unwrap());
        let (mut writer, mut reader) =
            open_reqwest_websocket_with_builder(&ws_url, "vibex-v2, vibex-ticket.abc", builder)
                .await
                .expect("remote client WebSocket must dial through SOCKS5h proxy");

        assert_eq!(domain_rx.await.unwrap(), "remote.socks.invalid");
        assert_eq!(
            headers_rx.await.unwrap(),
            (
                Some("http://remote.socks.invalid:8080".to_string()),
                Some("vibex-v2, vibex-ticket.abc".to_string()),
            )
        );

        send_socket_text(&mut writer, "hello-via-proxy")
            .await
            .unwrap();
        let msg = reader.next_wire().await.unwrap();
        assert!(matches!(msg, Some(WireMessage::Text(ref t)) if t == "ack-via-proxy"));
        close_writer(&mut writer).await;
        drop(writer);
        drop(reader);
        ws_server.await.unwrap();
        proxy_task.abort();
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn open_reqwest_websocket_maps_non_101_relay_error_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::to_string(&RelayError::new(
                RelayErrorCode::TrafficLimitExceeded,
                "Relay traffic limit reached",
            ))
            .unwrap();
            let response = format!(
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        });

        let ws_url = Url::parse(&format!("ws://{addr}/ws")).unwrap();
        let err = open_socket(&ws_url, "", 32, None)
            .await
            .err()
            .expect("HTTP 503 RelayError must fail handshake");
        assert_eq!(
            err.code,
            vibex_core::RelayErrorCode::TrafficLimitExceeded.as_str()
        );
        server.await.unwrap();
    }
}
