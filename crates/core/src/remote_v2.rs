use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};

use crate::{
    CorrelationId, DeviceId, ErrorCategory, EventId, RemoteActionClass, RemoteAuthProof,
    RemoteDeleteDeviceRequest, RemoteDeviceDetail, RemoteDevicePermissionLevel,
    RemoteOperationKind, RemoteRenameDeviceRequest, RemoteRenameRuntimeRequest,
    RemoteRestoreDeviceRequest, RemoteRevokeDeviceRequest, RequestId, VibexError, VibexSessionId,
    unix_timestamp_ms,
};

macro_rules! impl_unknown_safe_enum {
    ($name:ty, $($wire:literal => $variant:path),+ $(,)?) => {
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let value = String::deserialize(deserializer)?;
                Ok(match value.as_str() {
                    $($wire => $variant,)+
                    _ => <$name>::Unknown,
                })
            }
        }
    };
}

/// Deserializes a list of [`RemoteActionClass`] values while skipping unknown
/// future action-class names, so adding a permission variant on a newer host
/// does not fail handshake (`RemoteServerInfoV2`) or pairing
/// (`RemotePairingOfferSummary`) on an older client.
fn deserialize_known_action_classes<'de, D>(
    deserializer: D,
) -> Result<Vec<RemoteActionClass>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::IntoDeserializer;

    let raw = Vec::<String>::deserialize(deserializer)?;
    let mut known = Vec::with_capacity(raw.len());
    for item in raw {
        if let Ok(action) = RemoteActionClass::deserialize(IntoDeserializer::<
            serde::de::value::Error,
        >::into_deserializer(item))
        {
            known.push(action);
        }
    }
    Ok(known)
}

pub const REMOTE_PROTOCOL_V2_MAJOR: u16 = 2;
pub const REMOTE_PROTOCOL_V2_MINOR: u16 = 0;
/// How long a pairing offer, and the LAN window that carries one, stays live
/// when the caller does not name a lifetime. Ninety seconds is long enough to
/// walk a phone over to the screen and short enough that a code read off a
/// photograph is already dead.
pub const DEFAULT_PAIRING_TTL_MS: u32 = 90_000;
/// Upper bound on a runtime or device display name. It is short enough for a
/// picker row and long enough for a hostname or a phone model.
pub const REMOTE_DISPLAY_NAME_MAX_CHARS: usize = 64;
/// The largest timeline page a paired client may be sent.
///
/// The page is JSON, sealed in an E2EE envelope, and base64 encoded before it
/// becomes one Relay WebSocket message, so an uncompressed wire frame is
/// roughly a third larger than the page. Keeping each page at 256 KiB ensures
/// that even legacy peers without E2EE plaintext compression transfer a single
/// page well inside mobile's open timeout over constrained Relay links, while
/// compressed peers receive it in ~50–65 KiB on the wire and still hold several
/// screens of history.
pub const REMOTE_TIMELINE_PAGE_MAX_BYTES: u32 = 256 * 1024;

/// The most timeline bytes one `ListSessions` answer spends on its per-session
/// previews, together. Each preview is still one page at most; a session past
/// the shared budget gets the explicitly omitted preview `timeline_limit: 0`
/// asks for. Current clients ask for no previews at all.
pub const REMOTE_SESSION_LIST_PREVIEW_MAX_BYTES: u32 = 4 * REMOTE_TIMELINE_PAGE_MAX_BYTES;

/// Normalizes an operator-supplied runtime or device name.
///
/// A name is trimmed and bounded; an empty result, an over-long one, or one
/// carrying control characters is rejected rather than truncated, so a rename
/// never silently stores something other than what was typed.
pub fn normalize_remote_display_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > REMOTE_DISPLAY_NAME_MAX_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed.to_string())
}
pub const REMOTE_V2_BINARY_MAGIC: [u8; 4] = *b"VBX2";
pub const REMOTE_V2_MAX_BINARY_HEADER_BYTES: usize = 64 * 1024;
pub const REMOTE_V2_MAX_BINARY_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
pub const REMOTE_LAN_PAIRING_SCHEMA_VERSION: &str = "vibex-lan-pairing-discovery.v1";
pub const REMOTE_ZERO_CONFIG_LAN_PAIRING_SCHEMA_VERSION: &str = "vibex-zero-config-lan-pairing.v2";
pub const REMOTE_LOCAL_LAN_TLS_HOSTNAME: &str = "vibex-lan.local";
/// The origin of the relay the product ships with.
///
/// This is deliberately never rendered in the product UI. The official relay
/// is one built-in option, treated like the rest of the transport defaults: a
/// user who wants to point somewhere else uses the self-hosted Relay entry
/// instead of editing this one.
pub const REMOTE_OFFICIAL_RELAY_ORIGIN: &str = "https://relay.vibex-ai.dev";

/// Retired origins of the built-in official relay kept recognized during
/// domain migration so stored host settings and paired client credentials
/// migrate cleanly to [`REMOTE_OFFICIAL_RELAY_ORIGIN`] without breaking
/// existing pairings or exposing a built-in origin as a self-hosted Relay.
pub const REMOTE_LEGACY_OFFICIAL_RELAY_ORIGINS: &[&str] = &["https://relay.peatboy.com"];

/// Whether a relay origin is the built-in one (either current or a retired
/// official origin awaiting migration).
///
/// Every surface compares against this instead of the constant so a stored
/// origin with a trailing slash, one differing only in case, or a legacy
/// official origin still reads as the official relay rather than as somebody's
/// self-hosted endpoint.
pub fn is_official_relay_origin(value: &str) -> bool {
    let trimmed = value.trim();
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    trimmed.eq_ignore_ascii_case(REMOTE_OFFICIAL_RELAY_ORIGIN)
        || REMOTE_LEGACY_OFFICIAL_RELAY_ORIGINS
            .iter()
            .any(|legacy| trimmed.eq_ignore_ascii_case(legacy))
}

/// Maps any recognized official relay origin (current or retired) to the
/// canonical [`REMOTE_OFFICIAL_RELAY_ORIGIN`].
///
/// Returns `None` for self-hosted or non-official origins so caller-owned
/// relay addresses are never rewritten.
pub fn canonicalize_official_relay_origin(value: &str) -> Option<&'static str> {
    is_official_relay_origin(value).then_some(REMOTE_OFFICIAL_RELAY_ORIGIN)
}

/// Rewrites `origin` in place to [`REMOTE_OFFICIAL_RELAY_ORIGIN`] when it
/// matches a retired official relay origin or a non-canonical spelling of the
/// current one. Returns `true` when `origin` was updated.
pub fn migrate_official_relay_origin(origin: &mut String) -> bool {
    let Some(canonical) = canonicalize_official_relay_origin(origin) else {
        return false;
    };
    if origin == canonical {
        return false;
    }
    *origin = canonical.to_string();
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProtocolVersionRange {
    pub min: crate::RemoteProtocolVersion,
    pub max: crate::RemoteProtocolVersion,
}

impl RemoteProtocolVersionRange {
    pub const fn v2() -> Self {
        let version = crate::RemoteProtocolVersion {
            major: REMOTE_PROTOCOL_V2_MAJOR,
            minor: REMOTE_PROTOCOL_V2_MINOR,
        };
        Self {
            min: version,
            max: version,
        }
    }

    pub fn negotiate(self, peer: Self) -> Option<crate::RemoteProtocolVersion> {
        let min = max_version(self.min, peer.min);
        let max = min_version(self.max, peer.max);
        (version_key(min) <= version_key(max)).then_some(max)
    }
}

fn version_key(version: crate::RemoteProtocolVersion) -> (u16, u16) {
    (version.major, version.minor)
}

fn min_version(
    left: crate::RemoteProtocolVersion,
    right: crate::RemoteProtocolVersion,
) -> crate::RemoteProtocolVersion {
    if version_key(left) <= version_key(right) {
        left
    } else {
        right
    }
}

fn max_version(
    left: crate::RemoteProtocolVersion,
    right: crate::RemoteProtocolVersion,
) -> crate::RemoteProtocolVersion {
    if version_key(left) >= version_key(right) {
        left
    } else {
        right
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteClientType {
    DesktopWeb,
    Mobile,
    Browser,
    Native,
    /// A `vibex-server worker` process paired as an exec-only device. It is
    /// recognised by its hello but never trusted for it: the role that grants
    /// it anything is the one stored with its device row.
    ComputeWorker,
    /// Another Vibex runtime (`apps/desktop` or `apps/server`) connecting as a
    /// federated peer instance for cross-instance Bot collaboration and worker
    /// orchestration.
    PeerRuntime,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteClientType,
    "desktop_web" => RemoteClientType::DesktopWeb,
    "mobile" => RemoteClientType::Mobile,
    "browser" => RemoteClientType::Browser,
    "native" => RemoteClientType::Native,
    "compute_worker" => RemoteClientType::ComputeWorker,
    "peer_runtime" => RemoteClientType::PeerRuntime,
    "unknown" => RemoteClientType::Unknown,
);

/// What a paired device is to the runtime that holds its row.
///
/// The role is fixed when the pairing code or offer is minted and stored with
/// the device record; it is never taken from anything the device sends. It is
/// a separate field rather than a `RemoteDevicePermissionLevel` variant because
/// that enum is not unknown-safe, so an older client listing devices would fail
/// to decode a new level. This one is: a role a reader does not know decodes as
/// `Unknown`, which grants nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDeviceRole {
    /// A phone, desktop, or terminal client. Its permission level decides what
    /// it may do.
    #[default]
    Client,
    /// An exec-only compute worker. It holds no business action class at any
    /// permission level and is the only role whose `compute_exec.*`
    /// capabilities are honoured.
    ComputeWorker,
    /// Another Vibex runtime participating in peer-to-peer Bot federation and
    /// cross-instance worker orchestration. Holds scoped peer actions only and
    /// never receives device-management or provider-settings admin powers.
    PeerInstance,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteDeviceRole,
    "client" => RemoteDeviceRole::Client,
    "compute_worker" => RemoteDeviceRole::ComputeWorker,
    "peer_instance" => RemoteDeviceRole::PeerInstance,
    "unknown" => RemoteDeviceRole::Unknown,
);

impl RemoteDeviceRole {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::ComputeWorker => "compute_worker",
            Self::PeerInstance => "peer_instance",
            Self::Unknown => "unknown",
        }
    }

    pub const fn is_client(&self) -> bool {
        matches!(self, Self::Client)
    }

    pub const fn is_peer_instance(&self) -> bool {
        matches!(self, Self::PeerInstance)
    }

    /// Whether this role may hold general `RemoteActionClass` permissions.
    /// `Client` holds full level-based actions; `PeerInstance` holds a scoped
    /// peer subset enforced by [`remote_device_action_allowed`]; `ComputeWorker`
    /// and `Unknown` hold none.
    pub const fn grants_business_actions(self) -> bool {
        matches!(self, Self::Client | Self::PeerInstance)
    }

    /// Whether a connection announcing `client_type` may speak for a device
    /// with this role. A compute worker must say it is one, a peer runtime must
    /// say it is `PeerRuntime`, and nothing else may impersonate either.
    pub fn accepts_client_type(self, client_type: RemoteClientType) -> bool {
        match self {
            Self::Client => !matches!(
                client_type,
                RemoteClientType::ComputeWorker | RemoteClientType::PeerRuntime
            ),
            Self::ComputeWorker => client_type == RemoteClientType::ComputeWorker,
            Self::PeerInstance => client_type == RemoteClientType::PeerRuntime,
            Self::Unknown => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTimeoutClass {
    Interactive,
    #[default]
    Standard,
    LongRunning,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteTimeoutClass,
    "interactive" => RemoteTimeoutClass::Interactive,
    "standard" => RemoteTimeoutClass::Standard,
    "long_running" => RemoteTimeoutClass::LongRunning,
    "unknown" => RemoteTimeoutClass::Unknown,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRetryClass {
    Never,
    Reconnect,
    RefreshAuthentication,
    AuthoritativeResync,
    RetryWithIdempotencyKey,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteRetryClass,
    "never" => RemoteRetryClass::Never,
    "reconnect" => RemoteRetryClass::Reconnect,
    "refresh_authentication" => RemoteRetryClass::RefreshAuthentication,
    "authoritative_resync" => RemoteRetryClass::AuthoritativeResync,
    "retry_with_idempotency_key" => RemoteRetryClass::RetryWithIdempotencyKey,
    "unknown" => RemoteRetryClass::Unknown,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteCloseCode {
    Normal,
    ProtocolError,
    UnsupportedVersion,
    AuthenticationRequired,
    DeviceRevoked,
    PolicyViolation,
    ServerShutdown,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteCloseCode,
    "normal" => RemoteCloseCode::Normal,
    "protocol_error" => RemoteCloseCode::ProtocolError,
    "unsupported_version" => RemoteCloseCode::UnsupportedVersion,
    "authentication_required" => RemoteCloseCode::AuthenticationRequired,
    "device_revoked" => RemoteCloseCode::DeviceRevoked,
    "policy_violation" => RemoteCloseCode::PolicyViolation,
    "server_shutdown" => RemoteCloseCode::ServerShutdown,
    "unknown" => RemoteCloseCode::Unknown,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStreamCursor {
    pub domain: String,
    pub generation: u64,
    pub cursor: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHello {
    pub client_id: String,
    pub client_type: RemoteClientType,
    pub app_version: String,
    pub protocol_range: RemoteProtocolVersionRange,
    pub device_id: DeviceId,
    pub device_identity_public_key: String,
    pub client_ephemeral_public_key: String,
    pub identity_proof: String,
    /// Relay carries the device grant only inside the outer E2EE session.
    /// Direct mode authenticates its one-use WS ticket and leaves this empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_auth: Option<RemoteAuthProof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_context_hash: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub enabled_features: Vec<String>,
    pub last_session_epoch: Option<u64>,
    #[serde(default)]
    pub cursors: Vec<RemoteStreamCursor>,
}

impl fmt::Debug for RemoteHello {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteHello")
            .field("client_id", &self.client_id)
            .field("client_type", &self.client_type)
            .field("app_version", &self.app_version)
            .field("protocol_range", &self.protocol_range)
            .field("device_id", &self.device_id)
            .field(
                "has_device_identity_public_key",
                &!self.device_identity_public_key.is_empty(),
            )
            .field(
                "has_client_ephemeral_public_key",
                &!self.client_ephemeral_public_key.is_empty(),
            )
            .field("has_identity_proof", &!self.identity_proof.is_empty())
            .field("has_relay_auth", &self.relay_auth.is_some())
            .field("transport_endpoint", &self.transport_endpoint)
            .field(
                "has_permission_context_hash",
                &self.permission_context_hash.is_some(),
            )
            .field("capabilities", &self.capabilities)
            .field("enabled_features", &self.enabled_features)
            .field("last_session_epoch", &self.last_session_epoch)
            .field("cursors", &self.cursors)
            .finish()
    }
}

/// What kind of process is hosting a runtime.
///
/// A paired client shows this so an operator can tell a headless
/// `vibex-server` from another Vibex desktop, which behave the same on the
/// wire but differ in what the operator can do on that machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteServerKind {
    /// The embedded runtime inside a Vibex desktop shell.
    Desktop,
    /// A standalone `vibex-server` process.
    Headless,
    /// The peer predates the field, or has not answered yet. Clients keep
    /// showing the runtime without claiming to know what it is.
    #[default]
    Unknown,
}

impl RemoteServerKind {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Headless => "headless",
            Self::Unknown => "unknown",
        }
    }

    /// Whether a paired client can drive this runtime's desktop shell, or only
    /// its runtime services.
    pub const fn is_desktop(self) -> bool {
        matches!(self, Self::Desktop)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServerInfoV2 {
    pub server_id: String,
    pub server_identity_public_key: String,
    pub desktop_version: String,
    pub protocol_range: RemoteProtocolVersionRange,
    pub selected_protocol: crate::RemoteProtocolVersion,
    pub server_ephemeral_public_key: String,
    pub session_key_confirmation: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub enabled_features: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_known_action_classes")]
    pub device_permissions: Vec<RemoteActionClass>,
    /// Absent from a runtime that predates the field; clients then render the
    /// runtime without a kind rather than guessing one.
    #[serde(default)]
    pub server_kind: RemoteServerKind,
    /// The name the runtime publishes for itself. It defaults to the machine's
    /// device name and is the authority for every client's runtime label, so a
    /// rename reaches every connected client. Absent from a runtime that
    /// predates the field; clients then fall back to the route authority.
    #[serde(default)]
    pub server_display_name: String,
    /// The name this runtime holds for the authenticated client device. It is
    /// how a phone learns the name an operator set for it in the runtime's
    /// paired-device list. Absent from a runtime that predates the field.
    #[serde(default)]
    pub device_display_name: String,
    pub session_epoch: u64,
    pub connection_id: RequestId,
    pub server_time_ms: i64,
}

impl fmt::Debug for RemoteServerInfoV2 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteServerInfoV2")
            .field("server_id", &self.server_id)
            .field("desktop_version", &self.desktop_version)
            .field("protocol_range", &self.protocol_range)
            .field("selected_protocol", &self.selected_protocol)
            .field(
                "has_server_ephemeral_public_key",
                &!self.server_ephemeral_public_key.is_empty(),
            )
            .field(
                "has_session_key_confirmation",
                &!self.session_key_confirmation.is_empty(),
            )
            .field("capabilities", &self.capabilities)
            .field("enabled_features", &self.enabled_features)
            .field("device_permissions", &self.device_permissions)
            .field("server_display_name", &self.server_display_name)
            .field("device_display_name", &self.device_display_name)
            .field("session_epoch", &self.session_epoch)
            .field("connection_id", &self.connection_id)
            .field("server_time_ms", &self.server_time_ms)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePing {
    pub nonce: u64,
    pub sent_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubscribeRequestV2 {
    pub subscription_id: String,
    #[serde(default)]
    pub topics: Vec<String>,
    /// Which sessions' timeline events this connection wants.
    ///
    /// `None` keeps the historical behavior — every session the device may
    /// read — so an older client that never sends the field is unchanged.
    /// `Some([])` asks for no timeline session at all, which is what a phone
    /// uses while it is in the background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ids: Option<Vec<VibexSessionId>>,
    #[serde(default)]
    pub cursors: Vec<RemoteStreamCursor>,
    /// What the client already holds, for a server with
    /// [`REMOTE_CAPABILITY_EVENT_REPLAY_V1`] to replay from instead of
    /// answering `ResyncRequired`. A client sends it only to a server that
    /// advertises the capability; an older server ignores the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<RemoteReplayCursors>,
}

/// The positions a (re)subscribing client holds (`event_replay_v1`).
///
/// With it, the server answers the `agent_session` topic by replaying the
/// timeline items each named session gained after its cursor, as ordinary
/// live events, and the `sidebar` topic by checking the catalogue revision.
/// Only a position the server can no longer answer within
/// [`REMOTE_REPLAY_MAX_BYTES`] / [`REMOTE_REPLAY_MAX_ITEMS`] (or a revision
/// outside its change log) still gets a `ResyncRequired`, with
/// [`REMOTE_REPLAY_OUT_OF_RANGE`] as its reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteReplayCursors {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timelines: Vec<crate::RemoteAgentTimelineCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<RemoteCatalogCursor>,
}

/// A catalogue position, as `ListSessionsSince` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCatalogCursor {
    pub catalog_epoch: u64,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubscriptionAcceptedV2 {
    pub subscription_id: String,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub resync_required: Vec<RemoteResyncRequired>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAttachmentKind {
    AgentTimeline,
    Terminal,
    Browser,
    Phone,
    Computer,
    FileTransfer,
    Git,
    Provider,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteAttachmentKind,
    "agent_timeline" => RemoteAttachmentKind::AgentTimeline,
    "terminal" => RemoteAttachmentKind::Terminal,
    "browser" => RemoteAttachmentKind::Browser,
    "phone" => RemoteAttachmentKind::Phone,
    "computer" => RemoteAttachmentKind::Computer,
    "file_transfer" => RemoteAttachmentKind::FileTransfer,
    "git" => RemoteAttachmentKind::Git,
    "provider" => RemoteAttachmentKind::Provider,
    "unknown" => RemoteAttachmentKind::Unknown,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAttachRequestV2 {
    pub attachment_id: String,
    pub kind: RemoteAttachmentKind,
    pub resource_id: String,
    pub scope_id: Option<String>,
    pub generation: u64,
    pub after_sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAttachmentAcceptedV2 {
    pub attachment_id: String,
    pub generation: u64,
    pub next_sequence: u64,
    pub snapshot_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDetachRequestV2 {
    pub attachment_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteResyncRequired {
    pub domain: String,
    pub generation: u64,
    pub reason: String,
    pub authoritative_operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCloseReason {
    pub code: RemoteCloseCode,
    pub message: String,
    pub retry: RemoteRetryClass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePhoneFrameAckV2 {
    pub stream_id: String,
    pub sequence: u64,
}

/// What a Relay receiver has read from one encrypted Relay session
/// ([`REMOTE_CAPABILITY_FLOW_ACK_V1`]).
///
/// The connection-wide generalisation of [`RemotePhoneFrameAckV2`]: instead of
/// acknowledging one live-preview stream frame by frame, the receiver names the
/// last Relay frame counter it opened, which releases every frame up to it from
/// the sender's flow window. The cumulative counts are diagnostic; the sender
/// accounts bytes from what it wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFlowAckV1 {
    /// Highest `RelayEncryptedFrame::counter` opened on this Relay session.
    pub received_counter: u64,
    /// Encrypted frames received on this Relay session so far.
    #[serde(default)]
    pub received_frames: u64,
    /// Bytes of those frames as they arrived from the Relay.
    #[serde(default)]
    pub received_bytes: u64,
}

/// A receiver acknowledges after this many unacknowledged bytes...
pub const REMOTE_FLOW_ACK_EVERY_BYTES: u64 = 256 * 1024;
/// ...or this many unacknowledged frames...
pub const REMOTE_FLOW_ACK_EVERY_FRAMES: u64 = 16;
/// ...and never holds an acknowledgement for longer than this.
pub const REMOTE_FLOW_ACK_EVERY_MS: i64 = 250;

/// The receiver half of `flow_ack_v1`: decides when the frames read so far
/// are worth acknowledging. Plain state over an explicit clock, so the same
/// policy drives the phone, the desktop client and the desktop's tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteFlowAckTracker {
    last_counter: u64,
    frames: u64,
    bytes: u64,
    acked_counter: u64,
    unacked_frames: u64,
    unacked_bytes: u64,
    /// When the oldest unacknowledged frame arrived.
    unacked_since_ms: Option<i64>,
}

impl RemoteFlowAckTracker {
    /// Records one opened frame. Returns the acknowledgement to send now, if
    /// the frame crossed the byte or frame threshold.
    pub fn on_frame(&mut self, counter: u64, bytes: u64, now_ms: i64) -> Option<RemoteFlowAckV1> {
        self.observe(counter, bytes, now_ms);
        self.due(now_ms)
    }

    /// Records one opened frame without deciding anything, for a receiver
    /// that may not acknowledge yet.
    ///
    /// A frame at or below the counter already acknowledged (a caller that
    /// replays one) is counted, but owes nothing: it never starts the
    /// acknowledgement clock, so [`Self::deadline_ms`] cannot name a deadline
    /// that [`Self::due`] would then refuse to answer.
    ///
    /// `now_ms` should come from a monotonic clock: a deadline measured on a
    /// wall clock that steps backwards would hold the acknowledgement until
    /// the clock catches up.
    pub fn observe(&mut self, counter: u64, bytes: u64, now_ms: i64) {
        self.last_counter = self.last_counter.max(counter);
        self.frames = self.frames.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.last_counter <= self.acked_counter {
            return;
        }
        self.unacked_frames = self.unacked_frames.saturating_add(1);
        self.unacked_bytes = self.unacked_bytes.saturating_add(bytes);
        self.unacked_since_ms.get_or_insert(now_ms);
    }

    /// The acknowledgement owed now: the unacknowledged frames crossed the
    /// byte or frame threshold, or the oldest of them has waited
    /// [`REMOTE_FLOW_ACK_EVERY_MS`].
    pub fn due(&mut self, now_ms: i64) -> Option<RemoteFlowAckV1> {
        let since = self.unacked_since_ms?;
        if self.unacked_bytes >= REMOTE_FLOW_ACK_EVERY_BYTES
            || self.unacked_frames >= REMOTE_FLOW_ACK_EVERY_FRAMES
            || now_ms.saturating_sub(since) >= REMOTE_FLOW_ACK_EVERY_MS
        {
            return self.take();
        }
        None
    }

    /// When [`Self::due`] will next return an acknowledgement, if any is owed.
    pub fn deadline_ms(&self) -> Option<i64> {
        self.unacked_since_ms
            .map(|since| since.saturating_add(REMOTE_FLOW_ACK_EVERY_MS))
    }

    /// Everything read so far, acknowledged now regardless of thresholds.
    /// With nothing new to acknowledge it returns `None` and owes nothing
    /// afterwards either.
    pub fn take(&mut self) -> Option<RemoteFlowAckV1> {
        self.unacked_frames = 0;
        self.unacked_bytes = 0;
        self.unacked_since_ms = None;
        if self.last_counter <= self.acked_counter {
            return None;
        }
        self.acked_counter = self.last_counter;
        Some(RemoteFlowAckV1 {
            received_counter: self.last_counter,
            received_frames: self.frames,
            received_bytes: self.bytes,
        })
    }
}

/// Key of the object an `agent_session` event carries in its payload when it
/// stands for live events the desktop's Relay writer collapsed under pressure.
pub const REMOTE_RELAY_BEHIND_PAYLOAD_KEY: &str = "relayBehind";

/// What a collapsed run of live `agent_session` events said: one session is
/// behind and must catch up from its timeline.
///
/// The marker event takes the outer `sequence` of the last event it replaces,
/// so a client's cursor sees the gap the dropped events left and asks for the
/// catch-up it always asks for on a gap (`Lagged`, timeline refetch); this
/// payload only lets it name the session. It parses as no timeline event, so
/// a client that does not know it still treats the frame as a lag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRelayBehindV1 {
    pub session_id: Option<VibexSessionId>,
    /// The session's last timeline sequence the device was sent before the
    /// collapsed run; it catches up from after this one.
    pub after_sequence: Option<u64>,
    /// Live events the marker replaces.
    pub skipped_events: u64,
}

impl RemoteRelayBehindV1 {
    pub fn to_payload(&self) -> JsonValue {
        let mut object = serde_json::Map::new();
        object.insert(
            REMOTE_RELAY_BEHIND_PAYLOAD_KEY.to_string(),
            serde_json::to_value(self).unwrap_or(JsonValue::Null),
        );
        JsonValue::Object(object)
    }

    /// The marker an event payload carries, if it is one.
    pub fn from_payload(payload: Option<&JsonValue>) -> Option<Self> {
        payload?
            .get(REMOTE_RELAY_BEHIND_PAYLOAD_KEY)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteControlMessageV2 {
    Hello(RemoteHello),
    ServerInfo(RemoteServerInfoV2),
    Ping(RemotePing),
    Pong(RemotePing),
    Subscribe(RemoteSubscribeRequestV2),
    Subscribed(RemoteSubscriptionAcceptedV2),
    Attach(RemoteAttachRequestV2),
    Attached(RemoteAttachmentAcceptedV2),
    Detach(RemoteDetachRequestV2),
    Detached(RemoteDetachRequestV2),
    ResyncRequired(RemoteResyncRequired),
    Close(RemoteCloseReason),
    FrameAck(RemotePhoneFrameAckV2),
    /// Sent by a Relay receiver only to a server that advertised
    /// [`REMOTE_CAPABILITY_FLOW_ACK_V1`]; an older server rejects it.
    FlowAck(RemoteFlowAckV1),
    Unknown,
}

impl<'de> Deserialize<'de> for RemoteControlMessageV2 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct TaggedControl {
            #[serde(rename = "type")]
            kind: String,
            #[serde(default)]
            data: Option<JsonValue>,
        }

        let tagged = TaggedControl::deserialize(deserializer)?;
        let data = tagged.data.unwrap_or(JsonValue::Null);
        macro_rules! decode {
            ($ty:ty, $variant:ident) => {
                serde_json::from_value::<$ty>(data)
                    .map(Self::$variant)
                    .map_err(serde::de::Error::custom)
            };
        }
        match tagged.kind.as_str() {
            "hello" => decode!(RemoteHello, Hello),
            "server_info" => decode!(RemoteServerInfoV2, ServerInfo),
            "ping" => decode!(RemotePing, Ping),
            "pong" => decode!(RemotePing, Pong),
            "subscribe" => decode!(RemoteSubscribeRequestV2, Subscribe),
            "subscribed" => decode!(RemoteSubscriptionAcceptedV2, Subscribed),
            "attach" => decode!(RemoteAttachRequestV2, Attach),
            "attached" => decode!(RemoteAttachmentAcceptedV2, Attached),
            "detach" => decode!(RemoteDetachRequestV2, Detach),
            "detached" => decode!(RemoteDetachRequestV2, Detached),
            "resync_required" => decode!(RemoteResyncRequired, ResyncRequired),
            "close" => decode!(RemoteCloseReason, Close),
            "frame_ack" => decode!(RemotePhoneFrameAckV2, FrameAck),
            "flow_ack" => decode!(RemoteFlowAckV1, FlowAck),
            _ => Ok(Self::Unknown),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMutationContract {
    pub idempotency_key: String,
    pub expected_revision: Option<String>,
    pub expected_generation: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRpcRequestV2 {
    pub request_id: RequestId,
    pub correlation_id: Option<CorrelationId>,
    pub operation: String,
    #[serde(default)]
    pub timeout_class: RemoteTimeoutClass,
    pub mutation: Option<RemoteMutationContract>,
    pub payload: Option<JsonValue>,
    pub created_at_ms: i64,
}

impl RemoteRpcRequestV2 {
    pub fn new(operation: RemoteOperationKind, payload: Option<JsonValue>) -> Self {
        let operation = serde_json::to_value(operation)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unsupported".to_string());
        Self {
            request_id: RequestId::new(),
            correlation_id: None,
            operation,
            timeout_class: RemoteTimeoutClass::Standard,
            mutation: None,
            payload,
            created_at_ms: unix_timestamp_ms(),
        }
    }

    /// Whether this request may use the RPC slots a connection keeps in
    /// reserve: interactive requests, and the catalogue reads a client needs
    /// before it can show anything (info, sessions and their delta, workspaces,
    /// runtime options, sidebar organization). Both the gateway and the client gate use this, so a burst of
    /// session reads cannot starve them on either side.
    pub fn is_priority(&self) -> bool {
        if self.timeout_class == RemoteTimeoutClass::Interactive {
            return true;
        }
        if self.mutation.is_some() {
            return false;
        }
        match self.operation.as_str() {
            "handshake" | "health" | "info" | "catch_up" => true,
            "agent_session" | "workspace_file" => self
                .payload
                .as_ref()
                .and_then(|payload| payload.get("type"))
                .and_then(JsonValue::as_str)
                .is_some_and(|kind| {
                    matches!(
                        kind,
                        "list_sessions"
                            | "list_sessions_since"
                            | "list_runtime_options"
                            | "list_workspaces"
                            | "get_sidebar_organization"
                    )
                }),
            _ => false,
        }
    }

    /// The operation this request names, or `None` for one this build does
    /// not know.
    pub fn operation_kind(&self) -> Option<RemoteOperationKind> {
        match self.operation.as_str() {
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

    /// Whether the operation is provably read-only: decided from the typed
    /// request itself (`is_read_only`, an exhaustive match per request type).
    /// A mutation contract on the request can only make this stricter. A
    /// payload that does not decode (including one without its `auth`), an
    /// unknown operation, and the Bot and Forge passthroughs are not.
    pub fn is_read_only(&self) -> bool {
        fn read_only<T: serde::de::DeserializeOwned>(
            payload: Option<&JsonValue>,
            is_read_only: impl FnOnce(&T) -> bool,
        ) -> bool {
            // Deserializes from the borrowed tree; the payload is not cloned.
            payload
                .and_then(|payload| T::deserialize(payload).ok())
                .is_some_and(|request| is_read_only(&request))
        }

        if self.mutation.is_some() {
            return false;
        }
        let Some(operation) = self.operation_kind() else {
            return false;
        };
        let payload = self.payload.as_ref();
        match operation {
            RemoteOperationKind::AgentSession => {
                read_only(payload, crate::RemoteAgentRequest::is_read_only)
            }
            RemoteOperationKind::WorkspaceFile
            | RemoteOperationKind::Git
            | RemoteOperationKind::Terminal => {
                read_only(payload, crate::RemoteWorkbenchRequest::is_read_only)
            }
            RemoteOperationKind::ProviderSettings => {
                read_only(payload, crate::RemoteProviderRequest::is_read_only)
            }
            RemoteOperationKind::DeviceManagement => {
                read_only(payload, RemoteDeviceRequest::is_read_only)
            }
            RemoteOperationKind::ScheduledTasks => {
                read_only(payload, crate::RemoteScheduledRequest::is_read_only)
            }
            RemoteOperationKind::Automation => {
                read_only(payload, crate::RemoteAutomationRequest::is_read_only)
            }
            RemoteOperationKind::Handshake
            | RemoteOperationKind::Health
            | RemoteOperationKind::Info
            | RemoteOperationKind::CatchUp
            | RemoteOperationKind::Unsupported => false,
        }
    }

    /// Whether this request carries nothing secret once its `auth` is left
    /// out ([`REMOTE_CAPABILITY_CONNECTION_AUTH_V1`]), so a frame holding it
    /// may be compressed.
    ///
    /// Credentials travel in requests that change something (a provider
    /// credential or profile secret, an auth environment or callback, a
    /// pairing claim, or a mutating/sensitive Bot or Forge action); none is
    /// read-only. So only read-only requests ([`Self::is_read_only`]) qualify,
    /// and device management is excluded outright, as it is for answers. Decide
    /// this before the `auth` is taken out: a request without it does not
    /// decode.
    pub fn compressible_without_auth(&self) -> bool {
        self.operation_kind() != Some(RemoteOperationKind::DeviceManagement) && self.is_read_only()
    }

    /// Removes the per-request proof (`data.auth`) from the payload, for a
    /// server that authenticates from the connection
    /// ([`REMOTE_CAPABILITY_CONNECTION_AUTH_V1`]). Returns whether there was
    /// one.
    pub fn strip_auth(&mut self) -> bool {
        self.payload
            .as_mut()
            .and_then(|payload| payload.get_mut("data"))
            .and_then(JsonValue::as_object_mut)
            .is_some_and(|data| data.remove("auth").is_some())
    }

    /// Puts the connection's proof in the payload's `data.auth`, replacing
    /// whatever the client sent there. A payload without a `data` object is
    /// left as it is (the request is refused later as invalid).
    pub fn fill_auth(&mut self, proof: &RemoteAuthProof) {
        let Some(data) = self
            .payload
            .as_mut()
            .and_then(|payload| payload.get_mut("data"))
            .and_then(JsonValue::as_object_mut)
        else {
            return;
        };
        if let Ok(auth) = serde_json::to_value(proof) {
            data.insert("auth".to_string(), auth);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProtocolError {
    pub error: VibexError,
    pub retryable: bool,
    pub retry_after_ms: Option<u32>,
}

impl RemoteProtocolError {
    pub fn from_error(error: VibexError) -> Self {
        let retryable = matches!(
            error.category,
            ErrorCategory::Process | ErrorCategory::Storage | ErrorCategory::Remote
        );
        Self {
            error,
            retryable,
            retry_after_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRpcResultMetadata {
    pub revision: Option<String>,
    pub generation: Option<u64>,
    pub cursor: Option<u64>,
    pub resync_required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRpcResponseV2 {
    pub request_id: RequestId,
    pub correlation_id: Option<CorrelationId>,
    pub payload: Option<JsonValue>,
    pub error: Option<RemoteProtocolError>,
    #[serde(default)]
    pub metadata: RemoteRpcResultMetadata,
    pub completed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEventV2 {
    pub event_id: EventId,
    pub channel: String,
    pub generation: u64,
    pub sequence: u64,
    pub correlation_id: Option<CorrelationId>,
    pub payload: Option<JsonValue>,
    pub emitted_at_ms: i64,
}

pub const REMOTE_CAPABILITY_ANDROID_VSCREEN_V1: &str = "android_vscreen.v1";

/// The device can push a live screen stream, not just answer `observe` with one
/// still. Advertised separately from `android_vscreen.v1` so a phone on an older
/// build keeps working with the still-image path.
pub const REMOTE_CAPABILITY_ANDROID_VSCREEN_STREAM_V1: &str = "android_vscreen.stream.v1";

/// The device can merge on-device OCR boxes into a sparse accessibility tree.
pub const REMOTE_CAPABILITY_ANDROID_VSCREEN_OCR_V1: &str = "android_vscreen.ocr.v1";

/// End-to-end flow-control acknowledgement for live phone preview frames
/// (`RemoteControlMessageV2::FrameAck`). Both client and gateway advertise it so
/// older builds see zero wire changes.
pub const REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1: &str = "phone_frame_ack.v1";

/// Relay flow control for everything the desktop sends a Relay peer, the
/// generalisation of [`REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1`]. A Relay device
/// advertises it in its Relay hello to say it will send
/// [`RemoteControlMessageV2::FlowAck`]; the desktop advertises it in the Relay
/// `ServerInfo` to say it accepts them. A device acknowledges only a desktop
/// that advertised it, and a desktop windows only a device that advertised it
/// (any other device is paced at half rate instead).
pub const REMOTE_CAPABILITY_FLOW_ACK_V1: &str = "flow_ack_v1";

/// The runtime keeps a revision of its root-session catalogue and answers
/// `RemoteAgentRequest::ListSessionsSince`. Advertised by the server; a client
/// never sends that request to a runtime without it.
pub const REMOTE_CAPABILITY_CATALOG_DELTA_V1: &str = "catalog_delta_v1";

/// The connection wants `sidebar` events to carry a
/// [`RemoteSidebarEventPayload`]. Advertised by the client in its hello; the
/// gateway strips the payload for every connection that did not ask, so an
/// older client sees exactly the payload-less invalidation it always did.
pub const REMOTE_CAPABILITY_SIDEBAR_EVENT_PAYLOAD_V1: &str = "sidebar_event_payload_v1";

/// The server replays missed live events to a subscription that carries
/// [`RemoteReplayCursors`]. Advertised by the server; a client never sends
/// `replay` to a server without it.
pub const REMOTE_CAPABILITY_EVENT_REPLAY_V1: &str = "event_replay_v1";

/// Most timeline bytes one subscription's replay sends, across its sessions.
/// A backlog that does not fit (even a single item larger than this) is
/// answered with a resync instead.
pub const REMOTE_REPLAY_MAX_BYTES: u32 = REMOTE_TIMELINE_PAGE_MAX_BYTES;

/// Most timeline items one subscription's replay sends, across its sessions.
///
/// Half the client's 256-event queue: the replay lands before the client
/// starts draining (it reads the catalogue first), and the rest of the queue
/// is left for the handshake's resync notices and the live events that follow.
pub const REMOTE_REPLAY_MAX_ITEMS: u32 = 128;

/// Most sessions one subscription asks to replay; the rest are out of range.
pub const REMOTE_REPLAY_MAX_SESSIONS: usize = 16;

/// The `ResyncRequired` reason for a replay the server cannot answer.
pub const REMOTE_REPLAY_OUT_OF_RANGE: &str = "replay_out_of_range";

/// The connection wants live `BotEvent` payloads over the `bot` domain event
/// channel. Advertised by both client and gateway in hello capabilities so
/// older builds never receive unexpected `bot` channel events.
pub const REMOTE_CAPABILITY_BOT_EVENTS_V1: &str = "bot_events.v1";

/// Direct (LAN / Tailscale WebSocket) frame compression. A side that
/// advertises it inflates binary WebSocket frames that start with the deflate
/// frame marker (`0x01`, then raw deflate of one JSON frame; the codec of the
/// Relay's `plaintext_deflate_v1`). The client advertises it in its Direct
/// hello, the gateway in its Direct `ServerInfo`; each side compresses only
/// toward a peer that advertised it, and only frames that carry no
/// credential. Uncompressed text frames stay valid in both directions.
pub const REMOTE_CAPABILITY_FRAME_DEFLATE_V1: &str = "frame_deflate_v1";

/// Smallest JSON frame a `frame_deflate_v1` sender compresses. A frame is
/// sent compressed only when that makes it smaller.
pub const REMOTE_FRAME_DEFLATE_MIN_BYTES: usize = 1024;

/// Most bytes one `frame_deflate_v1` frame may inflate to: the WebSocket
/// message limit both ends already apply to an uncompressed frame (the
/// tungstenite and axum default of 64 MiB). A frame that inflates past it
/// closes the connection as a protocol error.
pub const REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES: usize = 64 * 1024 * 1024;

/// Live event batching. A client that advertises it in its hello (Direct and
/// Relay) reads `event_batch` frames ([`RemoteEventBatchV2`]): several live
/// events in one frame, applied in order as if each had arrived alone. The
/// server sends batches only to a client that advertised it, coalesces only
/// events that are next to each other on the connection's outbound queue,
/// and never holds back a control frame or an RPC answer for a batch.
pub const REMOTE_CAPABILITY_EVENT_BATCH_V1: &str = "event_batch_v1";

/// Most events one `event_batch` frame carries.
pub const REMOTE_EVENT_BATCH_MAX_EVENTS: usize = 64;

/// Most bytes of event JSON one `event_batch` frame carries. An event alone
/// at least this large goes in a frame of its own.
pub const REMOTE_EVENT_BATCH_MAX_BYTES: usize = 256 * 1024;

/// How long a sender may hold a live event, waiting for the next one, before
/// it sends what it holds. Any other frame ends the wait at once.
pub const REMOTE_EVENT_BATCH_WINDOW_MS: u64 = 25;

/// Chunked RPC answers. A client that advertises it in its hello reassembles
/// `rpc_response_chunk` frames ([`RemoteRpcResponseChunkV2`]); the server
/// then splits an answer whose JSON is longer than
/// [`REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES`] into chunks of at most that size,
/// sent in order. Every other client gets the answer whole, as before.
pub const REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1: &str = "chunked_response_v1";

/// Most bytes of answer JSON one chunk carries; an answer longer than this is
/// chunked. Escaped inside the chunk's JSON string, a chunk is at most twice
/// this, well under the Relay's 3 MiB frame limit once sealed.
pub const REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES: usize = 512 * 1024;

/// Longest answer, in bytes of JSON, a chunked answer may reassemble to: the
/// WebSocket message limit an unchunked answer already has on Direct. The
/// server answers a longer one with `remote_response_too_large` instead.
pub const REMOTE_CHUNKED_RESPONSE_MAX_BYTES: usize = REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES;

/// Most chunks one answer may have.
pub const REMOTE_CHUNKED_RESPONSE_MAX_CHUNKS: u32 =
    REMOTE_CHUNKED_RESPONSE_MAX_BYTES.div_ceil(REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES) as u32;

/// The server authenticates every RPC from its connection (the WS ticket and
/// hello, or the Relay hello) and fills each request's `auth` from it. A
/// client may then leave the per-request `RemoteAuthProof` (`data.auth`) out
/// of its RPC requests, so they carry no credential. Without it, a client
/// keeps sending the proof, which every server accepts.
pub const REMOTE_CAPABILITY_CONNECTION_AUTH_V1: &str = "connection_auth_v1";

/// Most session ids one `sidebar` event names in each of its lists. A
/// coalescing window that saw more sets `overflow` instead.
pub const REMOTE_SIDEBAR_EVENT_MAX_IDS: usize = 32;

/// What a `sidebar` event says about the catalogue change behind it.
///
/// `revision` is the catalogue revision after the change: a client that already
/// holds it (same `catalog_epoch`) has nothing to read. Otherwise it reads
/// `ListSessionsSince` from the revision it holds. The id lists are a hint for
/// rendering and are empty with `overflow: true` when the window changed more
/// than [`REMOTE_SIDEBAR_EVENT_MAX_IDS`] sessions or lost track of what changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarEventPayload {
    pub catalog_epoch: u64,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_session_ids: Vec<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_session_ids: Vec<VibexSessionId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overflow: bool,
}

/// The device is an exec-only compute worker that answers `device.exec.*`.
/// The gateway honours it only from a device whose stored role is
/// `RemoteDeviceRole::ComputeWorker`; any other device advertising it has it
/// stripped at connect time.
pub const REMOTE_CAPABILITY_COMPUTE_EXEC_V1: &str = "compute_exec.v1";

/// Every compute capability shares this prefix, so a later
/// `compute_exec.container.v1` is held to the same role rule without a new
/// gateway check.
pub const REMOTE_CAPABILITY_COMPUTE_EXEC_PREFIX: &str = "compute_exec.";

/// Cross-instance Bot-to-Bot collaboration and federated room capability.
/// Advertised by gateways supporting Phase 2 peer federation and honoured for
/// `PeerInstance` and `Client` connections (never `ComputeWorker`).
pub const REMOTE_CAPABILITY_PEER_FEDERATION_V1: &str = "peer_federation.v1";

/// Peer collaboration v2 capability negotiated between runtimes supporting
/// 4-tier colleague presets, two-stage ask-owner, multi-turn negotiation,
/// handoff claims, and tenant-filtered `PeerCollaborationUpdated` bot events.
pub const REMOTE_CAPABILITY_PEER_COLLAB_V2: &str = "peer_collab.v2";

/// Prefix shared by peer federation capabilities.
pub const REMOTE_CAPABILITY_PEER_FEDERATION_PREFIX: &str = "peer_federation.";

/// Where a compute worker claims the pairing code a runtime minted for it.
/// Phones, desktops and terminals claim at `/api/v2/pairing/code/claim`; the
/// entry point, not the claim body, says which kind of device is claiming.
pub const REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH: &str = "/api/v2/pairing/worker/claim";

/// Where a federated peer Vibex runtime claims a pairing code minted for
/// `RemoteDeviceRole::PeerInstance`. Keeping a distinct entry point ensures
/// client or compute-worker codes can never be claimed as peer runtimes.
pub const REMOTE_PEER_INSTANCE_PAIRING_CLAIM_PATH: &str = "/api/v2/pairing/peer/claim";

/// Reverse device RPC namespace served by a phone with virtual-screen control.
pub const REMOTE_DEVICE_RPC_PHONE_PREFIX: &str = "device.phone.";

/// Reverse device RPC namespace served by a compute worker.
pub const REMOTE_DEVICE_RPC_EXEC_PREFIX: &str = "device.exec.";

/// Worker identity, platform and capacity; see `ComputeExecStatusResponse`.
pub const REMOTE_DEVICE_RPC_EXEC_STATUS: &str = "device.exec.status";

/// The worker runs jobs (`device.exec.submit` and the rest of the job
/// methods). A Phase 1 worker advertises only `compute_exec.v1` and is never
/// sent a job method; a worker that cannot run jobs on its platform (native
/// Windows, for now) does not advertise it either.
pub const REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1: &str = "compute_exec.jobs.v1";

/// How strongly a device RPC method needs a capability on the connection that
/// carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteDeviceRpcCapabilityRequirement {
    pub capability: &'static str,
    /// `true` refuses the call when no connection of the device advertises the
    /// capability; `false` only prefers such a connection. Phone RPCs keep the
    /// historical preference so a phone that has not reported readiness yet
    /// can still answer them.
    pub required: bool,
}

/// The capability a device RPC method's namespace needs, if any.
pub fn remote_device_rpc_capability_requirement(
    method: &str,
) -> Option<RemoteDeviceRpcCapabilityRequirement> {
    if method.starts_with(REMOTE_DEVICE_RPC_EXEC_PREFIX) {
        // Job methods need a worker that says it runs jobs; status and any
        // method a newer runtime adds need only the base capability.
        let jobs = crate::compute_exec::ComputeExecMethod::parse(method)
            .is_some_and(crate::compute_exec::ComputeExecMethod::needs_jobs_capability);
        Some(RemoteDeviceRpcCapabilityRequirement {
            capability: if jobs {
                REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1
            } else {
                REMOTE_CAPABILITY_COMPUTE_EXEC_V1
            },
            required: true,
        })
    } else if method.starts_with(REMOTE_DEVICE_RPC_PHONE_PREFIX) {
        Some(RemoteDeviceRpcCapabilityRequirement {
            capability: REMOTE_CAPABILITY_ANDROID_VSCREEN_V1,
            required: false,
        })
    } else {
        None
    }
}

/// The only role a reverse device RPC `method` may be routed to.
///
/// `device.exec.*` reaches compute workers only. Every other device RPC
/// namespace, the phone's included, reaches clients only: a compute worker
/// answers nothing but exec, whatever it advertises.
pub fn remote_device_rpc_target_role(method: &str) -> RemoteDeviceRole {
    if method.starts_with(REMOTE_DEVICE_RPC_EXEC_PREFIX) {
        RemoteDeviceRole::ComputeWorker
    } else {
        RemoteDeviceRole::Client
    }
}

/// Whether a device with `role` may advertise `capability`.
///
/// - `Client` holds all non-compute capabilities.
/// - `ComputeWorker` holds `compute_exec.*` capabilities only.
/// - `PeerInstance` holds transport, bot-event, and `peer_federation.*`
///   capabilities, never `compute_exec.*` or phone virtual-screen capabilities.
/// - `Unknown` holds nothing.
pub fn remote_capability_allowed_for_role(role: RemoteDeviceRole, capability: &str) -> bool {
    let compute = capability.starts_with(REMOTE_CAPABILITY_COMPUTE_EXEC_PREFIX);
    let phone_vscreen = capability.starts_with("android_vscreen.")
        || capability == REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1;
    match role {
        RemoteDeviceRole::Client => !compute,
        RemoteDeviceRole::ComputeWorker => compute,
        RemoteDeviceRole::PeerInstance => !compute && !phone_vscreen,
        RemoteDeviceRole::Unknown => false,
    }
}

/// The capabilities from a hello the gateway will actually honour for a device
/// with `role`.
pub fn remote_device_capabilities_for_role(
    role: RemoteDeviceRole,
    capabilities: Vec<String>,
) -> Vec<String> {
    capabilities
        .into_iter()
        .filter(|capability| remote_capability_allowed_for_role(role, capability))
        .collect()
}

/// Stream id prefix a live phone screen frame carries. A frame with a request id
/// belongs to one `observe` call; one with this prefix belongs to an open
/// stream and is broadcast to whoever is watching.
pub const REMOTE_PHONE_STREAM_ID_PREFIX: &str = "phone-stream-";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRpcRequestV2 {
    pub request_id: RequestId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<JsonValue>,
    #[serde(default = "default_device_rpc_timeout_ms")]
    pub timeout_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    pub created_at_ms: i64,
}

fn default_device_rpc_timeout_ms() -> u32 {
    15_000
}

impl RemoteDeviceRpcRequestV2 {
    pub fn new(
        method: impl Into<String>,
        params: Option<JsonValue>,
        timeout_ms: u32,
        session_id: Option<VibexSessionId>,
    ) -> Self {
        Self {
            request_id: RequestId::new(),
            method: method.into(),
            params,
            timeout_ms: timeout_ms.max(1_000),
            session_id,
            created_at_ms: unix_timestamp_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRpcErrorV2 {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRpcResponseV2 {
    pub request_id: RequestId,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RemoteDeviceRpcErrorV2>,
    #[serde(default)]
    pub frame_attached: bool,
    pub completed_at_ms: i64,
}

impl RemoteDeviceRpcResponseV2 {
    pub fn success(request_id: RequestId, result: Option<JsonValue>, frame_attached: bool) -> Self {
        Self {
            request_id,
            ok: true,
            result,
            error: None,
            frame_attached,
            completed_at_ms: unix_timestamp_ms(),
        }
    }

    pub fn failure(
        request_id: RequestId,
        code: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            request_id,
            ok: false,
            result: None,
            error: Some(RemoteDeviceRpcErrorV2 {
                code: code.into(),
                message: message.into(),
                retryable,
            }),
            frame_attached: false,
            completed_at_ms: unix_timestamp_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceEventV2 {
    pub event_id: EventId,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<JsonValue>,
    pub emitted_at_ms: i64,
}

impl RemoteDeviceEventV2 {
    pub fn new(kind: impl Into<String>, payload: Option<JsonValue>) -> Self {
        Self {
            event_id: EventId::new(),
            kind: kind.into(),
            payload,
            emitted_at_ms: unix_timestamp_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "body", rename_all = "snake_case")]
pub enum RemoteJsonMessageV2 {
    Control(RemoteControlMessageV2),
    RpcRequest(RemoteRpcRequestV2),
    RpcResponse(RemoteRpcResponseV2),
    Event(RemoteEventV2),
    DeviceRpcRequest(RemoteDeviceRpcRequestV2),
    DeviceRpcResponse(RemoteDeviceRpcResponseV2),
    DeviceEvent(RemoteDeviceEventV2),
    /// Sent only to a client that advertised
    /// [`REMOTE_CAPABILITY_EVENT_BATCH_V1`].
    EventBatch(RemoteEventBatchV2),
    /// Sent only to a client that advertised
    /// [`REMOTE_CAPABILITY_CHUNKED_RESPONSE_V1`].
    RpcResponseChunk(RemoteRpcResponseChunkV2),
    Unknown,
}

/// Several live events in one frame (`event_batch_v1`), in the order they
/// were emitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEventBatchV2 {
    pub events: Vec<RemoteEventV2>,
}

/// One piece of an RPC answer (`chunked_response_v1`).
///
/// `data` is the next stretch of the answer's JSON text (the
/// `RemoteJsonMessageV2::RpcResponse` frame the answer would otherwise have
/// been), cut on character boundaries. Chunks arrive in order, `index` from 0
/// to `count - 1`; every chunk of one answer names the same `count` and
/// `total_bytes`, the length of the whole text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRpcResponseChunkV2 {
    pub request_id: RequestId,
    pub index: u32,
    pub count: u32,
    pub total_bytes: u64,
    pub data: String,
}

/// Splits the JSON text of an RPC answer frame into `chunked_response_v1`
/// chunks of at most `chunk_bytes` bytes each, cut on character boundaries.
/// `None` when the text is empty, `chunk_bytes` is too small to hold a
/// character, or there would be more chunks than a `u32` counts.
pub fn split_rpc_response_chunks(
    request_id: &RequestId,
    text: &str,
    chunk_bytes: usize,
) -> Option<Vec<RemoteRpcResponseChunkV2>> {
    if text.is_empty() || chunk_bytes < 4 {
        return None;
    }
    let mut pieces = Vec::with_capacity(text.len().div_ceil(chunk_bytes));
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = chunk_bytes.min(rest.len());
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        pieces.push(piece);
        rest = tail;
    }
    let count = u32::try_from(pieces.len()).ok()?;
    let total_bytes = text.len() as u64;
    Some(
        pieces
            .into_iter()
            .enumerate()
            .map(|(index, piece)| RemoteRpcResponseChunkV2 {
                request_id: request_id.clone(),
                index: index as u32,
                count,
                total_bytes,
                data: piece.to_string(),
            })
            .collect(),
    )
}

impl<'de> Deserialize<'de> for RemoteJsonMessageV2 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct TaggedMessage {
            kind: String,
            #[serde(default)]
            body: Option<JsonValue>,
        }

        let tagged = TaggedMessage::deserialize(deserializer)?;
        let body = tagged.body.unwrap_or(JsonValue::Null);
        macro_rules! decode {
            ($ty:ty, $variant:ident) => {
                serde_json::from_value::<$ty>(body)
                    .map(Self::$variant)
                    .map_err(serde::de::Error::custom)
            };
        }
        match tagged.kind.as_str() {
            "control" => decode!(RemoteControlMessageV2, Control),
            "rpc_request" => decode!(RemoteRpcRequestV2, RpcRequest),
            "rpc_response" => decode!(RemoteRpcResponseV2, RpcResponse),
            "event" => decode!(RemoteEventV2, Event),
            "device_rpc_request" => decode!(RemoteDeviceRpcRequestV2, DeviceRpcRequest),
            "device_rpc_response" => decode!(RemoteDeviceRpcResponseV2, DeviceRpcResponse),
            "device_event" => decode!(RemoteDeviceEventV2, DeviceEvent),
            "event_batch" => decode!(RemoteEventBatchV2, EventBatch),
            "rpc_response_chunk" => decode!(RemoteRpcResponseChunkV2, RpcResponseChunk),
            _ => Ok(Self::Unknown),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteBinaryFrameKind {
    TerminalInput,
    TerminalOutput,
    TerminalSnapshot,
    BrowserFrame,
    BrowserInput,
    FileUploadChunk,
    FileDownloadChunk,
    FileSnapshot,
    PhoneScreenFrame,
    ComputerFrame,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteBinaryFrameKind,
    "terminal_input" => RemoteBinaryFrameKind::TerminalInput,
    "terminal_output" => RemoteBinaryFrameKind::TerminalOutput,
    "terminal_snapshot" => RemoteBinaryFrameKind::TerminalSnapshot,
    "browser_frame" => RemoteBinaryFrameKind::BrowserFrame,
    "browser_input" => RemoteBinaryFrameKind::BrowserInput,
    "file_upload_chunk" => RemoteBinaryFrameKind::FileUploadChunk,
    "file_download_chunk" => RemoteBinaryFrameKind::FileDownloadChunk,
    "file_snapshot" => RemoteBinaryFrameKind::FileSnapshot,
    "phone_screen_frame" => RemoteBinaryFrameKind::PhoneScreenFrame,
    "computer_frame" => RemoteBinaryFrameKind::ComputerFrame,
    "unknown" => RemoteBinaryFrameKind::Unknown,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBinaryFrameHeader {
    pub protocol_version: crate::RemoteProtocolVersion,
    pub kind: RemoteBinaryFrameKind,
    pub stream_id: String,
    pub request_id: Option<RequestId>,
    pub generation: u64,
    pub sequence: u64,
    pub offset: u64,
    pub total_size: Option<u64>,
    pub snapshot: bool,
    pub end_of_stream: bool,
    pub checksum_sha256: Option<String>,
    pub payload_length: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct RemoteBinaryFrame {
    pub header: RemoteBinaryFrameHeader,
    pub payload: Vec<u8>,
}

impl fmt::Debug for RemoteBinaryFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteBinaryFrame")
            .field("kind", &self.header.kind)
            .field("stream_id", &self.header.stream_id)
            .field("generation", &self.header.generation)
            .field("sequence", &self.header.sequence)
            .field("payload_length", &self.payload.len())
            .finish()
    }
}

impl RemoteBinaryFrame {
    pub fn encode(mut self) -> Result<Vec<u8>, VibexError> {
        if self.payload.len() > REMOTE_V2_MAX_BINARY_PAYLOAD_BYTES {
            return Err(VibexError::validation(
                "remote_binary_payload_too_large",
                "remote binary payload exceeds the frame limit",
            ));
        }
        self.header.payload_length = u32::try_from(self.payload.len()).map_err(|_| {
            VibexError::validation(
                "remote_binary_payload_too_large",
                "remote binary payload length is invalid",
            )
        })?;
        let header = serde_json::to_vec(&self.header).map_err(|_| {
            VibexError::validation(
                "remote_binary_header_invalid",
                "remote binary header could not be encoded",
            )
        })?;
        if header.len() > REMOTE_V2_MAX_BINARY_HEADER_BYTES {
            return Err(VibexError::validation(
                "remote_binary_header_too_large",
                "remote binary header exceeds the frame limit",
            ));
        }
        let header_length = u32::try_from(header.len()).map_err(|_| {
            VibexError::validation(
                "remote_binary_header_too_large",
                "remote binary header length is invalid",
            )
        })?;
        let mut encoded = Vec::with_capacity(8 + header.len() + self.payload.len());
        encoded.extend_from_slice(&REMOTE_V2_BINARY_MAGIC);
        encoded.extend_from_slice(&header_length.to_be_bytes());
        encoded.extend_from_slice(&header);
        encoded.extend_from_slice(&self.payload);
        Ok(encoded)
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, VibexError> {
        if encoded.len() < 8 || encoded[..4] != REMOTE_V2_BINARY_MAGIC {
            return Err(VibexError::validation(
                "remote_binary_magic_invalid",
                "remote binary frame has an invalid magic prefix",
            ));
        }
        let header_length = u32::from_be_bytes(encoded[4..8].try_into().map_err(|_| {
            VibexError::validation(
                "remote_binary_header_invalid",
                "remote binary frame header length is invalid",
            )
        })?) as usize;
        if header_length == 0 || header_length > REMOTE_V2_MAX_BINARY_HEADER_BYTES {
            return Err(VibexError::validation(
                "remote_binary_header_invalid",
                "remote binary frame header length is out of range",
            ));
        }
        let payload_offset = 8usize.checked_add(header_length).ok_or_else(|| {
            VibexError::validation(
                "remote_binary_header_invalid",
                "remote binary frame header length overflowed",
            )
        })?;
        if payload_offset > encoded.len() {
            return Err(VibexError::validation(
                "remote_binary_truncated",
                "remote binary frame is truncated",
            ));
        }
        let header: RemoteBinaryFrameHeader = serde_json::from_slice(&encoded[8..payload_offset])
            .map_err(|_| {
            VibexError::validation(
                "remote_binary_header_invalid",
                "remote binary frame header is invalid",
            )
        })?;
        let payload = encoded[payload_offset..].to_vec();
        if payload.len() > REMOTE_V2_MAX_BINARY_PAYLOAD_BYTES
            || usize::try_from(header.payload_length).ok() != Some(payload.len())
        {
            return Err(VibexError::validation(
                "remote_binary_payload_length_mismatch",
                "remote binary frame payload length does not match its header",
            ));
        }
        if header.protocol_version.major != REMOTE_PROTOCOL_V2_MAJOR {
            return Err(VibexError::new(
                ErrorCategory::Remote,
                "remote_protocol_version_unsupported",
                "remote binary frame protocol version is unsupported",
            ));
        }
        Ok(Self { header, payload })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePairingTransport {
    Direct,
    Tailnet,
    SelfHostedRelay,
    Unknown,
}

impl_unknown_safe_enum!(
    RemotePairingTransport,
    "direct" => RemotePairingTransport::Direct,
    "tailnet" => RemotePairingTransport::Tailnet,
    "self_hosted_relay" => RemotePairingTransport::SelfHostedRelay,
    "unknown" => RemotePairingTransport::Unknown,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingCandidate {
    pub transport: RemotePairingTransport,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_room_id: Option<crate::RelayRoomId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_pc_peer_id: Option<crate::RelayPeerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_pc_public_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingOfferSummary {
    pub format_version: u16,
    pub protocol_range: RemoteProtocolVersionRange,
    pub server_id: String,
    pub server_identity_public_key: String,
    pub offer_id: RequestId,
    pub expires_at_ms: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_candidates: Vec<RemotePairingCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_candidate: Option<RemotePairingCandidate>,
    pub permission_level: RemoteDevicePermissionLevel,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_known_action_classes"
    )]
    pub granted_permissions: Vec<RemoteActionClass>,
    pub canceled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_device_id: Option<DeviceId>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingOffer {
    #[serde(flatten)]
    pub summary: RemotePairingOfferSummary,
    pub one_time_challenge: String,
    /// Optional base64url DER certificate pinned by the runtime's local LAN
    /// HTTPS gateway when this offer advertises a local-network Direct route
    /// (such as reciprocal LAN Bot Link pairing). Clients MUST only attach this
    /// pin to `https://` local-network IP candidates, never to public hosts or
    /// Relay origins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_tls_certificate_der: Option<String>,
}

/// One of the three ways a runtime publishes itself so a device can reach it.
///
/// This is the *publication* half of pairing, not a pairing verb: an offer needs
/// a published route underneath it, and a client that can name the routes can
/// say why an offer is unavailable instead of showing an empty page. The names
/// are the desktop Remote Access page's, so an operator reads the same word on
/// both surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePairingPublicationMethod {
    TailscaleServe,
    Direct,
    SelfHostedRelay,
    Unknown,
}

impl_unknown_safe_enum!(
    RemotePairingPublicationMethod,
    "tailscale_serve" => RemotePairingPublicationMethod::TailscaleServe,
    "direct" => RemotePairingPublicationMethod::Direct,
    "self_hosted_relay" => RemotePairingPublicationMethod::SelfHostedRelay,
    "unknown" => RemotePairingPublicationMethod::Unknown,
);

impl RemotePairingPublicationMethod {
    pub const ALL: [Self; 3] = [Self::TailscaleServe, Self::Direct, Self::SelfHostedRelay];
}

/// How far one publication got, as the authority last left it.
///
/// The vocabulary is the desktop controller's: a reader who learned what
/// "needs confirmation" means on the Remote Access page reads the same state on
/// a terminal. `Unknown` is a state this client's vocabulary predates, which is
/// drawn as "in progress" rather than guessed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePairingPublicationState {
    #[default]
    Disabled,
    Checking,
    ConfirmationNeeded,
    Enabling,
    Online,
    Degraded,
    RepairRequired,
    Conflict,
    Stopping,
    Error,
    Unknown,
}

impl_unknown_safe_enum!(
    RemotePairingPublicationState,
    "disabled" => RemotePairingPublicationState::Disabled,
    "checking" => RemotePairingPublicationState::Checking,
    "confirmation_needed" => RemotePairingPublicationState::ConfirmationNeeded,
    "enabling" => RemotePairingPublicationState::Enabling,
    "online" => RemotePairingPublicationState::Online,
    "degraded" => RemotePairingPublicationState::Degraded,
    "repair_required" => RemotePairingPublicationState::RepairRequired,
    "conflict" => RemotePairingPublicationState::Conflict,
    "stopping" => RemotePairingPublicationState::Stopping,
    "error" => RemotePairingPublicationState::Error,
    "unknown" => RemotePairingPublicationState::Unknown,
);

impl RemotePairingPublicationState {
    /// Whether a device could reach this runtime over the publication as it
    /// stands. The question a pairing row asks, so it is asked in one place.
    pub const fn is_reachable(self) -> bool {
        matches!(self, Self::Online | Self::Degraded)
    }
}

/// What an operator has to do about a publication that is not simply online.
///
/// The client cannot perform any of these: enabling a route moves a Tailscale
/// Serve config, a certificate, or a relay enrollment, and confirming a port is
/// a decision about a machine the reader may not be sitting in front of. The
/// value travels so a terminal can say *what* is wrong in the desktop page's own
/// words instead of a generic failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePairingPublicationRecovery {
    #[default]
    None,
    Retry,
    ConfirmPort,
    RepairRoute,
    Configure,
    ManualCommand,
    RePair,
    Unknown,
}

impl_unknown_safe_enum!(
    RemotePairingPublicationRecovery,
    "none" => RemotePairingPublicationRecovery::None,
    "retry" => RemotePairingPublicationRecovery::Retry,
    "confirm_port" => RemotePairingPublicationRecovery::ConfirmPort,
    "repair_route" => RemotePairingPublicationRecovery::RepairRoute,
    "configure" => RemotePairingPublicationRecovery::Configure,
    "manual_command" => RemotePairingPublicationRecovery::ManualCommand,
    "re_pair" => RemotePairingPublicationRecovery::RePair,
    "unknown" => RemotePairingPublicationRecovery::Unknown,
);

/// One publication, as a client reads it.
///
/// `origin` is the public address a device would dial. It is the same value the
/// runtime already puts in an offer's candidates, and it never carries a secret:
/// the port is published so a reader can tell two Direct routes apart, and the
/// pairing code itself lives in the offer, not here.
///
/// Nothing here is strict about unknown fields, unlike the LAN discovery
/// payloads: this is a status read whose only job is to make an absence
/// explainable, so a runtime that grows a field must not turn an older client's
/// page into a decode failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingPublicationSummary {
    pub method: RemotePairingPublicationMethod,
    /// Whether an operator has switched this route on, which is a different
    /// question from whether it is up: "off because nobody enabled it" is the
    /// reader's own decision to make, and "on but not online" is not.
    pub desired_enabled: bool,
    pub state: RemotePairingPublicationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default)]
    pub recovery_action: RemotePairingPublicationRecovery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteLanPairingRequestState {
    Pending,
    Approved,
    Rejected,
    Expired,
    Claimed,
    Unknown,
}

impl_unknown_safe_enum!(
    RemoteLanPairingRequestState,
    "pending" => RemoteLanPairingRequestState::Pending,
    "approved" => RemoteLanPairingRequestState::Approved,
    "rejected" => RemoteLanPairingRequestState::Rejected,
    "expired" => RemoteLanPairingRequestState::Expired,
    "claimed" => RemoteLanPairingRequestState::Claimed,
    "unknown" => RemoteLanPairingRequestState::Unknown,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingDiscoverySummary {
    pub schema_version: String,
    pub window_id: RequestId,
    pub server_id: String,
    pub server_identity_public_key: String,
    pub protocol_range: RemoteProtocolVersionRange,
    pub permission_level: RemoteDevicePermissionLevel,
    pub expires_at_ms: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingRequest {
    pub window_id: RequestId,
    pub device_identity_public_key: String,
    pub display_name: String,
    pub client_nonce: String,
    pub request_secret: String,
    pub idempotency_key: String,
}

impl fmt::Debug for RemoteLanPairingRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteLanPairingRequest")
            .field("window_id", &self.window_id)
            .field("display_name", &self.display_name)
            .field(
                "has_device_identity_public_key",
                &!self.device_identity_public_key.is_empty(),
            )
            .field("has_client_nonce", &!self.client_nonce.is_empty())
            .field("has_request_secret", &!self.request_secret.is_empty())
            .field("has_idempotency_key", &!self.idempotency_key.is_empty())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingRequestAccepted {
    pub request_id: RequestId,
    pub verification_code: String,
    pub expires_at_ms: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingStatusRequest {
    pub request_id: RequestId,
    pub request_secret: String,
}

impl fmt::Debug for RemoteLanPairingStatusRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteLanPairingStatusRequest")
            .field("request_id", &self.request_id)
            .field("has_request_secret", &!self.request_secret.is_empty())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingStatusResponse {
    pub state: RemoteLanPairingRequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<RemotePairingOffer>,
}

impl fmt::Debug for RemoteLanPairingStatusResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteLanPairingStatusResponse")
            .field("state", &self.state)
            .field("offer", &self.offer)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingPendingRequestSummary {
    pub request_id: RequestId,
    pub display_name: String,
    pub device_fingerprint: String,
    pub verification_code: String,
    pub state: RemoteLanPairingRequestState,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingAdvertisement {
    pub advertisement_id: String,
    pub service_instance: String,
    pub display_name: String,
    pub direct_origin: String,
    pub protocol_min: u16,
    pub protocol_max: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLanPairingWindowSnapshot {
    pub discovery: RemoteLanPairingDiscoverySummary,
    pub advertisement: RemoteLanPairingAdvertisement,
    #[serde(default)]
    pub pending_requests: Vec<RemoteLanPairingPendingRequestSummary>,
}

/// The non-HTTPS, zero-configuration LAN bootstrap advertises an application-
/// encrypted endpoint. It is separate from the pinned-TLS LAN Gateway that is
/// returned by the authenticated bootstrap handshake for long-term use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteZeroConfigLanPairingAdvertisement {
    pub advertisement_id: String,
    pub service_instance: String,
    pub display_name: String,
    pub server_id: String,
    pub server_identity_public_key: String,
    pub local_port: u16,
    pub protocol_min: u16,
    pub protocol_max: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteZeroConfigLanPairingHello {
    pub client_peer_id: crate::RelayPeerId,
    pub client_ephemeral_public_key: String,
    pub client_nonce: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteZeroConfigLanPairingHelloAccepted {
    pub schema_version: String,
    pub session_id: crate::RelaySessionId,
    pub room_id: crate::RelayRoomId,
    pub client_peer_id: crate::RelayPeerId,
    pub server_peer_id: crate::RelayPeerId,
    pub server_id: String,
    pub server_identity_public_key: String,
    pub lan_gateway_port: u16,
    pub lan_gateway_tls_certificate: String,
    pub discovery: RemoteLanPairingDiscoverySummary,
}

impl fmt::Debug for RemoteZeroConfigLanPairingHelloAccepted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteZeroConfigLanPairingHelloAccepted")
            .field("schema_version", &self.schema_version)
            .field("session_id", &self.session_id)
            .field("room_id", &self.room_id)
            .field("client_peer_id", &self.client_peer_id)
            .field("server_peer_id", &self.server_peer_id)
            .field("server_id", &self.server_id)
            .field(
                "server_identity_public_key",
                &self.server_identity_public_key,
            )
            .field("lan_gateway_port", &self.lan_gateway_port)
            .field(
                "has_lan_gateway_tls_certificate",
                &!self.lan_gateway_tls_certificate.is_empty(),
            )
            .field("discovery", &self.discovery)
            .finish()
    }
}

/// Bind the pinned LAN Gateway route into the zero-config encrypted session.
/// Length prefixes keep the context unambiguous without exposing any secret.
pub fn remote_zero_config_lan_session_context(
    client_nonce: &str,
    lan_gateway_port: u16,
    lan_gateway_tls_certificate: &str,
) -> String {
    format!(
        "v2:{}:{client_nonce}:{lan_gateway_port}:{}:{lan_gateway_tls_certificate}",
        client_nonce.len(),
        lan_gateway_tls_certificate.len(),
    )
}

/// Derive the six-digit short authentication string shown on both devices.
/// Length-prefixing every field keeps the transcript unambiguous across clients.
pub fn remote_lan_pairing_verification_code(
    window_id: &RequestId,
    request_id: &RequestId,
    server_id: &str,
    server_identity_public_key: &str,
    device_identity_public_key: &str,
    client_nonce: &str,
) -> String {
    let fields = [
        REMOTE_LAN_PAIRING_SCHEMA_VERSION,
        window_id.as_str(),
        request_id.as_str(),
        server_id,
        server_identity_public_key,
        device_identity_public_key,
        client_nonce,
    ];
    let mut transcript = Vec::new();
    for field in fields {
        transcript.extend_from_slice(&(field.len() as u64).to_be_bytes());
        transcript.extend_from_slice(field.as_bytes());
    }
    let digest = Sha256::digest(transcript);
    let value = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{value:06}")
}

pub fn remote_lan_pairing_device_fingerprint(device_identity_public_key: &str) -> String {
    let digest = Sha256::digest(device_identity_public_key.as_bytes());
    digest[..4]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| format!("{:02X}{:02X}", chunk[0], chunk[1]))
        .collect::<Vec<_>>()
        .join("-")
}

impl fmt::Debug for RemotePairingOffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemotePairingOffer")
            .field("summary", &self.summary)
            .field(
                "has_one_time_challenge",
                &!self.one_time_challenge.is_empty(),
            )
            .field(
                "has_pinned_tls_certificate",
                &self.pinned_tls_certificate_der.is_some(),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCreatePairingOfferRequest {
    pub permission_level: RemoteDevicePermissionLevel,
    pub ttl_ms: Option<u32>,
    #[serde(default)]
    pub direct_candidates: Vec<RemotePairingCandidate>,
    pub relay_candidate: Option<RemotePairingCandidate>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCreatePairingOfferResponse {
    pub offer: RemotePairingOffer,
    pub launch_fragment: String,
}

impl fmt::Debug for RemoteCreatePairingOfferResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteCreatePairingOfferResponse")
            .field("offer", &self.offer)
            .field("has_launch_fragment", &!self.launch_fragment.is_empty())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClaimPairingOfferRequest {
    pub offer_id: RequestId,
    pub one_time_challenge: String,
    pub expected_server_id: String,
    pub expected_server_identity_public_key: String,
    pub display_name: String,
    pub device_identity_public_key: String,
    pub claim_nonce: String,
}

impl fmt::Debug for RemoteClaimPairingOfferRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteClaimPairingOfferRequest")
            .field("offer_id", &self.offer_id)
            .field("expected_server_id", &self.expected_server_id)
            .field("display_name", &self.display_name)
            .field(
                "has_device_identity",
                &!self.device_identity_public_key.is_empty(),
            )
            .field("has_claim_nonce", &!self.claim_nonce.is_empty())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClaimPairingOfferResponse {
    pub device: RemoteDeviceDetail,
    pub device_grant_token: String,
    pub session_id: RequestId,
}

impl fmt::Debug for RemoteClaimPairingOfferResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteClaimPairingOfferResponse")
            .field("device", &self.device)
            .field(
                "has_device_grant_token",
                &!self.device_grant_token.is_empty(),
            )
            .field("session_id", &self.session_id)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCancelPairingOfferRequest {
    pub offer_id: RequestId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDeviceOperationKind {
    CreatePairingOffer,
    CancelPairingOffer,
    StartLanPairing,
    StartZeroConfigLanPairing,
    LanPairingStatus,
    DecideLanPairing,
    CancelLanPairing,
    ListDevices,
    PairingPublications,
    PairingOfferStatus,
    RevokeDevice,
    RestoreDevice,
    DeleteDevice,
    RenameDevice,
    RenameRuntime,
    ListAudit,
    ExportDiagnostics,
    BackupCreate,
    BackupInspect,
    BackupRestore,
    GetRemoteConnectivitySnapshot,
    EnableRemoteConnectivityMethod,
    DisableRemoteConnectivityMethod,
    RepairRemoteConnectivityMethod,
    DisableAllRemoteConnectivity,
    SetLocalClientsEnabled,
    ProbeRelayInfo,
    RecordClaimedPairingEntry,
    PhoneRpc,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceCreatePairingOfferRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteCreatePairingOfferRequest,
}

impl fmt::Debug for RemoteDeviceCreatePairingOfferRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceCreatePairingOfferRequest")
            .field("auth", &self.auth)
            .field("permission_level", &self.request.permission_level)
            .field("ttl_ms", &self.request.ttl_ms)
            .field(
                "direct_candidate_count",
                &self.request.direct_candidates.len(),
            )
            .field(
                "has_relay_candidate",
                &self.request.relay_candidate.is_some(),
            )
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceCancelPairingOfferRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteCancelPairingOfferRequest,
}

impl fmt::Debug for RemoteDeviceCancelPairingOfferRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceCancelPairingOfferRequest")
            .field("auth", &self.auth)
            .field("offer_id", &self.request.offer_id)
            .finish()
    }
}

/// Asks the runtime to open a LAN pairing window.
///
/// A window is the discovery half of pairing rather than a second offer shape:
/// the runtime publishes an advertisement over the local network, a phone that
/// finds it asks to pair, and the request only becomes a pairing offer once the
/// operator approves it here. Nothing about the device is trusted before then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStartLanPairingRequest {
    pub permission_level: RemoteDevicePermissionLevel,
    /// Lifetime of the window. Absent means the runtime's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_ms: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceStartLanPairingRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteStartLanPairingRequest,
}

impl fmt::Debug for RemoteDeviceStartLanPairingRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceStartLanPairingRequest")
            .field("auth", &self.auth)
            .field("permission_level", &self.request.permission_level)
            .field("ttl_ms", &self.request.ttl_ms)
            .finish()
    }
}

/// Opens a pairing window that stands on its own.
///
/// The legacy window is advertised over a Direct route the runtime has already
/// published and verified, which is why a runtime without one refuses to open
/// it at all (`remote_lan_direct_unavailable`). This one brings its own
/// temporary listener and encrypted handshake, so a reader whose runtime
/// publishes nothing can still let a phone on the same network in. Same window,
/// same verbs afterwards: the client that opened it reads, decides and cancels
/// it through the LAN operations it already has.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceStartZeroConfigLanPairingRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteStartLanPairingRequest,
}

impl fmt::Debug for RemoteDeviceStartZeroConfigLanPairingRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceStartZeroConfigLanPairingRequest")
            .field("auth", &self.auth)
            .field("permission_level", &self.request.permission_level)
            .field("ttl_ms", &self.request.ttl_ms)
            .finish()
    }
}

/// Reads the window this runtime is advertising.
///
/// The window is a singleton: a runtime advertises one at a time, so there is
/// nothing to address by id beyond the snapshot's own `window_id`, which the
/// caller already holds.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceLanPairingStatusRequest {
    pub auth: RemoteAuthProof,
}

impl fmt::Debug for RemoteDeviceLanPairingStatusRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceLanPairingStatusRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

/// The device a LAN pairing request names, approved or refused.
///
/// A refusal is a decision rather than a cancel: the waiting phone learns that
/// the operator said no, instead of waiting for a window that will never answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLanPairingDecision {
    pub request_id: RequestId,
    pub approve: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceLanPairingDecisionRequest {
    pub auth: RemoteAuthProof,
    pub decision: RemoteLanPairingDecision,
}

impl fmt::Debug for RemoteDeviceLanPairingDecisionRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceLanPairingDecisionRequest")
            .field("auth", &self.auth)
            .field("request_id", &self.decision.request_id)
            .field("approve", &self.decision.approve)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceCancelLanPairingRequest {
    pub auth: RemoteAuthProof,
}

impl fmt::Debug for RemoteDeviceCancelLanPairingRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceCancelLanPairingRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

/// The window this runtime is advertising, if it is advertising one.
///
/// Absence is a state rather than an error: a runtime that has never opened a
/// window and one whose window just expired answer the same way, and a client
/// renders both as "not looking for a device right now".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceLanPairingResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<RemoteLanPairingWindowSnapshot>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceListRequest {
    pub auth: RemoteAuthProof,
}

impl fmt::Debug for RemoteDeviceListRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceListRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceListResponse {
    pub devices: Vec<RemoteDeviceDetail>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connected_device_ids: Vec<DeviceId>,
}

impl fmt::Debug for RemoteDeviceListResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceListResponse")
            .field("device_count", &self.devices.len())
            .field("connected_device_count", &self.connected_device_ids.len())
            .finish()
    }
}

/// Reads the ways this runtime publishes itself for pairing.
///
/// This is deliberately *not* behind `device_pairing`: the read is what tells a
/// client there are no published routes, which is exactly the case where an
/// offer cannot be created and the page has to explain why. An empty answer is
/// the fact, not an error.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevicePairingPublicationsRequest {
    pub auth: RemoteAuthProof,
}

impl fmt::Debug for RemoteDevicePairingPublicationsRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDevicePairingPublicationsRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

/// Reads one pairing offer the runtime minted.
///
/// The code and the link are shown once and never stored, so a client that drew
/// them cannot re-read them: what it re-reads is whether the offer is still
/// live, canceled, or claimed. That is the difference between a panel that says
/// "waiting" until the clock runs out and one that says the device arrived.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingOfferStatusRequest {
    pub offer_id: RequestId,
}

impl fmt::Debug for RemotePairingOfferStatusRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemotePairingOfferStatusRequest")
            .field("offer_id", &self.offer_id)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevicePairingOfferStatusRequest {
    pub auth: RemoteAuthProof,
    pub request: RemotePairingOfferStatusRequest,
}

impl fmt::Debug for RemoteDevicePairingOfferStatusRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDevicePairingOfferStatusRequest")
            .field("auth", &self.auth)
            .field("request", &self.request)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevicePairingPublicationsResponse {
    pub publications: Vec<RemotePairingPublicationSummary>,
}

impl fmt::Debug for RemoteDevicePairingPublicationsResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDevicePairingPublicationsResponse")
            .field("publication_count", &self.publications.len())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRevokeRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteRevokeDeviceRequest,
}

impl fmt::Debug for RemoteDeviceRevokeRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRevokeRequest")
            .field("auth", &self.auth)
            .field("device_id", &self.request.device_id)
            .field("has_reason", &self.request.reason.is_some())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRenameRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteRenameDeviceRequest,
}

impl fmt::Debug for RemoteDeviceRenameRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRenameRequest")
            .field("auth", &self.auth)
            .field("device_id", &self.request.device_id)
            .field("has_display_name", &!self.request.display_name.is_empty())
            .finish()
    }
}

/// Returns a revoked device to service.
///
/// Revoking is reversible by design — a revoked record keeps the grant it
/// holds, so the client reconnects without pairing again — and that promise is
/// only worth anything if the other side can ask for it. The local owner could
/// already; this is what lets a paired client do the same.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRestoreRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteRestoreDeviceRequest,
}

impl fmt::Debug for RemoteDeviceRestoreRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRestoreRequest")
            .field("auth", &self.auth)
            .field("device_id", &self.request.device_id)
            .field("has_reason", &self.request.reason.is_some())
            .finish()
    }
}

/// Forgets a paired device, revoking its grant first when it still holds one.
///
/// Deleting is not revoking: the row goes away rather than turning inactive, so
/// the audit history keeps the device id it recorded while the trust store stops
/// knowing the device. The runtime disconnects it as part of the same call.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteDeleteDeviceRequest,
}

impl fmt::Debug for RemoteDeviceDeleteRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceDeleteRequest")
            .field("auth", &self.auth)
            .field("device_id", &self.request.device_id)
            .field("has_reason", &self.request.reason.is_some())
            .finish()
    }
}

/// Renames the runtime itself.
///
/// The runtime is the authority for its own name, so this is how a client makes
/// a rename visible to every other client instead of only to itself.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRenameRuntimeRequest {
    pub auth: RemoteAuthProof,
    pub request: RemoteRenameRuntimeRequest,
}

impl fmt::Debug for RemoteDeviceRenameRuntimeRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRenameRuntimeRequest")
            .field("auth", &self.auth)
            .field("has_display_name", &!self.request.display_name.is_empty())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRuntimeRenameResponse {
    pub display_name: String,
}

impl fmt::Debug for RemoteRuntimeRenameResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteRuntimeRenameResponse")
            .field("has_display_name", &!self.display_name.is_empty())
            .finish()
    }
}

/// The runtime renamed itself. Every subscribed client applies it, so one
/// rename reaches every client of that runtime.
///
/// `deny_unknown_fields` keeps the two identity-change payloads distinguishable
/// on the shared device channel: a device rename carries an extra id and must
/// not decode as a runtime rename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRuntimeRenamed {
    pub display_name: String,
}

/// A paired device was renamed by the runtime operator. The device itself is
/// the only client that acts on it, and only when the id is its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteDeviceRenamed {
    pub device_id: DeviceId,
    pub display_name: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteDeviceRequest {
    CreatePairingOffer(RemoteDeviceCreatePairingOfferRequest),
    CancelPairingOffer(RemoteDeviceCancelPairingOfferRequest),
    /// Opens a LAN pairing window, which is how a phone that can see this
    /// machine on its own network asks to pair without a camera.
    StartLanPairing(RemoteDeviceStartLanPairingRequest),
    /// Opens a LAN pairing window that needs no published route.
    StartZeroConfigLanPairing(RemoteDeviceStartZeroConfigLanPairingRequest),
    LanPairingStatus(RemoteDeviceLanPairingStatusRequest),
    DecideLanPairing(RemoteDeviceLanPairingDecisionRequest),
    CancelLanPairing(RemoteDeviceCancelLanPairingRequest),
    ListDevices(RemoteDeviceListRequest),
    /// Reads the published pairing routes without creating anything.
    PairingPublications(RemoteDevicePairingPublicationsRequest),
    /// Reads whether an offer this client minted is still live.
    PairingOfferStatus(RemoteDevicePairingOfferStatusRequest),
    RevokeDevice(RemoteDeviceRevokeRequest),
    /// Returns a revoked device to service with the grant it already holds.
    RestoreDevice(RemoteDeviceRestoreRequest),
    /// Forgets a paired device and disconnects it.
    DeleteDevice(RemoteDeviceDeleteRequest),
    RenameDevice(RemoteDeviceRenameRequest),
    RenameRuntime(RemoteDeviceRenameRuntimeRequest),
    ListAudit(RemoteDeviceAuditListRequest),
    ExportDiagnostics(RemoteDeviceDiagnosticsExportRequest),
    BackupCreate(RemoteDeviceBackupCreateRequest),
    BackupInspect(RemoteDeviceBackupInspectRequest),
    BackupRestore(RemoteDeviceBackupRestoreRequest),
    GetRemoteConnectivitySnapshot(RemoteDeviceConnectivitySnapshotRequest),
    EnableRemoteConnectivityMethod(RemoteDeviceEnableConnectivityMethodRequest),
    DisableRemoteConnectivityMethod(RemoteDeviceDisableConnectivityMethodRequest),
    RepairRemoteConnectivityMethod(RemoteDeviceRepairConnectivityMethodRequest),
    DisableAllRemoteConnectivity(RemoteDeviceDisableAllConnectivityRequest),
    SetLocalClientsEnabled(RemoteDeviceSetLocalClientsEnabledRequest),
    ProbeRelayInfo(RemoteDeviceProbeRelayInfoRequest),
    RecordClaimedPairingEntry(RemoteDeviceRecordClaimedPairingEntryRequest),
    PhoneRpc(crate::phone::RemotePhoneRpcRequest),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceConnectivitySnapshotRequest {
    pub auth: RemoteAuthProof,
}

impl fmt::Debug for RemoteDeviceConnectivitySnapshotRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceConnectivitySnapshotRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceConnectivitySnapshotResponse {
    pub snapshot: crate::RemoteConnectivitySnapshot,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceEnableConnectivityMethodRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::RemoteConnectivityEnableRequest,
}

impl fmt::Debug for RemoteDeviceEnableConnectivityMethodRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceEnableConnectivityMethodRequest")
            .field("auth", &self.auth)
            .field("method", &self.request.method)
            .field("has_origin", &self.request.origin.is_some())
            .field("https_port", &self.request.https_port)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceDisableConnectivityMethodRequest {
    pub auth: RemoteAuthProof,
    pub method: crate::RemoteConnectivityMethod,
}

impl fmt::Debug for RemoteDeviceDisableConnectivityMethodRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceDisableConnectivityMethodRequest")
            .field("auth", &self.auth)
            .field("method", &self.method)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRepairConnectivityMethodRequest {
    pub auth: RemoteAuthProof,
    pub method: crate::RemoteConnectivityMethod,
}

impl fmt::Debug for RemoteDeviceRepairConnectivityMethodRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRepairConnectivityMethodRequest")
            .field("auth", &self.auth)
            .field("method", &self.method)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceDisableAllConnectivityRequest {
    pub auth: RemoteAuthProof,
}

impl fmt::Debug for RemoteDeviceDisableAllConnectivityRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceDisableAllConnectivityRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceSetLocalClientsEnabledRequest {
    pub auth: RemoteAuthProof,
    pub enabled: bool,
}

impl fmt::Debug for RemoteDeviceSetLocalClientsEnabledRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceSetLocalClientsEnabledRequest")
            .field("auth", &self.auth)
            .field("enabled", &self.enabled)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceProbeRelayInfoRequest {
    pub auth: RemoteAuthProof,
    pub origin: String,
}

impl fmt::Debug for RemoteDeviceProbeRelayInfoRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceProbeRelayInfoRequest")
            .field("auth", &self.auth)
            .field("has_origin", &!self.origin.is_empty())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceProbeRelayInfoResponse {
    pub info: crate::RelayPublicationInfo,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceRecordClaimedPairingEntryRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::RemoteConnectivityClaimedEntryRequest,
}

impl fmt::Debug for RemoteDeviceRecordClaimedPairingEntryRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRecordClaimedPairingEntryRequest")
            .field("auth", &self.auth)
            .field("offer_id", &self.request.offer_id)
            .field("method", &self.request.method)
            .finish()
    }
}

/// Reads the trust-service audit trail for paired devices.
///
/// The Management Center shows an audit count next to the device list, and the
/// records live in the authority's trust store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceAuditListRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::remote::RemoteAuditListRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceAuditListResponse {
    pub records: Vec<crate::remote::RemoteAuditRecord>,
}

/// Recovery operations run on the authority: the diagnostic bundle and the
/// database backup both live next to the runtime data, so the client sends
/// intent and reads back the path the authority used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceDiagnosticsExportRequest {
    pub auth: RemoteAuthProof,
    pub payload: crate::DiagnosticExportPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceDiagnosticsExportResponse {
    pub outcome: crate::DiagnosticExportOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceBackupCreateRequest {
    pub auth: RemoteAuthProof,
    pub payload: crate::BackupCreatePayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceBackupCreateResponse {
    pub outcome: crate::BackupCreateOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceBackupInspectRequest {
    pub auth: RemoteAuthProof,
    pub payload: crate::BackupInspectPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceBackupInspectResponse {
    pub outcome: crate::BackupInspectOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceBackupRestoreRequest {
    pub auth: RemoteAuthProof,
    pub payload: crate::BackupRestorePayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceBackupRestoreResponse {
    pub outcome: crate::BackupRestoreOutcome,
}

impl RemoteDeviceRequest {
    /// Whether the request only reads, so cancelling it part-way leaves
    /// nothing behind. The Remote gateway cancels only these when an RPC
    /// times out or its connection closes; every other request runs to
    /// completion. The match is exhaustive so a new request has to be
    /// classified here. When unsure, a request is not read-only: finishing it
    /// costs a worker, cutting it short could apply half a change.
    pub const fn is_read_only(&self) -> bool {
        match self {
            Self::LanPairingStatus(_)
            | Self::ListDevices(_)
            | Self::PairingPublications(_)
            | Self::PairingOfferStatus(_)
            | Self::ListAudit(_)
            | Self::BackupInspect(_)
            | Self::GetRemoteConnectivitySnapshot(_) => true,
            Self::PhoneRpc(request) => request.action.is_read_only(),
            Self::CreatePairingOffer(_)
            | Self::CancelPairingOffer(_)
            | Self::StartLanPairing(_)
            | Self::StartZeroConfigLanPairing(_)
            | Self::DecideLanPairing(_)
            | Self::CancelLanPairing(_)
            | Self::RevokeDevice(_)
            | Self::RestoreDevice(_)
            | Self::DeleteDevice(_)
            | Self::RenameDevice(_)
            | Self::RenameRuntime(_)
            | Self::ExportDiagnostics(_)
            | Self::BackupCreate(_)
            | Self::BackupRestore(_)
            | Self::EnableRemoteConnectivityMethod(_)
            | Self::DisableRemoteConnectivityMethod(_)
            | Self::RepairRemoteConnectivityMethod(_)
            | Self::DisableAllRemoteConnectivity(_)
            | Self::SetLocalClientsEnabled(_)
            | Self::ProbeRelayInfo(_)
            | Self::RecordClaimedPairingEntry(_) => false,
        }
    }

    pub const fn operation_kind(&self) -> RemoteDeviceOperationKind {
        match self {
            Self::CreatePairingOffer(_) => RemoteDeviceOperationKind::CreatePairingOffer,
            Self::CancelPairingOffer(_) => RemoteDeviceOperationKind::CancelPairingOffer,
            Self::StartLanPairing(_) => RemoteDeviceOperationKind::StartLanPairing,
            Self::StartZeroConfigLanPairing(_) => {
                RemoteDeviceOperationKind::StartZeroConfigLanPairing
            }
            Self::LanPairingStatus(_) => RemoteDeviceOperationKind::LanPairingStatus,
            Self::DecideLanPairing(_) => RemoteDeviceOperationKind::DecideLanPairing,
            Self::CancelLanPairing(_) => RemoteDeviceOperationKind::CancelLanPairing,
            Self::ListDevices(_) => RemoteDeviceOperationKind::ListDevices,
            Self::PairingPublications(_) => RemoteDeviceOperationKind::PairingPublications,
            Self::PairingOfferStatus(_) => RemoteDeviceOperationKind::PairingOfferStatus,
            Self::RevokeDevice(_) => RemoteDeviceOperationKind::RevokeDevice,
            Self::RestoreDevice(_) => RemoteDeviceOperationKind::RestoreDevice,
            Self::DeleteDevice(_) => RemoteDeviceOperationKind::DeleteDevice,
            Self::RenameDevice(_) => RemoteDeviceOperationKind::RenameDevice,
            Self::RenameRuntime(_) => RemoteDeviceOperationKind::RenameRuntime,
            Self::ListAudit(_) => RemoteDeviceOperationKind::ListAudit,
            Self::ExportDiagnostics(_) => RemoteDeviceOperationKind::ExportDiagnostics,
            Self::BackupCreate(_) => RemoteDeviceOperationKind::BackupCreate,
            Self::BackupInspect(_) => RemoteDeviceOperationKind::BackupInspect,
            Self::BackupRestore(_) => RemoteDeviceOperationKind::BackupRestore,
            Self::GetRemoteConnectivitySnapshot(_) => {
                RemoteDeviceOperationKind::GetRemoteConnectivitySnapshot
            }
            Self::EnableRemoteConnectivityMethod(_) => {
                RemoteDeviceOperationKind::EnableRemoteConnectivityMethod
            }
            Self::DisableRemoteConnectivityMethod(_) => {
                RemoteDeviceOperationKind::DisableRemoteConnectivityMethod
            }
            Self::RepairRemoteConnectivityMethod(_) => {
                RemoteDeviceOperationKind::RepairRemoteConnectivityMethod
            }
            Self::DisableAllRemoteConnectivity(_) => {
                RemoteDeviceOperationKind::DisableAllRemoteConnectivity
            }
            Self::SetLocalClientsEnabled(_) => RemoteDeviceOperationKind::SetLocalClientsEnabled,
            Self::ProbeRelayInfo(_) => RemoteDeviceOperationKind::ProbeRelayInfo,
            Self::RecordClaimedPairingEntry(_) => {
                RemoteDeviceOperationKind::RecordClaimedPairingEntry
            }
            Self::PhoneRpc(_) => RemoteDeviceOperationKind::PhoneRpc,
        }
    }
}

impl fmt::Debug for RemoteDeviceRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDeviceRequest")
            .field("operation", &self.operation_kind())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWsTicketRequest {
    pub auth: crate::RemoteAuthProof,
}

impl fmt::Debug for RemoteWsTicketRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteWsTicketRequest")
            .field("auth", &self.auth)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWsTicketResponse {
    pub ticket: String,
    pub subprotocol: String,
    pub proof_challenge: String,
    pub expires_at_ms: i64,
}

impl fmt::Debug for RemoteWsTicketResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteWsTicketResponse")
            .field("has_ticket", &!self.ticket.is_empty())
            .field("subprotocol_prefix", &"vibex-ticket")
            .field("has_proof_challenge", &!self.proof_challenge.is_empty())
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

pub fn remote_permissions_for_level(
    permission_level: RemoteDevicePermissionLevel,
) -> Vec<RemoteActionClass> {
    if permission_level == RemoteDevicePermissionLevel::PeerBotOnly {
        return vec![RemoteActionClass::PeerBotCollaborate];
    }
    let mut permissions = vec![
        RemoteActionClass::ReadProject,
        RemoteActionClass::ReadAgentSession,
        RemoteActionClass::ReadProviderSettings,
    ];
    if matches!(
        permission_level,
        RemoteDevicePermissionLevel::ApproveOnly | RemoteDevicePermissionLevel::FullControl
    ) {
        permissions.push(RemoteActionClass::ResolvePermission);
        // Elicitation responses are the same approval gesture as permission
        // prompts. The enforcing policy (`permission_allows`) already grants
        // them to ApproveOnly, so the advertised list must match or clients
        // hide the form the server would accept.
        permissions.push(RemoteActionClass::ResolveElicitation);
    }
    if permission_level == RemoteDevicePermissionLevel::FullControl {
        // Keep the baseline `Client` permission list limited to the original
        // Remote v2 action classes so older clients that strictly deserialize
        // `RemotePairingOfferSummary.granted_permissions` and
        // `RemoteServerInfoV2.device_permissions` stay wire-compatible.
        // Runtime authorization uses `remote_device_action_allowed`, and
        // capability-aware handshakes advertise peer-federation actions via
        // `remote_permissions_for_handshake`.
        permissions.extend([
            RemoteActionClass::MutateAgentSession,
            RemoteActionClass::MutateAgentAuthentication,
            RemoteActionClass::MutateFile,
            RemoteActionClass::MutateGit,
            RemoteActionClass::MutateTerminal,
            RemoteActionClass::MutateProviderSettings,
            RemoteActionClass::ReadDeviceManagement,
            RemoteActionClass::MutateDeviceManagement,
        ]);
    }
    permissions
}

/// Returns whether a device with `(role, permission_level)` is permitted to
/// invoke `action`.
///
/// - `Client`: follows `permission_level` (`PeerBotOnly` grants only
///   `PeerBotCollaborate`; `FullControl` grants all actions).
/// - `PeerInstance`:
///   - `PeerBotOnly`: strictly scoped to `PeerBotCollaborate` only (colleague
///     Bot link; zero project, file, session, or approval reads/mutations).
///   - `ReadOnly` / `ApproveOnly` / `FullControl`: scoped to same-owner peer
///     orchestration (`ReadProject`, `ReadAgentSession`, optional approvals,
///     worker delegation) plus `PeerBotCollaborate`. Never grants provider
///     settings, device management, agent auth, or direct file/git/terminal
///     mutations.
/// - `ComputeWorker` and `Unknown`: hold no business actions at any level.
pub fn remote_device_action_allowed(
    role: RemoteDeviceRole,
    permission_level: RemoteDevicePermissionLevel,
    action: RemoteActionClass,
) -> bool {
    match role {
        RemoteDeviceRole::Client => match permission_level {
            RemoteDevicePermissionLevel::PeerBotOnly => {
                matches!(action, RemoteActionClass::PeerBotCollaborate)
            }
            RemoteDevicePermissionLevel::ReadOnly => matches!(
                action,
                RemoteActionClass::ReadProject
                    | RemoteActionClass::ReadAgentSession
                    | RemoteActionClass::ReadProviderSettings
            ),
            RemoteDevicePermissionLevel::ApproveOnly => matches!(
                action,
                RemoteActionClass::ReadProject
                    | RemoteActionClass::ReadAgentSession
                    | RemoteActionClass::ResolvePermission
                    | RemoteActionClass::ResolveElicitation
                    | RemoteActionClass::ReadProviderSettings
            ),
            RemoteDevicePermissionLevel::FullControl => true,
        },
        RemoteDeviceRole::PeerInstance => match permission_level {
            RemoteDevicePermissionLevel::PeerBotOnly => {
                matches!(action, RemoteActionClass::PeerBotCollaborate)
            }
            RemoteDevicePermissionLevel::ReadOnly => matches!(
                action,
                RemoteActionClass::ReadProject
                    | RemoteActionClass::ReadAgentSession
                    | RemoteActionClass::PeerBotCollaborate
            ),
            RemoteDevicePermissionLevel::ApproveOnly => matches!(
                action,
                RemoteActionClass::ReadProject
                    | RemoteActionClass::ReadAgentSession
                    | RemoteActionClass::ResolvePermission
                    | RemoteActionClass::ResolveElicitation
                    | RemoteActionClass::PeerBotCollaborate
            ),
            RemoteDevicePermissionLevel::FullControl => matches!(
                action,
                RemoteActionClass::ReadProject
                    | RemoteActionClass::ReadAgentSession
                    | RemoteActionClass::ResolvePermission
                    | RemoteActionClass::ResolveElicitation
                    | RemoteActionClass::MutateAgentSession
                    | RemoteActionClass::PeerBotCollaborate
                    | RemoteActionClass::PeerDelegation
            ),
        },
        RemoteDeviceRole::ComputeWorker | RemoteDeviceRole::Unknown => false,
    }
}

/// The action classes a device holds, given both its permission level and its
/// role. A compute worker holds none at any level, and a `PeerInstance` holds
/// only its scoped peer-federation subset (never admin or provider mutations).
pub fn remote_permissions_for_device(
    permission_level: RemoteDevicePermissionLevel,
    role: RemoteDeviceRole,
) -> Vec<RemoteActionClass> {
    match role {
        RemoteDeviceRole::Client => remote_permissions_for_level(permission_level),
        RemoteDeviceRole::PeerInstance => {
            if permission_level == RemoteDevicePermissionLevel::PeerBotOnly {
                return vec![RemoteActionClass::PeerBotCollaborate];
            }
            let mut permissions = vec![
                RemoteActionClass::ReadProject,
                RemoteActionClass::ReadAgentSession,
                RemoteActionClass::PeerBotCollaborate,
            ];
            if matches!(
                permission_level,
                RemoteDevicePermissionLevel::ApproveOnly | RemoteDevicePermissionLevel::FullControl
            ) {
                permissions.push(RemoteActionClass::ResolvePermission);
                permissions.push(RemoteActionClass::ResolveElicitation);
            }
            if permission_level == RemoteDevicePermissionLevel::FullControl {
                permissions.push(RemoteActionClass::MutateAgentSession);
                permissions.push(RemoteActionClass::PeerDelegation);
            }
            permissions
        }
        RemoteDeviceRole::ComputeWorker | RemoteDeviceRole::Unknown => Vec::new(),
    }
}

/// The action classes advertised in [`RemoteServerInfoV2::device_permissions`]
/// for a connecting peer.
///
/// Older `Client` builds strictly deserialize [`RemoteActionClass`] without
/// skipping unknown variants, so `PeerBotCollaborate` and `PeerDelegation` are
/// only appended for `FullControl` clients whose `Hello` advertised
/// [`REMOTE_CAPABILITY_PEER_FEDERATION_V1`]. Runtime enforcement continues to
/// rely on [`remote_device_action_allowed`].
pub fn remote_permissions_for_handshake(
    permission_level: RemoteDevicePermissionLevel,
    role: RemoteDeviceRole,
    client_capabilities: &[String],
) -> Vec<RemoteActionClass> {
    let mut permissions = remote_permissions_for_device(permission_level, role);
    if role == RemoteDeviceRole::Client
        && permission_level == RemoteDevicePermissionLevel::FullControl
        && client_capabilities
            .iter()
            .any(|capability| capability == REMOTE_CAPABILITY_PEER_FEDERATION_V1)
    {
        permissions.push(RemoteActionClass::PeerBotCollaborate);
        permissions.push(RemoteActionClass::PeerDelegation);
    }
    permissions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_ack_round_trips_and_older_peers_see_unknown() {
        let ack = RemoteControlMessageV2::FlowAck(RemoteFlowAckV1 {
            received_counter: 7,
            received_frames: 7,
            received_bytes: 4096,
        });
        let text = serde_json::to_string(&ack).unwrap();
        assert_eq!(
            text,
            r#"{"type":"flow_ack","data":{"receivedCounter":7,"receivedFrames":7,"receivedBytes":4096}}"#
        );
        assert_eq!(
            serde_json::from_str::<RemoteControlMessageV2>(&text).unwrap(),
            ack
        );
        // Only the counter is required on the wire.
        assert_eq!(
            serde_json::from_str::<RemoteControlMessageV2>(
                r#"{"type":"flow_ack","data":{"receivedCounter":3}}"#
            )
            .unwrap(),
            RemoteControlMessageV2::FlowAck(RemoteFlowAckV1 {
                received_counter: 3,
                received_frames: 0,
                received_bytes: 0,
            })
        );
    }

    #[test]
    fn flow_ack_tracker_acks_by_bytes_frames_and_time() {
        let mut tracker = RemoteFlowAckTracker::default();
        assert_eq!(tracker.deadline_ms(), None);
        assert_eq!(tracker.on_frame(1, 1_000, 0), None);
        assert_eq!(tracker.deadline_ms(), Some(REMOTE_FLOW_ACK_EVERY_MS));
        assert_eq!(tracker.due(REMOTE_FLOW_ACK_EVERY_MS - 1), None);
        let timed = tracker.due(REMOTE_FLOW_ACK_EVERY_MS).unwrap();
        assert_eq!(timed.received_counter, 1);
        assert_eq!(tracker.due(10_000), None, "nothing new to acknowledge");

        // Bytes: a frame that crosses 256 KiB is acknowledged at once.
        assert_eq!(tracker.on_frame(2, 200 * 1024, 1_000), None);
        let by_bytes = tracker.on_frame(3, 100 * 1024, 1_001).unwrap();
        assert_eq!(by_bytes.received_counter, 3);
        assert_eq!(by_bytes.received_frames, 3);
        assert_eq!(by_bytes.received_bytes, 1_000 + 300 * 1024);

        // Frames: sixteen small frames are acknowledged together.
        let mut acked = None;
        for counter in 4..4 + REMOTE_FLOW_ACK_EVERY_FRAMES {
            acked = tracker.on_frame(counter, 10, 2_000);
        }
        assert_eq!(
            acked.unwrap().received_counter,
            3 + REMOTE_FLOW_ACK_EVERY_FRAMES
        );
        assert_eq!(tracker.take(), None);
    }

    /// A frame that advances nothing owes no acknowledgement, so a timer
    /// driven by `deadline_ms` / `due` can never be left with a deadline that
    /// has passed and nothing to send (it would spin).
    #[test]
    fn flow_ack_tracker_owes_nothing_for_a_counter_it_already_acknowledged() {
        let mut tracker = RemoteFlowAckTracker::default();
        assert_eq!(
            tracker.on_frame(5, 100, 0).map(|ack| ack.received_counter),
            None
        );
        assert_eq!(
            tracker
                .due(REMOTE_FLOW_ACK_EVERY_MS)
                .map(|ack| ack.received_counter),
            Some(5)
        );
        // A repeated or older counter: counted, but no deadline.
        tracker.observe(5, 100, 1_000);
        tracker.observe(3, 100, 1_000);
        assert_eq!(tracker.deadline_ms(), None);
        assert_eq!(tracker.due(i64::MAX), None);
        // Whatever `take` finds, it leaves nothing owed.
        assert_eq!(tracker.take(), None);
        assert_eq!(tracker.deadline_ms(), None);
        // The next new frame starts the clock again.
        tracker.observe(6, 100, 2_000);
        assert_eq!(
            tracker.deadline_ms(),
            Some(2_000 + REMOTE_FLOW_ACK_EVERY_MS)
        );
        let ack = tracker.due(2_000 + REMOTE_FLOW_ACK_EVERY_MS).unwrap();
        assert_eq!(ack.received_counter, 6);
        assert_eq!(ack.received_frames, 4);
    }

    #[test]
    fn catalogue_and_interactive_rpcs_are_priority() {
        let read = |operation, kind: &str| {
            RemoteRpcRequestV2::new(
                operation,
                Some(serde_json::json!({ "type": kind, "data": {} })),
            )
        };
        assert!(read(RemoteOperationKind::AgentSession, "list_sessions").is_priority());
        assert!(read(RemoteOperationKind::AgentSession, "list_sessions_since").is_priority());
        assert!(read(RemoteOperationKind::AgentSession, "list_runtime_options").is_priority());
        assert!(read(RemoteOperationKind::WorkspaceFile, "list_workspaces").is_priority());
        assert!(
            read(
                RemoteOperationKind::AgentSession,
                "get_sidebar_organization"
            )
            .is_priority()
        );
        assert!(RemoteRpcRequestV2::new(RemoteOperationKind::Info, None).is_priority());
        assert!(!read(RemoteOperationKind::AgentSession, "read_session").is_priority());

        let mut interactive = read(RemoteOperationKind::Git, "status");
        assert!(!interactive.is_priority());
        interactive.timeout_class = RemoteTimeoutClass::Interactive;
        assert!(interactive.is_priority());

        let mut mutation = read(RemoteOperationKind::AgentSession, "list_sessions");
        mutation.mutation = Some(RemoteMutationContract {
            idempotency_key: "key".to_string(),
            expected_revision: None,
            expected_generation: None,
        });
        assert!(!mutation.is_priority());
    }

    #[test]
    fn list_sessions_since_is_a_cancellable_priority_read() {
        let request =
            crate::RemoteAgentRequest::ListSessionsSince(crate::RemoteAgentSessionsSinceRequest {
                auth: crate::RemoteAuthProof {
                    device_id: crate::DeviceId::new(),
                    auth_token: "token".to_string(),
                },
                catalog_epoch: Some(7),
                since_revision: Some(41),
            });
        assert!(request.is_read_only());
        let payload = serde_json::to_value(&request).unwrap();
        assert_eq!(payload["type"], "list_sessions_since");
        assert_eq!(payload["data"]["sinceRevision"], 41);
        assert!(
            RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, Some(payload)).is_priority()
        );
    }

    #[test]
    fn a_sidebar_payload_omits_what_it_does_not_say() {
        let payload = RemoteSidebarEventPayload {
            catalog_epoch: 3,
            revision: 9,
            changed_session_ids: Vec::new(),
            removed_session_ids: Vec::new(),
            overflow: true,
        };
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "catalogEpoch": 3, "revision": 9, "overflow": true })
        );
        assert_eq!(
            serde_json::from_value::<RemoteSidebarEventPayload>(value).unwrap(),
            payload
        );
        let quiet: RemoteSidebarEventPayload =
            serde_json::from_value(serde_json::json!({ "catalogEpoch": 3, "revision": 10 }))
                .unwrap();
        assert!(!quiet.overflow && quiet.changed_session_ids.is_empty());
    }

    fn v2() -> crate::RemoteProtocolVersion {
        crate::RemoteProtocolVersion {
            major: REMOTE_PROTOCOL_V2_MAJOR,
            minor: REMOTE_PROTOCOL_V2_MINOR,
        }
    }

    #[test]
    fn advertise_elicitation_resolution_for_approving_devices() {
        let read_only = remote_permissions_for_level(RemoteDevicePermissionLevel::ReadOnly);
        assert!(!read_only.contains(&RemoteActionClass::ResolveElicitation));
        assert!(!read_only.contains(&RemoteActionClass::ResolvePermission));

        for level in [
            RemoteDevicePermissionLevel::ApproveOnly,
            RemoteDevicePermissionLevel::FullControl,
        ] {
            let permissions = remote_permissions_for_level(level);
            assert!(permissions.contains(&RemoteActionClass::ResolvePermission));
            assert!(
                permissions.contains(&RemoteActionClass::ResolveElicitation),
                "{level:?} must advertise elicitation responses"
            );
        }
    }

    #[test]
    fn version_range_negotiates_highest_common_version() {
        let selected = RemoteProtocolVersionRange {
            min: crate::RemoteProtocolVersion { major: 1, minor: 5 },
            max: crate::RemoteProtocolVersion { major: 2, minor: 4 },
        }
        .negotiate(RemoteProtocolVersionRange {
            min: crate::RemoteProtocolVersion { major: 2, minor: 0 },
            max: crate::RemoteProtocolVersion { major: 3, minor: 0 },
        });

        assert_eq!(
            selected,
            Some(crate::RemoteProtocolVersion { major: 2, minor: 4 })
        );
        assert!(
            RemoteProtocolVersionRange::v2()
                .negotiate(RemoteProtocolVersionRange {
                    min: crate::RemoteProtocolVersion { major: 3, minor: 0 },
                    max: crate::RemoteProtocolVersion { major: 3, minor: 1 },
                })
                .is_none()
        );
    }

    #[test]
    fn hello_and_rpc_shapes_are_stable_golden_json() {
        let device_id = DeviceId::parse("device_phone").unwrap();
        let hello = RemoteJsonMessageV2::Control(RemoteControlMessageV2::Hello(RemoteHello {
            client_id: "phone".to_string(),
            client_type: RemoteClientType::Mobile,
            app_version: "1.2.3".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id,
            device_identity_public_key: "device-static-public".to_string(),
            client_ephemeral_public_key: "client-ephemeral-public".to_string(),
            identity_proof: "identity-proof-secret".to_string(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: vec!["rpc".to_string(), "binary_terminal".to_string()],
            enabled_features: vec!["agent".to_string()],
            last_session_epoch: Some(7),
            cursors: vec![RemoteStreamCursor {
                domain: "agent".to_string(),
                generation: 2,
                cursor: 9,
            }],
        }));
        let encoded = serde_json::to_string(&hello).unwrap();
        assert_eq!(
            encoded,
            r#"{"kind":"control","body":{"type":"hello","data":{"clientId":"phone","clientType":"mobile","appVersion":"1.2.3","protocolRange":{"min":{"major":2,"minor":0},"max":{"major":2,"minor":0}},"deviceId":"device_phone","deviceIdentityPublicKey":"device-static-public","clientEphemeralPublicKey":"client-ephemeral-public","identityProof":"identity-proof-secret","capabilities":["rpc","binary_terminal"],"enabledFeatures":["agent"],"lastSessionEpoch":7,"cursors":[{"domain":"agent","generation":2,"cursor":9}]}}}"#
        );

        let request = RemoteJsonMessageV2::RpcRequest(RemoteRpcRequestV2 {
            request_id: RequestId::parse("request_rpc").unwrap(),
            correlation_id: None,
            operation: "git".to_string(),
            timeout_class: RemoteTimeoutClass::LongRunning,
            mutation: Some(RemoteMutationContract {
                idempotency_key: "commit-1".to_string(),
                expected_revision: Some("rev-4".to_string()),
                expected_generation: Some(3),
            }),
            payload: Some(serde_json::json!({"type": "git_commit"})),
            created_at_ms: 10,
        });
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"kind":"rpc_request","body":{"requestId":"request_rpc","correlationId":null,"operation":"git","timeoutClass":"long_running","mutation":{"idempotencyKey":"commit-1","expectedRevision":"rev-4","expectedGeneration":3},"payload":{"type":"git_commit"},"createdAtMs":10}}"#
        );
    }

    #[test]
    fn unknown_client_control_and_binary_kinds_decode_without_crashing() {
        let client: RemoteClientType = serde_json::from_str(r#""future_client""#).unwrap();
        assert_eq!(client, RemoteClientType::Unknown);

        let control: RemoteControlMessageV2 =
            serde_json::from_str(r#"{"type":"future_control","data":{"x":1}}"#).unwrap();
        assert_eq!(control, RemoteControlMessageV2::Unknown);

        let kind: RemoteBinaryFrameKind = serde_json::from_str(r#""future_binary""#).unwrap();
        assert_eq!(kind, RemoteBinaryFrameKind::Unknown);
    }

    #[test]
    fn unknown_lan_pairing_request_state_decodes_without_crashing() {
        let state: RemoteLanPairingRequestState =
            serde_json::from_str(r#""future_state""#).unwrap();

        assert_eq!(state, RemoteLanPairingRequestState::Unknown);
    }

    #[test]
    fn zero_config_pairing_hello_has_a_stable_strict_wire_shape() {
        let hello = RemoteZeroConfigLanPairingHello {
            client_peer_id: crate::RelayPeerId::parse("relaypeer_mobile").unwrap(),
            client_ephemeral_public_key: "mobile-ephemeral-public".into(),
            client_nonce: "hello-nonce-0123456789".into(),
        };

        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"clientPeerId":"relaypeer_mobile","clientEphemeralPublicKey":"mobile-ephemeral-public","clientNonce":"hello-nonce-0123456789"}"#
        );
        assert!(
            serde_json::from_str::<RemoteZeroConfigLanPairingHello>(
                r#"{"clientPeerId":"relaypeer_mobile","clientEphemeralPublicKey":"key","clientNonce":"nonce","future":true}"#,
            )
            .is_err()
        );
    }

    #[test]
    fn lan_pairing_verification_code_is_stable_and_binds_every_request_field() {
        let window_id = RequestId::parse("request_window").unwrap();
        let request_id = RequestId::parse("request_pairing").unwrap();
        let code = remote_lan_pairing_verification_code(
            &window_id,
            &request_id,
            "server-a",
            "server-public-a",
            "device-public-a",
            "client-nonce-a",
        );

        assert_eq!(code, "170588");
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));

        let changed_inputs = [
            remote_lan_pairing_verification_code(
                &RequestId::parse("request_window_changed").unwrap(),
                &request_id,
                "server-a",
                "server-public-a",
                "device-public-a",
                "client-nonce-a",
            ),
            remote_lan_pairing_verification_code(
                &window_id,
                &RequestId::parse("request_pairing_changed").unwrap(),
                "server-a",
                "server-public-a",
                "device-public-a",
                "client-nonce-a",
            ),
            remote_lan_pairing_verification_code(
                &window_id,
                &request_id,
                "server-a-changed",
                "server-public-a",
                "device-public-a",
                "client-nonce-a",
            ),
            remote_lan_pairing_verification_code(
                &window_id,
                &request_id,
                "server-a",
                "server-public-a-changed",
                "device-public-a",
                "client-nonce-a",
            ),
            remote_lan_pairing_verification_code(
                &window_id,
                &request_id,
                "server-a",
                "server-public-a",
                "device-public-a-changed",
                "client-nonce-a",
            ),
            remote_lan_pairing_verification_code(
                &window_id,
                &request_id,
                "server-a",
                "server-public-a",
                "device-public-a",
                "client-nonce-a-changed",
            ),
        ];

        assert!(changed_inputs.iter().all(|changed| changed != &code));
    }

    #[test]
    fn lan_pairing_request_debug_output_redacts_secret_material() {
        let request = RemoteLanPairingRequest {
            window_id: RequestId::parse("request_window_debug").unwrap(),
            device_identity_public_key: "device-public-debug".to_string(),
            display_name: "Vibex Mobile".to_string(),
            client_nonce: "client-nonce-secret".to_string(),
            request_secret: "request-secret-sentinel".to_string(),
            idempotency_key: "idempotency-secret".to_string(),
        };
        let status = RemoteLanPairingStatusRequest {
            request_id: RequestId::parse("request_lan_status").unwrap(),
            request_secret: "status-request-secret-sentinel".to_string(),
        };

        let request_debug = format!("{request:?}");
        assert!(!request_debug.contains("device-public-debug"));
        assert!(!request_debug.contains("client-nonce-secret"));
        assert!(!request_debug.contains("request-secret-sentinel"));
        assert!(!request_debug.contains("idempotency-secret"));
        assert!(request_debug.contains("has_request_secret: true"));

        let status_debug = format!("{status:?}");
        assert!(!status_debug.contains("status-request-secret-sentinel"));
        assert!(status_debug.contains("has_request_secret: true"));
    }

    #[test]
    fn binary_frame_round_trip_has_stable_prefix_and_redacted_debug() {
        let frame = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: v2(),
                kind: RemoteBinaryFrameKind::TerminalOutput,
                stream_id: "terminal_demo".to_string(),
                request_id: Some(RequestId::parse("request_binary").unwrap()),
                generation: 4,
                sequence: 12,
                offset: 0,
                total_size: None,
                snapshot: false,
                end_of_stream: false,
                checksum_sha256: None,
                payload_length: 0,
            },
            payload: b"secret-terminal-output".to_vec(),
        };
        let encoded = frame.clone().encode().unwrap();
        assert_eq!(&encoded[..4], b"VBX2");
        let decoded = RemoteBinaryFrame::decode(&encoded).unwrap();
        assert_eq!(decoded.payload, b"secret-terminal-output");
        assert_eq!(decoded.header.sequence, 12);
        let debug = format!("{decoded:?}");
        assert!(!debug.contains("secret-terminal-output"));
        assert!(debug.contains("payload_length"));
    }

    #[test]
    fn pairing_and_ticket_debug_output_redacts_secret_material() {
        let offer = RemotePairingOffer {
            summary: RemotePairingOfferSummary {
                format_version: 1,
                protocol_range: RemoteProtocolVersionRange::v2(),
                server_id: "server-test".to_string(),
                server_identity_public_key: "server-public".to_string(),
                offer_id: RequestId::parse("request_offer").unwrap(),
                expires_at_ms: 100,
                direct_candidates: vec![],
                relay_candidate: None,
                permission_level: RemoteDevicePermissionLevel::ReadOnly,
                granted_permissions: remote_permissions_for_level(
                    RemoteDevicePermissionLevel::ReadOnly,
                ),
                canceled: false,
                claimed_device_id: None,
            },
            one_time_challenge: "pairing-challenge-secret".to_string(),
            pinned_tls_certificate_der: None,
        };
        assert!(!format!("{offer:?}").contains("pairing-challenge-secret"));

        let ticket = RemoteWsTicketResponse {
            ticket: "ws-ticket-secret".to_string(),
            subprotocol: "vibex-ticket.ws-ticket-secret".to_string(),
            proof_challenge: "proof-challenge-secret".to_string(),
            expires_at_ms: 200,
        };
        assert!(!format!("{ticket:?}").contains("ws-ticket-secret"));
        assert!(!format!("{ticket:?}").contains("proof-challenge-secret"));

        let hello = RemoteHello {
            client_id: "browser".to_string(),
            client_type: RemoteClientType::Browser,
            app_version: "test".to_string(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            device_id: DeviceId::parse("device_debug").unwrap(),
            device_identity_public_key: "identity-public".to_string(),
            client_ephemeral_public_key: "ephemeral-public".to_string(),
            identity_proof: "identity-proof-secret".to_string(),
            relay_auth: None,
            transport_endpoint: None,
            permission_context_hash: None,
            capabilities: Vec::new(),
            enabled_features: Vec::new(),
            last_session_epoch: None,
            cursors: Vec::new(),
        };
        assert!(!format!("{hello:?}").contains("identity-proof-secret"));
    }

    #[test]
    fn pairing_offer_omits_absent_optional_routes_and_round_trips() {
        let offer = RemotePairingOffer {
            summary: RemotePairingOfferSummary {
                format_version: 1,
                protocol_range: RemoteProtocolVersionRange::v2(),
                server_id: "server-test".to_string(),
                server_identity_public_key: "server-public".to_string(),
                offer_id: RequestId::parse("request_offer_compact").unwrap(),
                expires_at_ms: 100,
                direct_candidates: vec![RemotePairingCandidate {
                    transport: RemotePairingTransport::Tailnet,
                    url: "https://desktop.tailnet.example".to_string(),
                    relay_room_id: None,
                    relay_pc_peer_id: None,
                    relay_pc_public_key: None,
                }],
                relay_candidate: None,
                permission_level: RemoteDevicePermissionLevel::FullControl,
                granted_permissions: remote_permissions_for_level(
                    RemoteDevicePermissionLevel::FullControl,
                ),
                canceled: false,
                claimed_device_id: None,
            },
            one_time_challenge: "pairing-challenge-secret".to_string(),
            pinned_tls_certificate_der: None,
        };

        let encoded = serde_json::to_string(&offer).unwrap();
        for absent in [
            "relayRoomId",
            "relayPcPeerId",
            "relayPcPublicKey",
            "relayCandidate",
            "claimedDeviceId",
        ] {
            assert!(
                !encoded.contains(absent),
                "serialized absent field {absent}"
            );
        }
        assert!(encoded.contains("grantedPermissions"));
        assert!(!encoded.contains(":null"));

        let decoded: RemotePairingOffer = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, offer);
        let candidate = &decoded.summary.direct_candidates[0];
        assert!(candidate.relay_room_id.is_none());
        assert!(candidate.relay_pc_peer_id.is_none());
        assert!(candidate.relay_pc_public_key.is_none());
        assert!(decoded.summary.relay_candidate.is_none());
        assert!(decoded.summary.claimed_device_id.is_none());
    }

    #[test]
    fn device_management_debug_omits_auth_routes_and_revoke_reason() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::parse("device_admin").unwrap(),
            auth_token: "device-auth-token-sentinel".to_string(),
        };
        let create = RemoteDeviceCreatePairingOfferRequest {
            auth: auth.clone(),
            request: RemoteCreatePairingOfferRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
                direct_candidates: vec![RemotePairingCandidate {
                    transport: RemotePairingTransport::Direct,
                    url: "https://private-route.invalid/sentinel".to_string(),
                    relay_room_id: None,
                    relay_pc_peer_id: None,
                    relay_pc_public_key: None,
                }],
                relay_candidate: None,
            },
        };
        let revoke = RemoteDeviceRevokeRequest {
            auth,
            request: RemoteRevokeDeviceRequest {
                device_id: DeviceId::parse("device_target").unwrap(),
                reason: Some("private-revoke-reason-sentinel".to_string()),
            },
        };
        for debug in [
            format!("{create:?}"),
            format!("{:?}", RemoteDeviceRequest::CreatePairingOffer(create)),
            format!("{revoke:?}"),
            format!("{:?}", RemoteDeviceRequest::RevokeDevice(revoke)),
        ] {
            assert!(!debug.contains("device-auth-token-sentinel"));
            assert!(!debug.contains("private-route.invalid"));
            assert!(!debug.contains("private-revoke-reason-sentinel"));
        }
    }

    #[test]
    fn the_trust_store_mutations_round_trip_and_name_their_operation() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::parse("device_admin").unwrap(),
            auth_token: "device-auth-token-sentinel".to_string(),
        };
        let restore = RemoteDeviceRequest::RestoreDevice(RemoteDeviceRestoreRequest {
            auth: auth.clone(),
            request: RemoteRestoreDeviceRequest {
                device_id: DeviceId::parse("device_target").unwrap(),
                reason: Some("private-restore-reason-sentinel".to_string()),
            },
        });
        assert_eq!(
            restore.operation_kind(),
            RemoteDeviceOperationKind::RestoreDevice
        );
        let decoded: RemoteDeviceRequest =
            serde_json::from_value(serde_json::to_value(&restore).expect("encode"))
                .expect("decode");
        assert_eq!(decoded, restore);

        let delete = RemoteDeviceRequest::DeleteDevice(RemoteDeviceDeleteRequest {
            auth,
            request: RemoteDeleteDeviceRequest {
                device_id: DeviceId::parse("device_target").unwrap(),
                reason: Some("private-delete-reason-sentinel".to_string()),
            },
        });
        assert_eq!(
            delete.operation_kind(),
            RemoteDeviceOperationKind::DeleteDevice
        );
        let decoded: RemoteDeviceRequest =
            serde_json::from_value(serde_json::to_value(&delete).expect("encode")).expect("decode");
        assert_eq!(decoded, delete);

        // The proof and the reason are both sensitive: the debug line says they
        // are there without saying what they are.
        for debug in [format!("{restore:?}"), format!("{delete:?}")] {
            assert!(!debug.contains("device-auth-token-sentinel"), "{debug}");
            assert!(
                !debug.contains("private-restore-reason-sentinel"),
                "{debug}"
            );
            assert!(!debug.contains("private-delete-reason-sentinel"), "{debug}");
        }
    }

    #[test]
    fn the_lan_pairing_requests_round_trip_and_name_their_operation() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::parse("device_one").unwrap(),
            auth_token: "device-auth-token-sentinel".to_string(),
        };
        let start = RemoteDeviceRequest::StartLanPairing(RemoteDeviceStartLanPairingRequest {
            auth: auth.clone(),
            request: RemoteStartLanPairingRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(DEFAULT_PAIRING_TTL_MS),
            },
        });
        assert_eq!(
            start.operation_kind(),
            RemoteDeviceOperationKind::StartLanPairing
        );
        let decoded: RemoteDeviceRequest =
            serde_json::from_value(serde_json::to_value(&start).expect("encode")).expect("decode");
        assert_eq!(decoded, start);
        // The proof is a secret: the request's debug line says it is there
        // without saying what it is.
        assert!(!format!("{start:?}").contains("device-auth-token-sentinel"));

        // The window that needs no published route is its own request, because a
        // runtime that cannot open the one above can still open this one.
        let zero_config = RemoteDeviceRequest::StartZeroConfigLanPairing(
            RemoteDeviceStartZeroConfigLanPairingRequest {
                auth: auth.clone(),
                request: RemoteStartLanPairingRequest {
                    permission_level: RemoteDevicePermissionLevel::ReadOnly,
                    ttl_ms: Some(DEFAULT_PAIRING_TTL_MS),
                },
            },
        );
        assert_eq!(
            zero_config.operation_kind(),
            RemoteDeviceOperationKind::StartZeroConfigLanPairing
        );
        let decoded: RemoteDeviceRequest =
            serde_json::from_value(serde_json::to_value(&zero_config).expect("encode"))
                .expect("decode");
        assert_eq!(decoded, zero_config);
        assert!(!format!("{zero_config:?}").contains("device-auth-token-sentinel"));

        // A refusal is a decision the waiting phone can render, so it travels
        // as one rather than as a cancellation.
        let decision =
            RemoteDeviceRequest::DecideLanPairing(RemoteDeviceLanPairingDecisionRequest {
                auth,
                decision: RemoteLanPairingDecision {
                    request_id: RequestId::new(),
                    approve: false,
                },
            });
        assert_eq!(
            decision.operation_kind(),
            RemoteDeviceOperationKind::DecideLanPairing
        );
        let decoded: RemoteDeviceRequest =
            serde_json::from_value(serde_json::to_value(&decision).expect("encode"))
                .expect("decode");
        assert_eq!(decoded, decision);

        // An absent window is a state rather than an error, so it encodes as an
        // answer a client can read without special-casing the empty object.
        let empty =
            serde_json::to_value(RemoteDeviceLanPairingResponse { window: None }).expect("encode");
        assert_eq!(empty, serde_json::json!({}));
        let decoded: RemoteDeviceLanPairingResponse =
            serde_json::from_value(empty).expect("decode");
        assert!(decoded.window.is_none());
    }

    #[test]
    fn pairing_publications_round_trip_and_unknown_states_stay_readable() {
        let request =
            RemoteDeviceRequest::PairingPublications(RemoteDevicePairingPublicationsRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::parse("device_one").unwrap(),
                    auth_token: "device-auth-token-sentinel".to_string(),
                },
            });
        assert_eq!(
            request.operation_kind(),
            RemoteDeviceOperationKind::PairingPublications
        );
        let decoded: RemoteDeviceRequest =
            serde_json::from_value(serde_json::to_value(&request).expect("encode"))
                .expect("decode");
        assert_eq!(decoded, request);
        // The proof is a secret: the debug line says it is there, not what it is.
        assert!(!format!("{request:?}").contains("device-auth-token-sentinel"));

        let response = RemoteDevicePairingPublicationsResponse {
            publications: vec![
                RemotePairingPublicationSummary {
                    method: RemotePairingPublicationMethod::TailscaleServe,
                    desired_enabled: true,
                    state: RemotePairingPublicationState::Online,
                    origin: Some("https://runtime.example.ts.net".to_string()),
                    recovery_action: RemotePairingPublicationRecovery::None,
                    error_code: None,
                },
                RemotePairingPublicationSummary {
                    method: RemotePairingPublicationMethod::Direct,
                    desired_enabled: true,
                    state: RemotePairingPublicationState::ConfirmationNeeded,
                    origin: None,
                    recovery_action: RemotePairingPublicationRecovery::ConfirmPort,
                    error_code: Some("remote_direct_port_confirmation_required".to_string()),
                },
            ],
        };
        let decoded: RemoteDevicePairingPublicationsResponse =
            serde_json::from_value(serde_json::to_value(&response).expect("encode"))
                .expect("decode");
        assert_eq!(decoded, response);

        // A vocabulary a client predates is a state it can still draw, and a
        // field a runtime grows must not break an older client's page: this is
        // a status read, not a validated input.
        let future = serde_json::json!({
            "method": "quantum_tunnel",
            "desiredEnabled": true,
            "state": "pondering",
            "recoveryAction": "consult_oracle",
            "somethingNew": 7,
        });
        let decoded: RemotePairingPublicationSummary =
            serde_json::from_value(future).expect("decode");
        assert_eq!(decoded.method, RemotePairingPublicationMethod::Unknown);
        assert_eq!(decoded.state, RemotePairingPublicationState::Unknown);
        assert_eq!(
            decoded.recovery_action,
            RemotePairingPublicationRecovery::Unknown
        );
        assert!(decoded.origin.is_none());

        // "Up" is one question with one answer, asked in one place.
        assert!(RemotePairingPublicationState::Online.is_reachable());
        assert!(RemotePairingPublicationState::Degraded.is_reachable());
        assert!(!RemotePairingPublicationState::Disabled.is_reachable());
        assert!(!RemotePairingPublicationState::Unknown.is_reachable());
        assert_eq!(RemotePairingPublicationMethod::ALL.len(), 3);
    }

    #[test]
    fn display_names_are_trimmed_bounded_and_free_of_control_characters() {
        assert_eq!(
            normalize_remote_display_name("  dev  "),
            Some("dev".to_string())
        );
        assert_eq!(normalize_remote_display_name("   "), None);
        assert_eq!(normalize_remote_display_name("dev\nbox"), None);
        assert_eq!(
            normalize_remote_display_name(&"x".repeat(REMOTE_DISPLAY_NAME_MAX_CHARS)),
            Some("x".repeat(REMOTE_DISPLAY_NAME_MAX_CHARS))
        );
        assert_eq!(
            normalize_remote_display_name(&"x".repeat(REMOTE_DISPLAY_NAME_MAX_CHARS + 1)),
            None
        );
    }

    #[test]
    fn official_relay_origin_matches_the_stored_spellings_of_one_origin() {
        assert!(is_official_relay_origin(REMOTE_OFFICIAL_RELAY_ORIGIN));
        assert!(is_official_relay_origin(&format!(
            "{REMOTE_OFFICIAL_RELAY_ORIGIN}/"
        )));
        assert!(is_official_relay_origin(&format!(
            "  {}  ",
            REMOTE_OFFICIAL_RELAY_ORIGIN.to_uppercase()
        )));
        assert!(!is_official_relay_origin("https://relay.example.com"));
        assert!(!is_official_relay_origin(""));
        assert!(
            !is_official_relay_origin("https://relay.vibex-ai.dev.evil.example"),
            "a suffix that merely starts with the official host is a different origin"
        );
        assert!(
            !is_official_relay_origin("https://relay.peatboy.com.evil.example"),
            "a suffix that merely starts with a legacy official host is a different origin"
        );
        for legacy in REMOTE_LEGACY_OFFICIAL_RELAY_ORIGINS {
            assert!(is_official_relay_origin(legacy));
            assert!(is_official_relay_origin(&format!("{legacy}/")));
            assert!(is_official_relay_origin(&format!(
                "  {}  ",
                legacy.to_uppercase()
            )));
            assert_eq!(
                canonicalize_official_relay_origin(legacy),
                Some(REMOTE_OFFICIAL_RELAY_ORIGIN)
            );
            let mut migrated = (*legacy).to_string();
            assert!(migrate_official_relay_origin(&mut migrated));
            assert_eq!(migrated, REMOTE_OFFICIAL_RELAY_ORIGIN);
            assert!(!migrate_official_relay_origin(&mut migrated));
        }
        let mut custom = "https://relay.example.com".to_string();
        assert!(!migrate_official_relay_origin(&mut custom));
        assert_eq!(custom, "https://relay.example.com");
    }

    #[test]
    fn server_info_without_published_names_still_decodes() {
        // A runtime that predates the fields sends neither key; the client
        // falls back to its route authority instead of failing the handshake.
        let encoded = serde_json::json!({
            "serverId": "server-a",
            "serverIdentityPublicKey": "server-public-a",
            "desktopVersion": "0.1.1",
            "protocolRange": { "min": { "major": 2, "minor": 0 }, "max": { "major": 2, "minor": 0 } },
            "selectedProtocol": { "major": 2, "minor": 0 },
            "serverEphemeralPublicKey": "ephemeral-a",
            "sessionKeyConfirmation": "confirmation-a",
            "sessionEpoch": 3,
            "connectionId": "request_connection_a",
            "serverTimeMs": 7
        });
        let info: RemoteServerInfoV2 = serde_json::from_value(encoded).unwrap();
        assert!(info.server_display_name.is_empty());
        assert!(info.device_display_name.is_empty());
        assert_eq!(info.server_kind, RemoteServerKind::Unknown);
    }

    #[test]
    fn identity_change_payloads_do_not_decode_as_each_other() {
        let runtime = RemoteRuntimeRenamed {
            display_name: "dev".to_string(),
        };
        let device = RemoteDeviceRenamed {
            device_id: DeviceId::parse("device_phone").unwrap(),
            display_name: "Pixel".to_string(),
        };
        // Both ride the device channel, so the runtime payload has to reject
        // the device payload's extra id rather than decode it as its own.
        assert!(
            serde_json::from_value::<RemoteRuntimeRenamed>(serde_json::to_value(&device).unwrap())
                .is_err()
        );
        assert_eq!(
            serde_json::from_value::<RemoteRuntimeRenamed>(serde_json::to_value(&runtime).unwrap())
                .unwrap(),
            runtime
        );
        assert_eq!(
            serde_json::from_value::<RemoteDeviceRenamed>(serde_json::to_value(&device).unwrap())
                .unwrap(),
            device
        );
    }

    #[test]
    fn device_rename_requests_round_trip_and_report_their_kind() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::parse("device_admin").unwrap(),
            auth_token: "device-auth-token".to_string(),
        };
        let rename_device = RemoteDeviceRequest::RenameDevice(RemoteDeviceRenameRequest {
            auth: auth.clone(),
            request: RemoteRenameDeviceRequest {
                device_id: DeviceId::parse("device_phone").unwrap(),
                display_name: "Pixel".to_string(),
            },
        });
        let rename_runtime = RemoteDeviceRequest::RenameRuntime(RemoteDeviceRenameRuntimeRequest {
            auth,
            request: RemoteRenameRuntimeRequest {
                display_name: "dev".to_string(),
            },
        });
        assert_eq!(
            rename_device.operation_kind(),
            RemoteDeviceOperationKind::RenameDevice
        );
        assert_eq!(
            rename_runtime.operation_kind(),
            RemoteDeviceOperationKind::RenameRuntime
        );
        for request in [rename_device, rename_runtime] {
            let encoded = serde_json::to_value(&request).unwrap();
            assert_eq!(
                serde_json::from_value::<RemoteDeviceRequest>(encoded).unwrap(),
                request
            );
        }
    }

    #[test]
    fn device_rpc_and_phone_screen_frame_round_trip() {
        let req = RemoteDeviceRpcRequestV2::new(
            "device.phone.observe",
            Some(serde_json::json!({ "includeScreenshot": true })),
            12_000,
            Some(VibexSessionId::parse("session_phone_test").unwrap()),
        );
        let req_msg = RemoteJsonMessageV2::DeviceRpcRequest(req.clone());
        let encoded_req = serde_json::to_string(&req_msg).unwrap();
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&encoded_req).unwrap(),
            req_msg
        );

        let resp = RemoteDeviceRpcResponseV2::success(
            req.request_id.clone(),
            Some(serde_json::json!({ "snapshotId": 42 })),
            true,
        );
        let resp_msg = RemoteJsonMessageV2::DeviceRpcResponse(resp);
        let encoded_resp = serde_json::to_string(&resp_msg).unwrap();
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&encoded_resp).unwrap(),
            resp_msg
        );

        let event = RemoteDeviceEventV2::new(
            "phone.control_state_changed",
            Some(serde_json::json!({ "controlState": "user_stopped" })),
        );
        let event_msg = RemoteJsonMessageV2::DeviceEvent(event);
        let encoded_event = serde_json::to_string(&event_msg).unwrap();
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&encoded_event).unwrap(),
            event_msg
        );

        let frame = RemoteBinaryFrame {
            header: RemoteBinaryFrameHeader {
                protocol_version: crate::RemoteProtocolVersion {
                    major: REMOTE_PROTOCOL_V2_MAJOR,
                    minor: REMOTE_PROTOCOL_V2_MINOR,
                },
                kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                stream_id: "phone_vscreen".to_string(),
                request_id: Some(req.request_id),
                generation: 1,
                sequence: 1,
                offset: 0,
                total_size: Some(4),
                snapshot: true,
                end_of_stream: true,
                checksum_sha256: None,
                payload_length: 4,
            },
            payload: vec![0xff, 0xd8, 0xff, 0xd9],
        };
        let bytes = frame.encode().unwrap();
        let decoded = RemoteBinaryFrame::decode(&bytes).unwrap();
        assert_eq!(decoded.header.kind, RemoteBinaryFrameKind::PhoneScreenFrame);
        assert_eq!(decoded.payload, vec![0xff, 0xd8, 0xff, 0xd9]);
    }

    #[test]
    fn compute_worker_client_type_and_device_role_round_trip_and_stay_unknown_safe() {
        assert_eq!(
            serde_json::to_string(&RemoteClientType::ComputeWorker).unwrap(),
            r#""compute_worker""#
        );
        assert_eq!(
            serde_json::from_str::<RemoteClientType>(r#""compute_worker""#).unwrap(),
            RemoteClientType::ComputeWorker
        );
        assert_eq!(
            serde_json::to_string(&RemoteDeviceRole::ComputeWorker).unwrap(),
            r#""compute_worker""#
        );
        assert_eq!(RemoteDeviceRole::default(), RemoteDeviceRole::Client);
        // A role a newer runtime invents decodes as `Unknown`, which grants
        // nothing, instead of failing the whole record.
        let future: RemoteDeviceRole = serde_json::from_str(r#""gpu_worker""#).unwrap();
        assert_eq!(future, RemoteDeviceRole::Unknown);
        assert!(!future.grants_business_actions());
        assert!(!future.accepts_client_type(RemoteClientType::Native));
    }

    /// A build that predates `compute_worker` decodes the hello of a newer
    /// worker without failing the handshake: an enum shaped like this one
    /// before the variant existed maps it to `Unknown`.
    #[test]
    fn older_client_type_vocabulary_decodes_a_compute_worker_hello_as_unknown() {
        #[derive(Debug, PartialEq, Eq)]
        enum LegacyClientType {
            DesktopWeb,
            Mobile,
            Browser,
            Native,
            Unknown,
        }
        impl_unknown_safe_enum!(
            LegacyClientType,
            "desktop_web" => LegacyClientType::DesktopWeb,
            "mobile" => LegacyClientType::Mobile,
            "browser" => LegacyClientType::Browser,
            "native" => LegacyClientType::Native,
            "unknown" => LegacyClientType::Unknown,
        );
        let encoded = serde_json::to_string(&RemoteClientType::ComputeWorker).unwrap();
        assert_eq!(
            serde_json::from_str::<LegacyClientType>(&encoded).unwrap(),
            LegacyClientType::Unknown
        );
        for (current, legacy) in [
            (RemoteClientType::DesktopWeb, LegacyClientType::DesktopWeb),
            (RemoteClientType::Mobile, LegacyClientType::Mobile),
            (RemoteClientType::Browser, LegacyClientType::Browser),
            (RemoteClientType::Native, LegacyClientType::Native),
        ] {
            let encoded = serde_json::to_string(&current).unwrap();
            assert_eq!(
                serde_json::from_str::<LegacyClientType>(&encoded).unwrap(),
                legacy
            );
        }
    }

    #[test]
    fn device_role_binds_hello_client_types_both_ways() {
        for client_type in [
            RemoteClientType::DesktopWeb,
            RemoteClientType::Mobile,
            RemoteClientType::Browser,
            RemoteClientType::Native,
            RemoteClientType::Unknown,
        ] {
            assert!(RemoteDeviceRole::Client.accepts_client_type(client_type));
            assert!(!RemoteDeviceRole::ComputeWorker.accepts_client_type(client_type));
        }
        assert!(!RemoteDeviceRole::Client.accepts_client_type(RemoteClientType::ComputeWorker));
        assert!(
            RemoteDeviceRole::ComputeWorker.accepts_client_type(RemoteClientType::ComputeWorker)
        );
    }

    #[test]
    fn compute_worker_role_holds_no_action_class_at_any_level() {
        for level in [
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteDevicePermissionLevel::ApproveOnly,
            RemoteDevicePermissionLevel::FullControl,
        ] {
            assert!(
                remote_permissions_for_device(level, RemoteDeviceRole::ComputeWorker).is_empty()
            );
            assert!(remote_permissions_for_device(level, RemoteDeviceRole::Unknown).is_empty());
            assert_eq!(
                remote_permissions_for_device(level, RemoteDeviceRole::Client),
                remote_permissions_for_level(level)
            );
        }
    }

    #[test]
    fn compute_capabilities_are_honoured_only_for_compute_workers() {
        let advertised = vec![
            "rpc".to_string(),
            REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
            "compute_exec.container.v1".to_string(),
            REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string(),
        ];
        assert_eq!(
            remote_device_capabilities_for_role(RemoteDeviceRole::Client, advertised.clone()),
            vec![
                "rpc".to_string(),
                REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string()
            ]
        );
        assert!(
            remote_device_capabilities_for_role(RemoteDeviceRole::Unknown, advertised.clone())
                .is_empty()
        );
        // A worker keeps only its compute capabilities: it cannot pass itself
        // off as a phone.
        let mut worker_advertised = advertised.clone();
        worker_advertised.extend([
            REMOTE_CAPABILITY_ANDROID_VSCREEN_STREAM_V1.to_string(),
            REMOTE_CAPABILITY_ANDROID_VSCREEN_OCR_V1.to_string(),
            REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1.to_string(),
        ]);
        assert_eq!(
            remote_device_capabilities_for_role(RemoteDeviceRole::ComputeWorker, worker_advertised),
            vec![
                REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
                "compute_exec.container.v1".to_string(),
            ]
        );
    }

    #[test]
    fn device_rpc_namespaces_route_to_one_role() {
        assert_eq!(
            remote_device_rpc_target_role(REMOTE_DEVICE_RPC_EXEC_STATUS),
            RemoteDeviceRole::ComputeWorker
        );
        assert_eq!(
            remote_device_rpc_target_role("device.exec.submit"),
            RemoteDeviceRole::ComputeWorker
        );
        for method in ["device.phone.observe", "device.other", "device.execute"] {
            assert_eq!(
                remote_device_rpc_target_role(method),
                RemoteDeviceRole::Client,
                "{method}"
            );
        }
    }

    /// Job methods reach only a worker that says it runs jobs, so a Phase 1
    /// worker (status only) is never sent one; status and unknown future
    /// exec methods need only the base capability. A client advertising the
    /// jobs capability has it stripped like every compute capability.
    #[test]
    fn job_methods_need_the_jobs_capability() {
        for method in crate::ComputeExecMethod::ALL {
            let requirement = remote_device_rpc_capability_requirement(method.name()).unwrap();
            assert!(requirement.required, "{}", method.name());
            assert_eq!(
                requirement.capability,
                if method == crate::ComputeExecMethod::Status {
                    REMOTE_CAPABILITY_COMPUTE_EXEC_V1
                } else {
                    REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1
                },
                "{}",
                method.name()
            );
        }
        assert_eq!(
            remote_device_rpc_capability_requirement("device.exec.lease_open")
                .unwrap()
                .capability,
            REMOTE_CAPABILITY_COMPUTE_EXEC_V1
        );
        assert!(
            remote_device_capabilities_for_role(
                RemoteDeviceRole::Client,
                vec![REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1.to_string()]
            )
            .is_empty()
        );
    }

    #[test]
    fn device_rpc_namespaces_name_their_capability() {
        assert_eq!(
            remote_device_rpc_capability_requirement(REMOTE_DEVICE_RPC_EXEC_STATUS),
            Some(RemoteDeviceRpcCapabilityRequirement {
                capability: REMOTE_CAPABILITY_COMPUTE_EXEC_V1,
                required: true,
            })
        );
        assert_eq!(
            remote_device_rpc_capability_requirement("device.phone.observe"),
            Some(RemoteDeviceRpcCapabilityRequirement {
                capability: REMOTE_CAPABILITY_ANDROID_VSCREEN_V1,
                required: false,
            })
        );
        assert_eq!(
            remote_device_rpc_capability_requirement("device.other"),
            None
        );
        assert_eq!(
            remote_device_rpc_capability_requirement("device.execute"),
            None
        );
    }

    #[test]
    fn peer_instance_role_scopes_permissions_capabilities_and_client_type() {
        assert!(RemoteDeviceRole::PeerInstance.accepts_client_type(RemoteClientType::PeerRuntime));
        assert!(!RemoteDeviceRole::PeerInstance.accepts_client_type(RemoteClientType::Native));
        assert!(!RemoteDeviceRole::Client.accepts_client_type(RemoteClientType::PeerRuntime));
        assert!(
            !RemoteDeviceRole::ComputeWorker.accepts_client_type(RemoteClientType::PeerRuntime)
        );

        let full_peer_perms = remote_permissions_for_device(
            RemoteDevicePermissionLevel::FullControl,
            RemoteDeviceRole::PeerInstance,
        );
        assert!(full_peer_perms.contains(&RemoteActionClass::PeerBotCollaborate));
        assert!(full_peer_perms.contains(&RemoteActionClass::PeerDelegation));
        assert!(full_peer_perms.contains(&RemoteActionClass::MutateAgentSession));
        assert!(!full_peer_perms.contains(&RemoteActionClass::MutateDeviceManagement));
        assert!(!full_peer_perms.contains(&RemoteActionClass::MutateProviderSettings));
        assert!(!full_peer_perms.contains(&RemoteActionClass::MutateAgentAuthentication));

        assert!(remote_device_action_allowed(
            RemoteDeviceRole::PeerInstance,
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteActionClass::PeerBotCollaborate
        ));
        assert!(!remote_device_action_allowed(
            RemoteDeviceRole::PeerInstance,
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteActionClass::PeerDelegation
        ));
        assert!(!remote_device_action_allowed(
            RemoteDeviceRole::PeerInstance,
            RemoteDevicePermissionLevel::FullControl,
            RemoteActionClass::MutateDeviceManagement
        ));

        // Colleague PeerBotOnly: strictly PeerBotCollaborate only — zero
        // project, session, file, approval, or admin permissions.
        let colleague_perms = remote_permissions_for_device(
            RemoteDevicePermissionLevel::PeerBotOnly,
            RemoteDeviceRole::PeerInstance,
        );
        assert_eq!(colleague_perms, vec![RemoteActionClass::PeerBotCollaborate]);
        assert!(remote_device_action_allowed(
            RemoteDeviceRole::PeerInstance,
            RemoteDevicePermissionLevel::PeerBotOnly,
            RemoteActionClass::PeerBotCollaborate
        ));
        for forbidden in [
            RemoteActionClass::ReadProject,
            RemoteActionClass::ReadAgentSession,
            RemoteActionClass::ReadProviderSettings,
            RemoteActionClass::ResolvePermission,
            RemoteActionClass::ResolveElicitation,
            RemoteActionClass::MutateAgentSession,
            RemoteActionClass::MutateFile,
            RemoteActionClass::MutateGit,
            RemoteActionClass::MutateTerminal,
            RemoteActionClass::PeerDelegation,
            RemoteActionClass::ReadDeviceManagement,
            RemoteActionClass::MutateDeviceManagement,
        ] {
            assert!(
                !remote_device_action_allowed(
                    RemoteDeviceRole::PeerInstance,
                    RemoteDevicePermissionLevel::PeerBotOnly,
                    forbidden
                ),
                "PeerBotOnly must deny {forbidden:?}"
            );
            assert!(
                !remote_device_action_allowed(
                    RemoteDeviceRole::Client,
                    RemoteDevicePermissionLevel::PeerBotOnly,
                    forbidden
                ),
                "Client PeerBotOnly must deny {forbidden:?}"
            );
        }

        let peer_caps = remote_device_capabilities_for_role(
            RemoteDeviceRole::PeerInstance,
            vec![
                REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string(),
                REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string(),
                REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
                REMOTE_CAPABILITY_ANDROID_VSCREEN_V1.to_string(),
                REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1.to_string(),
            ],
        );
        assert_eq!(
            peer_caps,
            vec![
                REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string(),
                REMOTE_CAPABILITY_BOT_EVENTS_V1.to_string(),
            ]
        );
    }

    #[test]
    fn event_batches_and_answer_chunks_have_their_own_frame_kinds() {
        let event = |sequence| RemoteEventV2 {
            event_id: EventId::new(),
            channel: "agent_session".to_string(),
            generation: 1,
            sequence,
            correlation_id: None,
            payload: Some(serde_json::json!({ "text": "delta" })),
            emitted_at_ms: 0,
        };
        let batch = RemoteJsonMessageV2::EventBatch(RemoteEventBatchV2 {
            events: vec![event(1), event(2)],
        });
        let text = serde_json::to_string(&batch).unwrap();
        assert!(text.starts_with(r#"{"kind":"event_batch","body":{"events":["#));
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&text).unwrap(),
            batch
        );
        // The Direct writer builds `event` frames by hand; this is the shape.
        let single = serde_json::to_string(&RemoteJsonMessageV2::Event(event(3))).unwrap();
        assert!(single.starts_with(r#"{"kind":"event","body":{"#));

        let request_id = RequestId::new();
        let chunk = RemoteJsonMessageV2::RpcResponseChunk(RemoteRpcResponseChunkV2 {
            request_id,
            index: 0,
            count: 2,
            total_bytes: 10,
            data: "{\"kind\":".to_string(),
        });
        let text = serde_json::to_string(&chunk).unwrap();
        assert!(text.starts_with(r#"{"kind":"rpc_response_chunk","body":{"#));
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(&text).unwrap(),
            chunk
        );
        // A kind this build does not know stays `Unknown`, as these two are
        // for a client before them (which is never sent one).
        assert_eq!(
            serde_json::from_str::<RemoteJsonMessageV2>(r#"{"kind":"later_kind","body":{}}"#)
                .unwrap(),
            RemoteJsonMessageV2::Unknown
        );
    }

    #[test]
    fn answers_split_into_bounded_chunks_on_character_boundaries() {
        let request_id = RequestId::new();
        let text = format!("{{\"text\":\"{}\"}}", "é✓x".repeat(1000));
        let chunks = split_rpc_response_chunks(&request_id, &text, 100).unwrap();
        assert!(chunks.len() > 60);
        let mut joined = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            assert_eq!(chunk.index as usize, index);
            assert_eq!(chunk.count as usize, chunks.len());
            assert_eq!(chunk.total_bytes as usize, text.len());
            assert_eq!(chunk.request_id, request_id);
            assert!(!chunk.data.is_empty() && chunk.data.len() <= 100);
            joined.push_str(&chunk.data);
        }
        assert_eq!(joined, text);
        assert_eq!(
            split_rpc_response_chunks(&request_id, &text, text.len())
                .unwrap()
                .len(),
            1
        );
        assert!(split_rpc_response_chunks(&request_id, "", 100).is_none());
        assert!(split_rpc_response_chunks(&request_id, "abc", 3).is_none());
        assert_eq!(
            REMOTE_CHUNKED_RESPONSE_MAX_CHUNKS as usize * REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES,
            REMOTE_CHUNKED_RESPONSE_MAX_BYTES
        );
    }

    /// A request may leave its proof out only where the server fills it in
    /// from the connection; whether it may then be compressed is decided
    /// while the proof is still there.
    #[test]
    fn request_proofs_come_out_and_go_back_in() {
        let proof = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "device-token".to_string(),
        };
        let list = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::GetSidebarOrganization(
                    crate::RemoteSidebarOrganizationRequest {
                        auth: proof.clone(),
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(list.is_read_only());
        assert!(list.compressible_without_auth());

        let mut stripped = list.clone();
        assert!(stripped.strip_auth());
        assert!(!stripped.strip_auth(), "nothing left to strip");
        let wire = serde_json::to_string(&stripped).unwrap();
        assert!(!wire.contains("device-token") && !wire.contains("\"auth\""));
        // Without its proof the typed request does not decode, so nothing
        // classifies it until the server fills the connection's back in.
        assert!(!stripped.is_read_only());
        stripped.fill_auth(&proof);
        assert_eq!(stripped, list);
        assert!(stripped.is_read_only());
        // The server's proof replaces whatever a client sent.
        let other = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "other".to_string(),
        };
        let mut replaced = list.clone();
        replaced.fill_auth(&other);
        assert_eq!(
            replaced.payload.as_ref().unwrap()["data"]["auth"]["authToken"],
            "other"
        );
        // A payload without a typed body is left alone.
        let mut untyped = RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None);
        untyped.fill_auth(&proof);
        assert!(untyped.payload.is_none());

        // Device management and mutations stay uncompressed.
        let devices = RemoteRpcRequestV2::new(
            RemoteOperationKind::DeviceManagement,
            Some(
                serde_json::to_value(RemoteDeviceRequest::ListDevices(
                    crate::RemoteDeviceListRequest {
                        auth: proof.clone(),
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(devices.is_read_only());
        assert!(!devices.compressible_without_auth());
        let delete = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::DeleteSession(
                    crate::RemoteAgentSessionActionRequest {
                        auth: proof.clone(),
                        session_id: VibexSessionId::new(),
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(!delete.compressible_without_auth());

        // Read-only Bot and Forge queries qualify for aggregation and deflate;
        // mutating, LLM-invoking, archive-export, and peer-instance queries do not.
        let bot_statuses = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::BotRpc(
                    crate::RemoteBotRpcRequest {
                        auth: proof.clone(),
                        request: crate::RemoteBotAction::ListBotStatuses,
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(bot_statuses.is_read_only());
        assert!(bot_statuses.compressible_without_auth());

        let bot_peers = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::BotRpc(
                    crate::RemoteBotRpcRequest {
                        auth: proof.clone(),
                        request: crate::RemoteBotAction::ListPeerInstances,
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(!bot_peers.is_read_only());
        assert!(!bot_peers.compressible_without_auth());

        let bot_delete = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::BotRpc(
                    crate::RemoteBotRpcRequest {
                        auth: proof.clone(),
                        request: crate::RemoteBotAction::DeleteBotRoom {
                            room_id: "room_1".to_string(),
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(!bot_delete.is_read_only());
        assert!(!bot_delete.compressible_without_auth());

        let forge_list = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::ForgeRpc(
                    crate::RemoteForgeRpcRequest {
                        auth: proof.clone(),
                        request: crate::RemoteForgeAction::ListPendingCleanupOffers,
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(forge_list.is_read_only());
        assert!(forge_list.compressible_without_auth());

        let forge_mutate = RemoteRpcRequestV2::new(
            RemoteOperationKind::AgentSession,
            Some(
                serde_json::to_value(crate::RemoteAgentRequest::ForgeRpc(
                    crate::RemoteForgeRpcRequest {
                        auth: proof,
                        request: crate::RemoteForgeAction::DismissSessionLink {
                            link_id: "link_1".to_string(),
                        },
                    },
                ))
                .unwrap(),
            ),
        );
        assert!(!forge_mutate.is_read_only());
        assert!(!forge_mutate.compressible_without_auth());
    }

    #[test]
    fn handshake_permissions_gate_peer_actions_on_peer_federation_capability() {
        let legacy_client = remote_permissions_for_handshake(
            RemoteDevicePermissionLevel::FullControl,
            RemoteDeviceRole::Client,
            &["rpc".to_string(), "server_events".to_string()],
        );
        assert!(legacy_client.contains(&RemoteActionClass::MutateDeviceManagement));
        assert!(!legacy_client.contains(&RemoteActionClass::PeerBotCollaborate));
        assert!(!legacy_client.contains(&RemoteActionClass::PeerDelegation));
        assert_eq!(
            legacy_client,
            remote_permissions_for_level(RemoteDevicePermissionLevel::FullControl)
        );

        let modern_client = remote_permissions_for_handshake(
            RemoteDevicePermissionLevel::FullControl,
            RemoteDeviceRole::Client,
            &[REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string()],
        );
        assert!(modern_client.contains(&RemoteActionClass::PeerBotCollaborate));
        assert!(modern_client.contains(&RemoteActionClass::PeerDelegation));

        let read_only_modern_client = remote_permissions_for_handshake(
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteDeviceRole::Client,
            &[REMOTE_CAPABILITY_PEER_FEDERATION_V1.to_string()],
        );
        assert!(!read_only_modern_client.contains(&RemoteActionClass::PeerBotCollaborate));
        assert!(!read_only_modern_client.contains(&RemoteActionClass::PeerDelegation));

        let peer_instance = remote_permissions_for_handshake(
            RemoteDevicePermissionLevel::FullControl,
            RemoteDeviceRole::PeerInstance,
            &[],
        );
        assert!(peer_instance.contains(&RemoteActionClass::PeerBotCollaborate));
        assert!(peer_instance.contains(&RemoteActionClass::PeerDelegation));

        assert!(remote_device_action_allowed(
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::FullControl,
            RemoteActionClass::PeerBotCollaborate,
        ));
        assert!(remote_device_action_allowed(
            RemoteDeviceRole::Client,
            RemoteDevicePermissionLevel::FullControl,
            RemoteActionClass::PeerDelegation,
        ));
    }

    #[test]
    fn server_info_and_pairing_offer_ignore_unknown_action_classes() {
        let connection_id = RequestId::new();
        let offer_id = RequestId::new();
        let info: RemoteServerInfoV2 = serde_json::from_value(serde_json::json!({
            "serverId": "srv_1",
            "serverIdentityPublicKey": "pub_1",
            "desktopVersion": "0.1.17",
            "protocolRange": { "min": { "major": 2, "minor": 0 }, "max": { "major": 2, "minor": 0 } },
            "selectedProtocol": { "major": 2, "minor": 0 },
            "serverEphemeralPublicKey": "eph_1",
            "sessionKeyConfirmation": "mac_1",
            "devicePermissions": [
                "read_project",
                "future_permission_v99",
                "mutate_git",
                "another_new_action"
            ],
            "sessionEpoch": 1,
            "connectionId": connection_id,
            "serverTimeMs": 1234
        }))
        .unwrap();
        assert_eq!(
            info.device_permissions,
            vec![RemoteActionClass::ReadProject, RemoteActionClass::MutateGit]
        );

        let offer: RemotePairingOfferSummary = serde_json::from_value(serde_json::json!({
            "formatVersion": 1,
            "protocolRange": { "min": { "major": 2, "minor": 0 }, "max": { "major": 2, "minor": 0 } },
            "serverId": "srv_1",
            "serverIdentityPublicKey": "pub_1",
            "offerId": offer_id,
            "expiresAtMs": 9999,
            "permissionLevel": "full_control",
            "grantedPermissions": [
                "read_agent_session",
                "future_pairing_action"
            ],
            "canceled": false
        }))
        .unwrap();
        assert_eq!(
            offer.granted_permissions,
            vec![RemoteActionClass::ReadAgentSession]
        );

        assert!(
            serde_json::from_value::<RemoteServerInfoV2>(serde_json::json!({
                "serverId": "srv_1",
                "serverIdentityPublicKey": "pub_1",
                "desktopVersion": "0.1.17",
                "protocolRange": { "min": { "major": 2, "minor": 0 }, "max": { "major": 2, "minor": 0 } },
                "selectedProtocol": { "major": 2, "minor": 0 },
                "serverEphemeralPublicKey": "eph_1",
                "sessionKeyConfirmation": "mac_1",
                "devicePermissions": [123],
                "sessionEpoch": 1,
                "connectionId": RequestId::new(),
                "serverTimeMs": 1234
            }))
            .is_err(),
            "non-string elements must still be rejected as malformed"
        );
    }

    #[test]
    fn remote_connectivity_requests_preserve_breach_safety_and_legacy_device_list_compat() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "conn-auth-secret-token".to_string(),
        };

        let read_req = RemoteDeviceRequest::GetRemoteConnectivitySnapshot(
            RemoteDeviceConnectivitySnapshotRequest { auth: auth.clone() },
        );
        assert!(read_req.is_read_only());

        let non_read_only = [
            RemoteDeviceRequest::EnableRemoteConnectivityMethod(
                RemoteDeviceEnableConnectivityMethodRequest {
                    auth: auth.clone(),
                    request: crate::RemoteConnectivityEnableRequest {
                        method: crate::RemoteConnectivityMethod::Direct,
                        origin: Some("https://secret-host.example".to_string()),
                        https_port: None,
                    },
                },
            ),
            RemoteDeviceRequest::DisableRemoteConnectivityMethod(
                RemoteDeviceDisableConnectivityMethodRequest {
                    auth: auth.clone(),
                    method: crate::RemoteConnectivityMethod::SelfHostedRelay,
                },
            ),
            RemoteDeviceRequest::RepairRemoteConnectivityMethod(
                RemoteDeviceRepairConnectivityMethodRequest {
                    auth: auth.clone(),
                    method: crate::RemoteConnectivityMethod::TailscaleServe,
                },
            ),
            RemoteDeviceRequest::DisableAllRemoteConnectivity(
                RemoteDeviceDisableAllConnectivityRequest { auth: auth.clone() },
            ),
            RemoteDeviceRequest::SetLocalClientsEnabled(
                RemoteDeviceSetLocalClientsEnabledRequest {
                    auth: auth.clone(),
                    enabled: false,
                },
            ),
            RemoteDeviceRequest::ProbeRelayInfo(RemoteDeviceProbeRelayInfoRequest {
                auth: auth.clone(),
                origin: "https://relay-probe.example".to_string(),
            }),
            RemoteDeviceRequest::RecordClaimedPairingEntry(
                RemoteDeviceRecordClaimedPairingEntryRequest {
                    auth,
                    request: crate::RemoteConnectivityClaimedEntryRequest {
                        offer_id: RequestId::new(),
                        method: crate::RemoteConnectivityMethod::SelfHostedRelay,
                    },
                },
            ),
        ];
        for req in non_read_only {
            assert!(!req.is_read_only());
            let debug_repr = format!("{req:?}");
            assert!(!debug_repr.contains("conn-auth-secret-token"));
            assert!(!debug_repr.contains("secret-host.example"));
            assert!(!debug_repr.contains("relay-probe.example"));
        }

        let legacy: RemoteDeviceListResponse =
            serde_json::from_value(serde_json::json!({ "devices": [] })).unwrap();
        assert!(legacy.devices.is_empty());
        assert!(legacy.connected_device_ids.is_empty());
    }
}
