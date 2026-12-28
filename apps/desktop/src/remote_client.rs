//! Desktop remote-client mode: connect the workbench UI to an authoritative
//! runtime (a headless `vibex-server` on a cloud host, or another desktop)
//! over Remote v2 instead of driving the local `DesktopRuntime`.
//!
//! The mode reuses the exact client stack the phone uses —
//! `claim_pairing_code_with_identity`, `RemoteCredentialRecord`,
//! `AutoRemoteTransport`, and `WebRemoteBackend` — so a paired desktop and a
//! paired phone hold equivalent grants and speak identical wire contracts.
//! Credentials persist under the desktop home with restrictive permissions.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use vibex_backend::{BackendError, BackendResult};
use vibex_core::RemoteClientType;
use vibex_remote_client::{
    AutoRemoteTransport, AutoRemoteTransportConfig, ClientDeviceIdentity, DirectCandidate,
    RelayClientConfig, RemoteClientConfig, RemoteCredentialRecord, WebRemoteBackend,
};

pub const DESKTOP_CREDENTIAL_SCHEMA_VERSION: &str = "vibex-native-desktop-credentials.v1";
const DESKTOP_CREDENTIALS_FILE: &str = "remote-client-credentials.json";
pub const DESKTOP_RUNTIMES_SCHEMA_VERSION: &str = "vibex-native-desktop-runtimes.v2";
const DESKTOP_RUNTIMES_FILE: &str = "remote-runtimes.json";
/// Maximum byte size accepted when loading persisted desktop credential or
/// runtime registry files (2 MiB).
const MAX_REMOTE_REGISTRY_BYTES: u64 = 2 * 1024 * 1024;
static REMOTE_PRIVATE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
/// The embedded runtime's synthetic id. It is never a real server id, so a
/// paired server can never collide with it.
pub const LOCAL_RUNTIME_ID: &str = "local";
pub const DESKTOP_CLIENT_ID: &str = "vibex-desktop";

/// One paired remote runtime. The record pins the server identity so a
/// credential saved for one runtime is never replayed against another.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopRemoteCredential {
    pub schema_version: String,
    pub record: RemoteCredentialRecord,
    pub identity_private_key: String,
    pub expected_server_id: String,
    #[serde(default)]
    pub allow_insecure_local_dev: bool,
    #[serde(default)]
    pub display_name: Option<String>,
    /// What the runtime called itself when it was paired. Absent from a
    /// version 1 record, which reads back as `Unknown`.
    #[serde(default)]
    pub server_kind: vibex_core::RemoteServerKind,
    /// Base64url DER of the certificate to trust for this server, set when the
    /// runtime serves its own self-signed certificate. The value came from the
    /// operator's pairing link, never from the server itself.
    #[serde(default)]
    pub pinned_tls_certificate_der: Option<String>,
    /// The host's self-hosted Relay route, learned from a pairing offer.
    ///
    /// Absent from every credential that was not paired through an offer that
    /// advertised a Relay candidate, and never written when absent, so a
    /// registry without Relay runtimes reads back unchanged in older builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<DesktopRemoteRelay>,
}

/// A paired runtime's Relay route: the pinned room, the host's Relay peer and
/// its end-to-end key, plus the peer id this desktop presents in that room.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopRemoteRelay {
    pub url: String,
    pub room_id: vibex_core::RelayRoomId,
    pub local_peer_id: vibex_core::RelayPeerId,
    pub pc_peer_id: vibex_core::RelayPeerId,
    pub pc_public_key: String,
}

impl std::fmt::Debug for DesktopRemoteRelay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DesktopRemoteRelay")
            .field("official", &vibex_core::is_official_relay_origin(&self.url))
            .field("has_pc_public_key", &!self.pc_public_key.is_empty())
            .finish()
    }
}

impl DesktopRemoteRelay {
    /// The Relay route an offer advertised, or `None` when it carried no
    /// complete Relay candidate.
    fn from_offer(offer: &vibex_core::RemotePairingOffer) -> Option<Self> {
        let candidate = offer.summary.relay_candidate.as_ref()?;
        if candidate.transport != vibex_core::RemotePairingTransport::SelfHostedRelay {
            return None;
        }
        Some(Self {
            url: vibex_core::canonicalize_official_relay_origin(&candidate.url)
                .unwrap_or(&candidate.url)
                .to_string(),
            room_id: candidate.relay_room_id.clone()?,
            local_peer_id: vibex_core::RelayPeerId::new(),
            pc_peer_id: candidate.relay_pc_peer_id.clone()?,
            pc_public_key: candidate
                .relay_pc_public_key
                .clone()
                .filter(|key| !key.trim().is_empty())?,
        })
    }
}

impl std::fmt::Debug for DesktopRemoteCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DesktopRemoteCredential")
            .field("schema_version", &self.schema_version)
            .field("has_auth_token", &!self.record.auth.auth_token.is_empty())
            .field(
                "has_device_identity_public_key",
                &!self.record.device_identity_public_key.is_empty(),
            )
            .field(
                "has_server_identity_public_key",
                &self.record.server_identity_public_key.is_some(),
            )
            .field(
                "has_expected_server_id",
                &!self.expected_server_id.is_empty(),
            )
            .field(
                "has_pinned_tls_certificate",
                &self.pinned_tls_certificate_der.is_some(),
            )
            .field("relay", &self.relay)
            .finish()
    }
}

impl DesktopRemoteCredential {
    fn from_parts(
        bundle: vibex_remote_client::PairingCodeClientBundle,
        allow_insecure_local_dev: bool,
        pinned_tls_certificate_der: Option<String>,
    ) -> BackendResult<Self> {
        let credential = Self {
            schema_version: DESKTOP_CREDENTIAL_SCHEMA_VERSION.to_string(),
            record: bundle.credential,
            identity_private_key: bundle.identity.private_key_base64(),
            expected_server_id: bundle.server_id,
            allow_insecure_local_dev,
            // The name the runtime published during the claim, so a freshly
            // paired runtime is listed by its own name before the first
            // handshake confirms it.
            display_name: vibex_core::normalize_remote_display_name(&bundle.server_display_name),
            server_kind: bundle.server_kind,
            pinned_tls_certificate_der,
            relay: None,
        };
        credential.validate()?;
        Ok(credential)
    }

    pub fn validate(&self) -> BackendResult<()> {
        if self.schema_version != DESKTOP_CREDENTIAL_SCHEMA_VERSION
            || self.expected_server_id.trim().is_empty()
            || self.identity_private_key.trim().is_empty()
            || self.record.auth.auth_token.trim().is_empty()
            || self.record.device_identity_public_key.trim().is_empty()
            || self.record.server_identity_public_key.is_none()
        {
            return Err(BackendError::failed(
                "desktop_remote_credentials_invalid",
                "desktop remote credentials failed identity or version validation",
            ));
        }
        let identity = ClientDeviceIdentity::from_private_key_base64(
            self.record.auth.device_id.clone(),
            &self.identity_private_key,
        )?;
        if identity.public_key_base64() != self.record.device_identity_public_key {
            return Err(BackendError::permission(
                "remote_client_identity_mismatch",
                "stored client identity does not match the remote device grant",
            ));
        }
        self.transport_config()?;
        Ok(())
    }

    /// Rewrites any retired built-in official Relay origin stored in this
    /// credential to [`vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN`]. Returns
    /// `true` when any field changed.
    pub fn migrate_official_relay_origin(&mut self) -> bool {
        let mut changed = vibex_core::migrate_official_relay_origin(&mut self.record.server_url);
        if let Some(relay) = self.relay.as_mut() {
            changed |= vibex_core::migrate_official_relay_origin(&mut relay.url);
        }
        changed
    }

    /// True when the runtime is reachable only through its Relay: the saved
    /// server URL is the Relay origin itself, not an address of the host.
    pub fn is_relay_only(&self) -> bool {
        self.relay
            .as_ref()
            .is_some_and(|relay| relay.url == self.record.server_url)
    }

    /// True when the runtime has a direct loopback endpoint (such as an SSH
    /// or WSL tunnel) rather than being reachable only via Relay.
    pub fn is_loopback_direct(&self) -> bool {
        !self.is_relay_only() && is_loopback_server_url(&self.record.server_url)
    }

    /// The address a reader is shown for this runtime, or `None` when the
    /// only address is the built-in Relay. That origin is the same for every
    /// user, so it identifies nothing and must not read as the peer's host.
    pub fn address_label(&self) -> Option<&str> {
        let address = self.record.server_url.as_str();
        (!vibex_core::is_official_relay_origin(address)).then_some(address)
    }

    /// Builds the transport configuration the same way the phone does: the
    /// saved server URL is the single direct candidate. The development-only
    /// loopback exception is set before validation so a debug client can pair
    /// with a plain-HTTP `vibex-server serve` instance.
    pub fn client_config(&self) -> BackendResult<RemoteClientConfig> {
        let identity = ClientDeviceIdentity::from_private_key_base64(
            self.record.auth.device_id.clone(),
            &self.identity_private_key,
        )?;
        if identity.device_id() != &self.record.auth.device_id
            || identity.public_key_base64() != self.record.device_identity_public_key
        {
            return Err(BackendError::permission(
                "remote_client_identity_mismatch",
                "stored client identity does not match the remote device grant",
            ));
        }
        let mut config =
            RemoteClientConfig::new(self.record.server_url.clone(), self.record.auth.clone())
                .with_device_identity(identity);
        config.expected_server_id = Some(self.expected_server_id.clone());
        config.expected_server_identity_public_key = self.record.server_identity_public_key.clone();
        config.client_id = DESKTOP_CLIENT_ID.to_string();
        config.client_type = RemoteClientType::DesktopWeb;
        config.allow_insecure_local_dev = self.allow_insecure_local_dev && cfg!(debug_assertions);
        config.pinned_tls_certificate_der = self.pinned_tls_certificate_der.clone();
        config.validate()?;
        Ok(config)
    }

    /// The routes the transport may use. A relay-only runtime has no Direct
    /// candidate: its saved URL is the Relay origin, which is not a Remote v2
    /// endpoint. A runtime paired over Direct or Tailnet keeps that address
    /// first and its Relay, when the offer advertised one, as the fallback.
    pub fn transport_config(&self) -> BackendResult<AutoRemoteTransportConfig> {
        let config = self.client_config()?;
        let direct_candidates = if self.is_relay_only() {
            Vec::new()
        } else {
            vec![DirectCandidate {
                url: self.record.server_url.clone(),
                label: "remote-runtime".to_string(),
                priority: 0,
                tls_certificate_der: self.pinned_tls_certificate_der.clone(),
            }]
        };
        let relay = self
            .relay
            .as_ref()
            .map(|relay| {
                if relay.pc_public_key.trim().is_empty() {
                    return Err(BackendError::failed(
                        "desktop_remote_relay_invalid",
                        "the saved Relay route has no host key",
                    ));
                }
                let mut relay_config = config.clone();
                relay_config.base_url = relay.url.clone();
                // The pinned certificate belongs to the host's direct LAN/SSH
                // listener, never to the Relay origin.
                relay_config.pinned_tls_certificate_der = None;
                relay_config.validate()?;
                Ok(RelayClientConfig {
                    relay_url: relay.url.clone(),
                    room_id: relay.room_id.clone(),
                    local_peer_id: relay.local_peer_id.clone(),
                    pc_peer_id: relay.pc_peer_id.clone(),
                    pc_public_key: Some(relay.pc_public_key.clone()),
                    remote: relay_config,
                })
            })
            .transpose()?;
        Ok(AutoRemoteTransportConfig {
            remote: config,
            direct_candidates,
            relay,
        })
    }

    pub fn backend(&self) -> BackendResult<Arc<WebRemoteBackend>> {
        let transport = AutoRemoteTransport::new(self.transport_config()?)?;
        Ok(Arc::new(WebRemoteBackend::from_auto(transport)))
    }
}

/// Pair with a headless runtime using the address and the one-time numeric
/// code its operator printed. The code travels only inside the bounded HTTPS
/// claim body and the returned credential pins the server identity before it
/// is ever stored.
pub async fn claim_server_pairing_code(
    server_url: String,
    pairing_code: String,
    allow_insecure_local_dev: bool,
) -> BackendResult<DesktopRemoteCredential> {
    let server_url = server_url.trim().trim_end_matches('/').to_string();
    // The desktop keeps one credential per registered runtime rather than an
    // install-wide identity, so this claim mints a fresh one.
    let bundle = vibex_remote_client::claim_pairing_code_with_identity(
        server_url,
        pairing_code,
        "Vibex Desktop".to_string(),
        allow_insecure_local_dev,
        None,
    )
    .await?;
    DesktopRemoteCredential::from_parts(bundle, allow_insecure_local_dev, None)
}

/// Pair with a headless runtime over a route whose certificate was learned out
/// of band, such as the SSH-created loopback tunnel.
///
/// The certificate is pinned before the first request, and the returned
/// credential records that same pin so a later reconnect cannot silently
/// accept a different server certificate.
pub async fn claim_server_pairing_code_with_certificate(
    server_url: String,
    pairing_code: String,
    pinned_tls_certificate_base64: Option<String>,
    allow_insecure_local_dev: bool,
) -> BackendResult<DesktopRemoteCredential> {
    let bundle = vibex_remote_client::claim_pairing_code_with_identity_and_certificate(
        server_url,
        pairing_code,
        "Vibex Desktop".to_string(),
        allow_insecure_local_dev,
        pinned_tls_certificate_base64.clone(),
        None,
    )
    .await?;
    DesktopRemoteCredential::from_parts(
        bundle,
        allow_insecure_local_dev,
        pinned_tls_certificate_base64,
    )
}

/// Pair from the connection link a `vibex-server` operator printed.
///
/// The link carries the address, the one-time code, and — when the runtime
/// serves its own certificate — that certificate. The certificate is pinned
/// before the claim request, so the first TLS handshake is already verified
/// against a value that arrived through the operator's screen rather than
/// through the network.
pub async fn claim_server_pairing_link(
    pairing_link: String,
    allow_insecure_local_dev: bool,
) -> BackendResult<DesktopRemoteCredential> {
    let link = vibex_core::RemotePairingCodeLink::parse(&pairing_link)
        .map_err(|error| BackendError::failed(error.code.clone(), error.message.clone()))?;
    let pinned_tls_certificate_der = link.tls_certificate_der.clone();
    let bundle = vibex_remote_client::claim_pairing_code_link_with_identity(
        link,
        "Vibex Desktop".to_string(),
        allow_insecure_local_dev,
        None,
    )
    .await?;
    DesktopRemoteCredential::from_parts(
        bundle,
        allow_insecure_local_dev,
        pinned_tls_certificate_der,
    )
}

/// The three shapes a pasted pairing entry can take.
///
/// The dialog decides from the text alone whether the separate address field
/// is needed, and the claim path picks the matching endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingEntryKind {
    /// A headless runtime's `vibex://pair#/code/<payload>` connection string.
    CodeLink,
    /// Another desktop's `vibex://open/<transport>#/pair/<offer>` pairing
    /// offer, the same link it renders for a phone.
    Offer,
    /// The numeric one-time code, claimed against a separately entered
    /// address.
    BareCode,
}

impl PairingEntryKind {
    pub fn classify(value: &str) -> Self {
        let value = value.trim();
        // Offer payloads are base64url, which can never contain the `/` in
        // `#/code/`, so checking the code marker first cannot misread an offer.
        if value.contains(vibex_core::PAIRING_CODE_FRAGMENT_PREFIX) {
            Self::CodeLink
        } else if value.contains(vibex_remote_client::PAIRING_FRAGMENT_PREFIX) {
            Self::Offer
        } else if value.starts_with("vibex://") {
            // A truncated or malformed link goes to the link parser so the
            // reader is told the link is wrong, not asked for an address.
            Self::CodeLink
        } else {
            Self::BareCode
        }
    }

    /// True when the entry carries its own address.
    pub fn carries_address(self) -> bool {
        !matches!(self, Self::BareCode)
    }
}

fn sanitize_pairing_device_display_name(raw: Option<&str>) -> String {
    const MAX_DISPLAY_NAME_CHARS: usize = 128;
    raw.and_then(|value| {
        let cleaned: String = value
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(MAX_DISPLAY_NAME_CHARS)
            .collect();
        let trimmed = cleaned.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
    .unwrap_or_else(|| "Vibex Desktop".to_string())
}

/// Pair with another desktop from the offer link it shows under "Connect a
/// mobile device".
///
/// The claim follows the phone's path: the offer is decoded and validated
/// before any request, the transport the host chose in the link selects one of
/// the host's own candidates (the link can never inject a URL), and the
/// returned grant pins the server identity the offer advertised.
///
/// A Direct or Tailnet claim is sent to that address over HTTPS. A Relay claim
/// travels end to end encrypted through the host's Relay room. Either way the
/// credential keeps the offer's Relay route, so a runtime paired over Tailnet
/// can still fall back to its Relay and a relay-only runtime has no Direct
/// candidate at all.
pub async fn claim_desktop_pairing_offer(
    link: String,
    allow_insecure_local_dev: bool,
) -> BackendResult<DesktopRemoteCredential> {
    claim_desktop_pairing_offer_as(link, None, allow_insecure_local_dev).await
}

/// Same as [`claim_desktop_pairing_offer`], announcing `device_display_name`
/// (typically the claiming runtime's configured display name such as `"公司"`
/// or `"dev-home"`) instead of the generic `"Vibex Desktop"` label.
pub async fn claim_desktop_pairing_offer_as(
    link: String,
    device_display_name: Option<String>,
    allow_insecure_local_dev: bool,
) -> BackendResult<DesktopRemoteCredential> {
    use vibex_core::{RelayPeerId, RequestId};
    use vibex_remote_client::{
        PAIRING_ENTRY_HINT_SCHEMA_VERSION, PairingClaimRoute, PairingEntryHint,
        PairingEntryHintKind, claim_pairing_offer_via_relay,
        claim_pairing_offer_with_pinned_certificate, pairing_claim_request,
        pairing_offer_link_transport, parse_pairing_offer_fragment, select_pairing_claim_route,
    };

    let offer = parse_pairing_offer_fragment(&link, vibex_core::unix_timestamp_ms())?;
    let transport = match pairing_offer_link_transport(&link)? {
        Some(transport) => transport,
        None => preferred_offer_transport(&offer)?,
    };
    // `MobileApp` is the native-client hint: it selects by transport class
    // and carries no origin, which is exactly the desktop's situation too.
    let hint = PairingEntryHint {
        schema_version: PAIRING_ENTRY_HINT_SCHEMA_VERSION.to_string(),
        kind: PairingEntryHintKind::MobileApp,
        origin: None,
        transport: Some(transport),
    };
    let route = select_pairing_claim_route(&offer, &hint)?;
    let relay = DesktopRemoteRelay::from_offer(&offer);
    // One credential per registered runtime, as with a pairing code.
    let identity = ClientDeviceIdentity::generate(vibex_core::DeviceId::new())?;
    let label = sanitize_pairing_device_display_name(device_display_name.as_deref());
    let request = pairing_claim_request(
        &offer,
        &label,
        identity.public_key_base64(),
        RequestId::new().into_string(),
    )?;
    let (server_url, response, pinned_tls_certificate_der) = match route {
        PairingClaimRoute::Direct { claim_base_url, .. } => {
            let direct_pinned_cert = offer
                .pinned_tls_certificate_der
                .as_deref()
                .and_then(|cert| {
                    url::Url::parse(&claim_base_url)
                        .ok()
                        .filter(|u| {
                            u.scheme() == "https" && vibex_core::url_host_is_local_network(u)
                        })
                        .map(|_| cert.to_string())
                });
            match claim_pairing_offer_with_pinned_certificate(
                claim_base_url.clone(),
                request.clone(),
                allow_insecure_local_dev,
                direct_pinned_cert.clone(),
            )
            .await
            {
                Ok(response) => (claim_base_url, response, direct_pinned_cert),
                Err(direct_err)
                    if direct_err.kind == vibex_backend::BackendErrorKind::Offline
                        && relay.is_some() =>
                {
                    let relay_ref = relay.as_ref().ok_or_else(invalid_relay_offer)?;
                    let response = claim_pairing_offer_via_relay(
                        relay_ref.url.clone(),
                        relay_ref.room_id.clone(),
                        RelayPeerId::new(),
                        relay_ref.pc_peer_id.clone(),
                        relay_ref.pc_public_key.clone(),
                        request.clone(),
                        identity.clone(),
                        allow_insecure_local_dev,
                    )
                    .await
                    .map_err(|_| direct_err)?;
                    (relay_ref.url.clone(), response, None)
                }
                Err(direct_err) => return Err(direct_err),
            }
        }
        PairingClaimRoute::Relay(_) => {
            let relay = relay.as_ref().ok_or_else(invalid_relay_offer)?;
            let response = claim_pairing_offer_via_relay(
                relay.url.clone(),
                relay.room_id.clone(),
                RelayPeerId::new(),
                relay.pc_peer_id.clone(),
                relay.pc_public_key.clone(),
                request.clone(),
                identity.clone(),
                allow_insecure_local_dev,
            )
            .await?;
            (relay.url.clone(), response, None)
        }
    };
    if response.device.status != vibex_core::RemoteDeviceStatus::Active
        || response.device.public_key.as_deref()
            != Some(request.device_identity_public_key.as_str())
        || response.device_grant_token.trim().is_empty()
    {
        return Err(BackendError::failed(
            "remote_pairing_claim_response_invalid",
            "pairing claim did not return the expected active device grant",
        ));
    }
    let identity = ClientDeviceIdentity::from_private_key_base64(
        response.device.device_id.clone(),
        &identity.private_key_base64(),
    )?;
    let credential = DesktopRemoteCredential {
        schema_version: DESKTOP_CREDENTIAL_SCHEMA_VERSION.to_string(),
        record: RemoteCredentialRecord {
            server_url,
            auth: vibex_core::RemoteAuthProof {
                device_id: response.device.device_id,
                auth_token: response.device_grant_token,
            },
            device_identity_public_key: identity.public_key_base64(),
            server_identity_public_key: Some(offer.summary.server_identity_public_key.clone()),
        },
        identity_private_key: identity.private_key_base64(),
        expected_server_id: offer.summary.server_id.clone(),
        allow_insecure_local_dev,
        // The offer carries neither a name nor a runtime kind; the first
        // handshake fills both in through the registry's observe hooks.
        display_name: None,
        server_kind: vibex_core::RemoteServerKind::Unknown,
        pinned_tls_certificate_der,
        relay,
    };
    credential.validate()?;
    Ok(credential)
}

/// Runs a one-click LAN Bot Link handshake directly against a nearby Vibex
/// instance discovered via mDNS (supporting both zero-config application-
/// encrypted LAN bootstrap and direct HTTPS LAN pairing).
///
/// Sends the 6-digit verification code over `code_tx` as soon as the remote
/// instance accepts the pairing request, then polls until the remote owner
/// approves, rejects, or the window expires.
#[allow(clippy::too_many_arguments)]
pub async fn connect_desktop_lan_peer(
    direct_origin: String,
    zero_config: bool,
    server_id: Option<String>,
    server_identity_public_key: Option<String>,
    peer_display_name: String,
    local_display_name: String,
    allow_insecure_local_dev: bool,
    code_tx: tokio::sync::oneshot::Sender<String>,
) -> BackendResult<DesktopRemoteCredential> {
    use vibex_core::{RemoteLanPairingRequestState, unix_timestamp_ms};
    use vibex_remote_client::{LanPairingSession, ZeroConfigLanPairingSession};

    let clean_peer_name = peer_display_name.trim().to_string();
    let display_name = (!clean_peer_name.is_empty()).then_some(clean_peer_name);
    let local_name = if local_display_name.trim().is_empty() {
        "Vibex Desktop".to_string()
    } else {
        local_display_name.trim().to_string()
    };

    if zero_config {
        let sid = server_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                BackendError::failed(
                    "remote_lan_peer_server_id_missing",
                    "discovered LAN peer did not advertise server_id",
                )
            })?;
        let pubkey = server_identity_public_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                BackendError::failed(
                    "remote_lan_peer_pubkey_missing",
                    "discovered LAN peer did not advertise server_identity_public_key",
                )
            })?;
        let mut session =
            ZeroConfigLanPairingSession::start(&direct_origin, sid, pubkey, &local_name).await?;
        let _ = code_tx.send(session.verification_code().to_string());
        let approved_status = loop {
            let status = session.poll().await?;
            match status.state {
                RemoteLanPairingRequestState::Approved => break status,
                RemoteLanPairingRequestState::Rejected => {
                    return Err(BackendError::permission(
                        "remote_lan_pairing_rejected",
                        "the peer owner declined the Bot Link request",
                    ));
                }
                RemoteLanPairingRequestState::Expired
                | RemoteLanPairingRequestState::Claimed
                | RemoteLanPairingRequestState::Unknown => {
                    return Err(BackendError::failed(
                        "remote_lan_pairing_expired",
                        "the Bot Link verification window expired before approval",
                    ));
                }
                RemoteLanPairingRequestState::Pending => {
                    if unix_timestamp_ms() >= session.expires_at_ms() {
                        return Err(BackendError::failed(
                            "remote_lan_pairing_expired",
                            "the Bot Link verification window expired before approval",
                        ));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                }
            }
        };
        let claim = session.claim_approved(approved_status).await?;
        let relay = DesktopRemoteRelay::from_offer(&claim.offer);
        let credential = DesktopRemoteCredential {
            schema_version: DESKTOP_CREDENTIAL_SCHEMA_VERSION.to_string(),
            record: RemoteCredentialRecord {
                server_url: claim.local_network_url,
                auth: vibex_core::RemoteAuthProof {
                    device_id: claim.response.device.device_id,
                    auth_token: claim.response.device_grant_token,
                },
                device_identity_public_key: claim.identity.public_key_base64(),
                server_identity_public_key: Some(
                    claim.offer.summary.server_identity_public_key.clone(),
                ),
            },
            identity_private_key: claim.identity.private_key_base64(),
            expected_server_id: claim.offer.summary.server_id.clone(),
            allow_insecure_local_dev,
            display_name,
            server_kind: vibex_core::RemoteServerKind::Unknown,
            pinned_tls_certificate_der: Some(claim.lan_gateway_tls_certificate),
            relay,
        };
        credential.validate()?;
        Ok(credential)
    } else {
        let session = LanPairingSession::start(&direct_origin, &local_name).await?;
        let _ = code_tx.send(session.verification_code().to_string());
        let approved_status = loop {
            let status = session.poll().await?;
            match status.state {
                RemoteLanPairingRequestState::Approved => break status,
                RemoteLanPairingRequestState::Rejected => {
                    return Err(BackendError::permission(
                        "remote_lan_pairing_rejected",
                        "the peer owner declined the Bot Link request",
                    ));
                }
                RemoteLanPairingRequestState::Expired
                | RemoteLanPairingRequestState::Claimed
                | RemoteLanPairingRequestState::Unknown => {
                    return Err(BackendError::failed(
                        "remote_lan_pairing_expired",
                        "the Bot Link verification window expired before approval",
                    ));
                }
                RemoteLanPairingRequestState::Pending => {
                    if unix_timestamp_ms() >= session.expires_at_ms() {
                        return Err(BackendError::failed(
                            "remote_lan_pairing_expired",
                            "the Bot Link verification window expired before approval",
                        ));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                }
            }
        };
        let claim = session.claim_approved(approved_status).await?;
        let relay = DesktopRemoteRelay::from_offer(&claim.offer);
        let credential = DesktopRemoteCredential {
            schema_version: DESKTOP_CREDENTIAL_SCHEMA_VERSION.to_string(),
            record: RemoteCredentialRecord {
                server_url: claim.origin,
                auth: vibex_core::RemoteAuthProof {
                    device_id: claim.response.device.device_id,
                    auth_token: claim.response.device_grant_token,
                },
                device_identity_public_key: claim.identity.public_key_base64(),
                server_identity_public_key: Some(
                    claim.offer.summary.server_identity_public_key.clone(),
                ),
            },
            identity_private_key: claim.identity.private_key_base64(),
            expected_server_id: claim.offer.summary.server_id.clone(),
            allow_insecure_local_dev,
            display_name,
            server_kind: vibex_core::RemoteServerKind::Unknown,
            pinned_tls_certificate_der: None,
            relay,
        };
        credential.validate()?;
        Ok(credential)
    }
}

/// The route a bare `#/pair/` fragment is claimed through: Direct, then
/// Tailnet, then the Relay, matching the phone's preference.
fn preferred_offer_transport(
    offer: &vibex_core::RemotePairingOffer,
) -> BackendResult<vibex_core::RemotePairingTransport> {
    use vibex_core::RemotePairingTransport;
    let candidates = &offer.summary.direct_candidates;
    [
        RemotePairingTransport::Direct,
        RemotePairingTransport::Tailnet,
    ]
    .into_iter()
    .find(|transport| {
        candidates
            .iter()
            .any(|candidate| candidate.transport == *transport)
    })
    .or_else(|| {
        DesktopRemoteRelay::from_offer(offer).map(|_| RemotePairingTransport::SelfHostedRelay)
    })
    .ok_or_else(|| {
        BackendError::failed(
            "remote_pairing_offer_no_route",
            "the pairing offer does not advertise any route this desktop can use",
        )
    })
}

fn invalid_relay_offer() -> BackendError {
    BackendError::failed(
        "remote_pairing_relay_routing_invalid",
        "the pairing offer's Relay route is incomplete",
    )
}

fn default_auto_connect() -> bool {
    true
}

/// One paired remote runtime: the persisted grant plus the client-side
/// metadata the runtime manager renders. `id` is the server id the credential
/// already pins, so a runtime keeps its identity across renames.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisteredRuntime {
    pub id: String,
    /// The operator's local rename. `None` falls back to the name the runtime
    /// published when it was paired, then to its address.
    #[serde(default)]
    pub display_name: Option<String>,
    pub credential: DesktopRemoteCredential,
    #[serde(default)]
    pub added_at_ms: i64,
    #[serde(default)]
    pub last_connected_at_ms: Option<i64>,
    /// Whether desktop startup should connect this remote in the background
    /// pool so switching instances is instant. Defaults to `true` for legacy
    /// entries.
    #[serde(default = "default_auto_connect")]
    pub auto_connect: bool,
    /// Trust boundary for this paired runtime (`SameOwner` for personal servers,
    /// `RestrictedPeer` for colleague Bot Peer Link pairings).
    #[serde(default)]
    pub trust_tier: vibex_core::PeerTrustTier,
    /// Default Bot Peer Link preset applied when this runtime is a linked colleague.
    #[serde(default)]
    pub default_peer_link_preset: vibex_core::BotPeerLinkPreset,
}

impl std::fmt::Debug for RegisteredRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RegisteredRuntime")
            .field("id", &self.id)
            .field("display_name", &self.display_name)
            .field("credential", &self.credential)
            .finish()
    }
}

impl RegisteredRuntime {
    /// What the peer is, as far as the last claim or handshake revealed.
    pub fn server_kind(&self) -> vibex_core::RemoteServerKind {
        self.credential.server_kind
    }

    /// Records what a handshake revealed. Returns whether anything changed, so
    /// the caller only persists a real update. A peer that does not answer
    /// with a kind must not erase one that was learned earlier.
    pub fn observe_server_kind(&mut self, kind: vibex_core::RemoteServerKind) -> bool {
        if kind == vibex_core::RemoteServerKind::Unknown || self.credential.server_kind == kind {
            return false;
        }
        self.credential.server_kind = kind;
        true
    }

    /// Records the name the runtime published at the last handshake or rename
    /// event. Returns whether anything changed, so the caller only persists a
    /// real update. A peer that does not answer with a name must not erase one
    /// that was learned earlier.
    pub fn observe_server_display_name(&mut self, display_name: &str) -> bool {
        let Some(display_name) = vibex_core::normalize_remote_display_name(display_name) else {
            return false;
        };
        if self.credential.display_name.as_deref() == Some(display_name.as_str()) {
            return false;
        }
        self.credential.display_name = Some(display_name);
        true
    }

    /// The name the runtime manager renders. The shared helper owns the
    /// fallback chain so the desktop and the phone agree.
    pub fn display_label(&self) -> String {
        vibex_remote_client::runtime_display_name(
            self.display_name.as_deref(),
            self.credential.display_name.as_deref(),
            self.credential.address_label().unwrap_or_default(),
            &self.id,
        )
    }
}

/// Every runtime this desktop can drive: the embedded one plus each paired
/// remote. The registry is client-side state, so it survives switching the
/// workbench to another authority — which is what makes switching
/// non-destructive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopRuntimeRegistry {
    pub schema_version: String,
    /// [`LOCAL_RUNTIME_ID`] or the id of a registered remote runtime.
    pub active_runtime_id: String,
    #[serde(default)]
    pub runtimes: Vec<RegisteredRuntime>,
    /// Restricted Bot Peer Link pairings kept strictly isolated from personal
    /// `SameOwner` remote development runtimes (`runtimes`), so pairing a host
    /// that is also registered via SSH/Tailnet never downgrades or overwrites
    /// its personal workspace credentials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colleague_links: Vec<RegisteredRuntime>,
}

impl Default for DesktopRuntimeRegistry {
    fn default() -> Self {
        Self {
            schema_version: DESKTOP_RUNTIMES_SCHEMA_VERSION.to_string(),
            active_runtime_id: LOCAL_RUNTIME_ID.to_string(),
            runtimes: Vec::new(),
            colleague_links: Vec::new(),
        }
    }
}

impl DesktopRuntimeRegistry {
    pub fn validate(&self) -> BackendResult<()> {
        if self.schema_version != DESKTOP_RUNTIMES_SCHEMA_VERSION {
            return Err(BackendError::failed(
                "desktop_runtimes_invalid",
                "the stored runtime registry has an unknown schema version",
            ));
        }
        for runtime in &self.runtimes {
            runtime.credential.validate()?;
            if runtime.id.trim().is_empty() || runtime.id != runtime.credential.expected_server_id {
                return Err(BackendError::failed(
                    "desktop_runtimes_invalid",
                    "a stored runtime id does not match its pinned server identity",
                ));
            }
        }
        for colleague in &self.colleague_links {
            colleague.credential.validate()?;
            let expected = colleague.credential.expected_server_id.as_str();
            let valid_id = colleague.id == expected || colleague.id == format!("peer-{expected}");
            if colleague.id.trim().is_empty() || !valid_id {
                return Err(BackendError::failed(
                    "desktop_runtimes_invalid",
                    "a stored Bot Link peer id does not match its pinned server identity",
                ));
            }
        }
        if !self.is_local_active() && self.remote(self.active_runtime_id()).is_none() {
            return Err(BackendError::failed(
                "desktop_runtimes_invalid",
                "the active runtime is not present in the registry",
            ));
        }
        Ok(())
    }

    pub fn is_local_active(&self) -> bool {
        self.active_runtime_id == LOCAL_RUNTIME_ID
    }

    pub fn active_runtime_id(&self) -> &str {
        self.active_runtime_id.as_str()
    }

    pub fn active_remote(&self) -> Option<&RegisteredRuntime> {
        self.remote(self.active_runtime_id())
    }

    pub fn remote(&self, id: &str) -> Option<&RegisteredRuntime> {
        self.runtimes.iter().find(|runtime| runtime.id == id)
    }

    pub fn remote_mut(&mut self, id: &str) -> Option<&mut RegisteredRuntime> {
        self.runtimes.iter_mut().find(|runtime| runtime.id == id)
    }

    pub fn colleague(&self, id: &str) -> Option<&RegisteredRuntime> {
        self.colleague_links.iter().find(|runtime| runtime.id == id)
    }

    pub fn colleague_mut(&mut self, id: &str) -> Option<&mut RegisteredRuntime> {
        self.colleague_links
            .iter_mut()
            .find(|runtime| runtime.id == id)
    }

    pub fn remote_or_colleague(&self, id: &str) -> Option<&RegisteredRuntime> {
        self.colleague(id).or_else(|| self.remote(id))
    }

    pub fn remote_or_colleague_mut(&mut self, id: &str) -> Option<&mut RegisteredRuntime> {
        if self.colleague_links.iter().any(|r| r.id == id) {
            self.colleague_mut(id)
        } else {
            self.remote_mut(id)
        }
    }

    /// Computes a collision-free slot id for a Bot Link colleague pairing.
    /// Uses `peer-<server_id>` when a personal `SameOwner` runtime already
    /// occupies `<server_id>` in `runtimes`.
    pub fn colleague_slot_id(&self, server_id: &str) -> String {
        if let Some(existing) = self
            .colleague_links
            .iter()
            .find(|r| r.credential.expected_server_id == server_id)
        {
            return existing.id.clone();
        }
        if self.runtimes.iter().any(|r| r.id == server_id) {
            format!("peer-{server_id}")
        } else {
            server_id.to_string()
        }
    }

    pub fn set_active(&mut self, id: &str) {
        self.active_runtime_id = id.to_string();
    }

    /// Adds a freshly paired runtime, or refreshes the grant of one that is
    /// already registered. Returns the runtime id either way so the caller can
    /// switch to it.
    pub fn upsert(&mut self, mut credential: DesktopRemoteCredential, now_ms: i64) -> String {
        let id = credential.expected_server_id.clone();
        match self.remote_mut(&id) {
            Some(existing) => {
                // Keep the operator's rename across a re-pair.
                //
                // If this server already has a loopback direct route (such as an
                // SSH tunnel with a pinned TLS certificate) and a relay-only
                // pairing arrives for the same `server_id`, preserve the direct
                // loopback URL and pin while adopting the fresh device grant and
                // adding the Relay route as fallback.
                if existing.credential.is_loopback_direct() && credential.is_relay_only() {
                    credential.record.server_url = existing.credential.record.server_url.clone();
                    credential.pinned_tls_certificate_der =
                        existing.credential.pinned_tls_certificate_der.clone();
                    credential.allow_insecure_local_dev =
                        existing.credential.allow_insecure_local_dev;
                }
                existing.credential = credential;
            }
            None => self.runtimes.push(RegisteredRuntime {
                id: id.clone(),
                display_name: None,
                credential,
                added_at_ms: now_ms,
                last_connected_at_ms: None,
                auto_connect: true,
                trust_tier: vibex_core::PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            }),
        }
        id
    }

    /// Registers or refreshes a colleague Bot Peer Link runtime pinned strictly
    /// to [`vibex_core::PeerTrustTier::RestrictedPeer`] inside the dedicated
    /// `colleague_links` collection, never touching personal `SameOwner`
    /// runtimes in `runtimes`.
    pub fn upsert_colleague(
        &mut self,
        credential: DesktopRemoteCredential,
        default_preset: vibex_core::BotPeerLinkPreset,
        now_ms: i64,
    ) -> String {
        let server_id = credential.expected_server_id.clone();
        let id = self.colleague_slot_id(&server_id);
        match self.colleague_mut(&id) {
            Some(existing) => {
                existing.credential = credential;
                existing.trust_tier = vibex_core::PeerTrustTier::RestrictedPeer;
                existing.default_peer_link_preset = default_preset;
                existing.auto_connect = true;
            }
            None => self.colleague_links.push(RegisteredRuntime {
                id: id.clone(),
                display_name: None,
                credential,
                added_at_ms: now_ms,
                last_connected_at_ms: None,
                auto_connect: true,
                trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: default_preset,
            }),
        }
        id
    }

    pub fn remove_colleague(&mut self, id: &str) -> bool {
        let before = self.colleague_links.len();
        self.colleague_links.retain(|runtime| runtime.id != id);
        self.colleague_links.len() != before
    }

    /// Removes a runtime. The embedded runtime is not removable, and removing
    /// the active remote falls back to the embedded authority.
    pub fn remove(&mut self, id: &str) -> bool {
        if id == LOCAL_RUNTIME_ID {
            return false;
        }
        let before = self.runtimes.len();
        self.runtimes.retain(|runtime| runtime.id != id);
        if self.runtimes.len() == before {
            return false;
        }
        if self.active_runtime_id == id {
            self.active_runtime_id = LOCAL_RUNTIME_ID.to_string();
        }
        true
    }

    /// Sets or clears the operator's rename. An empty name clears it.
    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        let name = name.trim();
        let Some(runtime) = self.remote_mut(id) else {
            return false;
        };
        let next = (!name.is_empty()).then(|| name.to_string());
        if runtime.display_name == next {
            return false;
        }
        runtime.display_name = next;
        true
    }

    pub fn set_auto_connect(&mut self, id: &str, enabled: bool) -> bool {
        let Some(runtime) = self.remote_mut(id) else {
            return false;
        };
        if runtime.auto_connect == enabled {
            return false;
        }
        runtime.auto_connect = enabled;
        true
    }

    pub fn touch_connected(&mut self, id: &str, now_ms: i64) -> bool {
        let Some(runtime) = self.remote_mut(id) else {
            return false;
        };
        runtime.last_connected_at_ms = Some(now_ms);
        true
    }
}

/// Restrictive-permission credential file under the desktop home. Reads and
/// writes are atomic; malformed or mismatched records are discarded instead
/// of being trusted.
pub struct DesktopRemoteCredentialStore {
    path: PathBuf,
}

impl DesktopRemoteCredentialStore {
    pub fn new(home_dir: &Path) -> Self {
        Self {
            path: home_dir.join(DESKTOP_CREDENTIALS_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Option<DesktopRemoteCredential> {
        let bytes = read_regular_file_bounded(&self.path, MAX_REMOTE_REGISTRY_BYTES).ok()?;
        match serde_json::from_slice::<DesktopRemoteCredential>(&bytes) {
            Ok(mut credential) => {
                let migrated = credential.migrate_official_relay_origin();
                credential.validate().ok()?;
                if migrated {
                    let _ = self.save(&credential);
                }
                Some(credential)
            }
            Err(_) => None,
        }
    }

    pub fn save(&self, credential: &DesktopRemoteCredential) -> BackendResult<()> {
        credential.validate()?;
        if let Some(parent) = self.path.parent() {
            ensure_private_parent_dir(parent).map_err(|_| {
                BackendError::failed(
                    "desktop_remote_credentials_unwritable",
                    "the desktop home could not be created for remote credentials",
                )
            })?;
        }
        let bytes = serde_json::to_vec_pretty(credential).map_err(|_| {
            BackendError::failed(
                "desktop_remote_credentials_encode_failed",
                "remote credentials could not be serialized",
            )
        })?;
        write_private(&self.path, &bytes)?;
        Ok(())
    }

    pub fn clear(&self) -> BackendResult<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(BackendError::failed(
                "desktop_remote_credentials_unwritable",
                "the stored remote credential could not be removed",
            )),
        }
    }
}

/// Durable home of the runtime registry.
///
/// Version 1 kept exactly one credential in `remote-client-credentials.json`,
/// which is why switching back to the embedded runtime used to mean deleting
/// the pairing. The v2 registry keeps every grant plus the id of the active
/// runtime, so switching and removing are separate operations.
pub struct DesktopRuntimeRegistryStore {
    path: PathBuf,
    /// The version 1 single-credential store, still the reader for a home that
    /// has not been migrated yet.
    legacy: DesktopRemoteCredentialStore,
}

impl DesktopRuntimeRegistryStore {
    pub fn new(home_dir: &Path) -> Self {
        Self {
            path: home_dir.join(DESKTOP_RUNTIMES_FILE),
            legacy: DesktopRemoteCredentialStore::new(home_dir),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn legacy_path(&self) -> &Path {
        self.legacy.path()
    }

    /// Reads the registry, migrating a version 1 single-credential home the
    /// first time it is seen. A corrupt or unrecognized registry is discarded
    /// rather than trusted, matching the credential file's contract.
    pub fn load_or_migrate(&self) -> DesktopRuntimeRegistry {
        if let Some(registry) = self.load() {
            return registry;
        }
        self.migrate_legacy().unwrap_or_default()
    }

    fn load(&self) -> Option<DesktopRuntimeRegistry> {
        let bytes = read_regular_file_bounded(&self.path, MAX_REMOTE_REGISTRY_BYTES).ok()?;
        let mut registry = serde_json::from_slice::<DesktopRuntimeRegistry>(&bytes).ok()?;
        let mut migrated = false;
        for runtime in &mut registry.runtimes {
            migrated |= runtime.credential.migrate_official_relay_origin();
        }
        registry.validate().ok()?;
        if migrated {
            let _ = self.save(&registry);
        }
        Some(registry)
    }

    /// Wraps the version 1 credential into a one-entry registry and makes it
    /// the active runtime, because a stored v1 credential is what the shell
    /// booted into. The legacy file is removed only after the registry is on
    /// disk, so a failed migration leaves the original pairing intact.
    fn migrate_legacy(&self) -> Option<DesktopRuntimeRegistry> {
        let credential = self.legacy.load()?;
        let id = credential.expected_server_id.clone();
        let mut registry = DesktopRuntimeRegistry::default();
        registry.runtimes.push(RegisteredRuntime {
            id: id.clone(),
            display_name: credential.display_name.clone(),
            credential,
            added_at_ms: 0,
            last_connected_at_ms: None,
            auto_connect: true,
            trust_tier: vibex_core::PeerTrustTier::SameOwner,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
        });
        registry.active_runtime_id = id;
        if self.save(&registry).is_err() {
            return None;
        }
        // The credential now lives in the registry. Leaving the v1 file behind
        // would keep a second copy of the same device grant on disk.
        let _ = self.legacy.clear();
        Some(registry)
    }

    pub fn save(&self, registry: &DesktopRuntimeRegistry) -> BackendResult<()> {
        registry.validate()?;
        if let Some(parent) = self.path.parent() {
            ensure_private_parent_dir(parent).map_err(|_| {
                BackendError::failed(
                    "desktop_runtimes_unwritable",
                    "the desktop home could not be created for the runtime registry",
                )
            })?;
        }
        let bytes = serde_json::to_vec_pretty(registry).map_err(|_| {
            BackendError::failed(
                "desktop_runtimes_encode_failed",
                "the runtime registry could not be serialized",
            )
        })?;
        write_private(&self.path, &bytes)
    }
}

/// Creates missing parent directories with `0700` mode on Unix without
/// tightening pre-existing ancestor directories or `.`.
fn ensure_private_parent_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Opens a regular non-symlink file once (with `O_NOFOLLOW` on Linux/macOS),
/// validates `lstat`/`fstat` identity and size on the open descriptor, and
/// reads at most `max_bytes` bytes.
fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;

    let lstat = std::fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to read symlink or non-regular file",
        ));
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100` (stable Darwin ABI).
        options.custom_flags(0x0100);
    }

    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to read non-regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(std::io::Error::other(
                "file changed concurrently while opening",
            ));
        }
    }
    if fstat.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file exceeds maximum size of {max_bytes} bytes"),
        ));
    }

    let initial_cap = fstat.len().min(max_bytes).min(64 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

#[cfg(not(windows))]
fn replace_private_file_atomically(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn replace_private_file_atomically(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => {
                if std::fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
                    return Err(error);
                }
                let retryable = matches!(
                    error.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) || error.raw_os_error() == Some(32);
                if !retryable || attempt >= 32 {
                    return Err(error);
                }
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    let _ = std::fs::remove_file(to);
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
            }
        }
    }
}

/// Atomic write with owner-only permissions where the platform supports it,
/// matching the native mobile credential contract.
fn write_private(path: &Path, bytes: &[u8]) -> BackendResult<()> {
    use std::ffi::OsString;
    use std::io::Write as _;

    let file_name = path
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            BackendError::failed(
                "desktop_remote_credentials_unwritable",
                "the credential file path must include a file name",
            )
        })?;
    if let Some(parent) = path.parent() {
        ensure_private_parent_dir(parent).map_err(|_| {
            BackendError::failed(
                "desktop_remote_credentials_unwritable",
                "the desktop home could not be created for remote credentials",
            )
        })?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = REMOTE_PRIVATE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp-{pid}-{seq}"));
        let candidate = path.with_file_name(tmp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                opened = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                return Err(BackendError::failed(
                    "desktop_remote_credentials_unwritable",
                    "the credential file could not be created",
                ));
            }
        }
    }
    let Some((temp_path, file)) = opened else {
        return Err(BackendError::failed(
            "desktop_remote_credentials_unwritable",
            "the credential file could not be created",
        ));
    };

    struct TempCleanup<'a> {
        path: &'a Path,
        armed: bool,
    }
    impl Drop for TempCleanup<'_> {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(self.path);
            }
        }
    }
    let mut cleanup = TempCleanup {
        path: &temp_path,
        armed: true,
    };

    {
        let mut file = file;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|_| {
                    BackendError::failed(
                        "desktop_remote_credentials_unwritable",
                        "the credential file permissions could not be restricted",
                    )
                })?;
        }
        file.write_all(bytes).map_err(|_| {
            BackendError::failed(
                "desktop_remote_credentials_unwritable",
                "the credential file could not be written",
            )
        })?;
        file.sync_all().map_err(|_| {
            BackendError::failed(
                "desktop_remote_credentials_unwritable",
                "the credential file could not be flushed",
            )
        })?;
    }

    replace_private_file_atomically(&temp_path, path).map_err(|_| {
        BackendError::failed(
            "desktop_remote_credentials_unwritable",
            "the credential file could not be moved into place",
        )
    })?;
    cleanup.armed = false;

    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}

/// Returns `true` when `server_url` addresses a loopback host (`127.0.0.1`,
/// `localhost`, or `[::1]`), such as an SSH or WSL tunnel endpoint.
pub(crate) fn is_loopback_server_url(server_url: &str) -> bool {
    let Some((_, rest)) = server_url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .find(']')
            .map(|end| &host_port[..=end])
            .unwrap_or(host_port)
    } else {
        host_port
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_port)
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record() -> (DesktopRemoteCredential, ClientDeviceIdentity) {
        let identity =
            ClientDeviceIdentity::generate(vibex_core::DeviceId::new()).expect("identity");
        let credential = DesktopRemoteCredential {
            schema_version: DESKTOP_CREDENTIAL_SCHEMA_VERSION.to_string(),
            record: RemoteCredentialRecord {
                server_url: "https://vibex.example.com".to_string(),
                auth: vibex_core::RemoteAuthProof {
                    device_id: vibex_core::DeviceId::new(),
                    auth_token: "auth-request_test-token".to_string(),
                },
                device_identity_public_key: identity.public_key_base64(),
                server_identity_public_key: Some("server-key".to_string()),
            },
            identity_private_key: identity.private_key_base64(),
            expected_server_id: "server-test".to_string(),
            allow_insecure_local_dev: false,
            display_name: None,
            server_kind: vibex_core::RemoteServerKind::Desktop,
            pinned_tls_certificate_der: None,
            relay: None,
        };
        (credential, identity)
    }

    #[test]
    fn credential_validate_accepts_wellformed_records() {
        let (credential, _) = sample_record();
        credential.validate().expect("well-formed credential");
    }

    #[test]
    fn credential_validate_rejects_mismatched_identity_key() {
        let (mut credential, _) = sample_record();
        let (other, _) = sample_record();
        // The stored public key must match the private key's derivation.
        credential.record.device_identity_public_key = other.record.device_identity_public_key;
        let error = credential.validate().unwrap_err();
        assert_eq!(error.code, "remote_client_identity_mismatch");
    }

    #[test]
    fn credential_validate_rejects_unknown_schema() {
        let (mut credential, _) = sample_record();
        credential.schema_version = "other".to_string();
        let error = credential.validate().unwrap_err();
        assert_eq!(error.code, "desktop_remote_credentials_invalid");
    }

    #[test]
    fn debug_output_never_exposes_the_auth_token() {
        let (credential, _) = sample_record();
        let debug = format!("{credential:?}");
        assert!(!debug.contains(&credential.record.auth.auth_token));
        assert!(!debug.contains(&credential.identity_private_key));
    }

    #[test]
    fn store_round_trips_and_discards_corrupt_records() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DesktopRemoteCredentialStore::new(dir.path());
        assert!(store.load().is_none());

        let (credential, _) = sample_record();
        store.save(&credential).expect("save");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.path())
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let loaded = store.load().expect("loaded");
        assert_eq!(loaded, credential);

        std::fs::write(store.path(), b"{not json").expect("corrupt");
        assert!(store.load().is_none(), "corrupt records are discarded");

        store.clear().expect("clear");
        assert!(store.load().is_none());
        store.clear().expect("clear is idempotent");
    }

    /// A credential as a client paired before the peer advertised its kind.
    fn second_record(id: &str) -> DesktopRemoteCredential {
        let (mut credential, _) = sample_record();
        credential.expected_server_id = id.to_string();
        credential.server_kind = vibex_core::RemoteServerKind::Unknown;
        credential
    }

    #[test]
    fn registry_round_trips_and_rejects_a_missing_active_runtime() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DesktopRuntimeRegistryStore::new(dir.path());
        assert!(
            store.load_or_migrate().is_local_active(),
            "a fresh home starts on the embedded runtime"
        );

        let mut registry = DesktopRuntimeRegistry::default();
        let id = registry.upsert(second_record("server-a"), 1_000);
        registry.set_active(&id);
        store.save(&registry).expect("save");
        let loaded = store.load().expect("loaded");
        assert_eq!(loaded, registry);
        assert_eq!(loaded.active_runtime_id(), "server-a");

        // A registry that names an active runtime it does not hold is not
        // trusted: the manager must never render a runtime it cannot resolve.
        let mut dangling = registry.clone();
        dangling.active_runtime_id = "server-missing".to_string();
        assert!(dangling.validate().is_err());
        assert!(
            store.save(&dangling).is_err(),
            "an unresolvable active runtime is never written"
        );
    }

    #[test]
    fn registry_migrates_a_version_one_credential_into_the_active_runtime() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy = DesktopRemoteCredentialStore::new(dir.path());
        legacy
            .save(&second_record("server-legacy"))
            .expect("save v1");

        let store = DesktopRuntimeRegistryStore::new(dir.path());
        let registry = store.load_or_migrate();
        assert_eq!(registry.active_runtime_id(), "server-legacy");
        assert_eq!(registry.runtimes.len(), 1);
        assert_eq!(
            registry.active_remote().map(|runtime| runtime.id.as_str()),
            Some("server-legacy")
        );
        // The registry is on disk before the v1 file is dropped, so a reader
        // never sees a home with neither.
        assert!(store.load().is_some(), "the migrated registry is persisted");
        assert!(
            !store.legacy_path().exists(),
            "the single-credential file is removed once it has been wrapped"
        );

        // Migrating twice is a no-op rather than a duplicate runtime.
        let again = store.load_or_migrate();
        assert_eq!(again.runtimes.len(), 1);
    }

    #[test]
    fn removing_the_active_runtime_falls_back_to_the_embedded_one() {
        let mut registry = DesktopRuntimeRegistry::default();
        let a = registry.upsert(second_record("server-a"), 1_000);
        let b = registry.upsert(second_record("server-b"), 2_000);
        registry.set_active(&b);

        assert!(
            !registry.remove(LOCAL_RUNTIME_ID),
            "the embedded runtime stays"
        );
        assert!(registry.remove(&b));
        assert!(
            registry.is_local_active(),
            "removal falls back to the device"
        );
        assert!(registry.remote(&b).is_none());
        assert!(registry.active_remote().is_none());
        assert!(registry.validate().is_ok());

        // Re-pairing the same server keeps one entry and the operator's name.
        assert!(registry.rename(&a, "  dev box  "));
        assert_eq!(
            registry.remote(&a).map(RegisteredRuntime::display_label),
            Some("dev box".to_string())
        );
        let rejoined = registry.upsert(second_record("server-a"), 3_000);
        assert_eq!(rejoined, a);
        assert_eq!(registry.runtimes.len(), 1);
        assert_eq!(
            registry.remote(&a).map(RegisteredRuntime::display_label),
            Some("dev box".to_string()),
            "a re-pair keeps the operator's rename"
        );

        // Clearing the name falls back to the published one, then the address.
        assert!(registry.rename(&a, "   "));
        assert_eq!(
            registry.remote(&a).map(RegisteredRuntime::display_label),
            Some("vibex.example.com".to_string())
        );
    }

    /// The runtime's own name is what the list falls back to, and a peer that
    /// stops reporting one must not erase a name already learned.
    #[test]
    fn a_published_runtime_name_is_observed_and_never_erased_by_an_empty_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DesktopRuntimeRegistryStore::new(dir.path());
        let mut registry = DesktopRuntimeRegistry::default();
        let id = registry.upsert(second_record("server-name"), 1_000);
        assert_eq!(
            registry.remote(&id).map(RegisteredRuntime::display_label),
            Some("vibex.example.com".to_string()),
            "without a published name the address is the label"
        );

        let runtime = registry.remote_mut(&id).expect("runtime");
        assert!(runtime.observe_server_display_name("  dev  "));
        assert!(
            !runtime.observe_server_display_name("dev"),
            "an unchanged name is not a new observation"
        );
        assert_eq!(runtime.display_label(), "dev");
        store.save(&registry).expect("save");
        assert_eq!(
            store
                .load()
                .and_then(|loaded| loaded.remote(&id).map(RegisteredRuntime::display_label)),
            Some("dev".to_string()),
            "the published name is persisted with the registry"
        );

        let runtime = registry.remote_mut(&id).expect("runtime");
        assert!(!runtime.observe_server_display_name(""));
        assert!(!runtime.observe_server_display_name("   "));
        assert_eq!(
            runtime.display_label(),
            "dev",
            "a peer that reports no name must not erase one"
        );

        // The operator's local rename still wins over the published name, so a
        // pet name survives a reconnect.
        assert!(registry.rename(&id, "my dev box"));
        assert_eq!(
            registry.remote(&id).map(RegisteredRuntime::display_label),
            Some("my dev box".to_string())
        );
    }

    #[test]
    fn runtime_display_name_prefers_override_then_published_then_address() {
        assert_eq!(
            vibex_remote_client::runtime_display_name(
                Some("mine"),
                Some("published"),
                "https://host.example:8787",
                "server-id"
            ),
            "mine"
        );
        assert_eq!(
            vibex_remote_client::runtime_display_name(
                None,
                Some("published"),
                "https://host.example:8787",
                "server-id"
            ),
            "published"
        );
        assert_eq!(
            vibex_remote_client::runtime_display_name(
                None,
                None,
                "https://host.example:8787",
                "server-id"
            ),
            "host.example"
        );
        // A relay-only credential still gets a stable, bounded label.
        let long = "s".repeat(vibex_remote_client::RUNTIME_DISPLAY_NAME_MAX_CHARS + 20);
        let label =
            vibex_remote_client::runtime_display_name(None, None, "not a url", long.as_str());
        assert_eq!(
            label.chars().count(),
            vibex_remote_client::RUNTIME_DISPLAY_NAME_MAX_CHARS
        );
    }

    #[test]
    fn a_runtime_kind_survives_a_round_trip_and_is_never_erased_by_unknown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DesktopRuntimeRegistryStore::new(dir.path());
        let mut registry = DesktopRuntimeRegistry::default();
        let id = registry.upsert(second_record("server-a"), 1_000);

        // A version 1 credential never said what the peer was.
        assert_eq!(
            registry.remote(&id).map(RegisteredRuntime::server_kind),
            Some(vibex_core::RemoteServerKind::Unknown)
        );

        let runtime = registry.remote_mut(&id).expect("runtime");
        assert!(runtime.observe_server_kind(vibex_core::RemoteServerKind::Headless));
        assert!(
            !runtime.observe_server_kind(vibex_core::RemoteServerKind::Headless),
            "an unchanged kind is not a new observation"
        );
        store.save(&registry).expect("save");
        assert_eq!(
            store
                .load()
                .and_then(|loaded| loaded.remote(&id).map(RegisteredRuntime::server_kind)),
            Some(vibex_core::RemoteServerKind::Headless),
            "the kind is persisted with the registry"
        );

        // A peer that stops reporting a kind must not erase what was learned.
        let runtime = registry.remote_mut(&id).expect("runtime");
        assert!(!runtime.observe_server_kind(vibex_core::RemoteServerKind::Unknown));
        assert_eq!(
            runtime.server_kind(),
            vibex_core::RemoteServerKind::Headless
        );
        assert!(runtime.observe_server_kind(vibex_core::RemoteServerKind::Desktop));
        assert_eq!(runtime.server_kind(), vibex_core::RemoteServerKind::Desktop);
    }

    #[test]
    fn a_version_one_record_without_a_kind_still_migrates() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut credential = second_record("server-legacy");
        credential.server_kind = vibex_core::RemoteServerKind::Unknown;
        DesktopRemoteCredentialStore::new(dir.path())
            .save(&credential)
            .expect("save v1");

        let registry = DesktopRuntimeRegistryStore::new(dir.path()).load_or_migrate();
        assert_eq!(registry.active_runtime_id(), "server-legacy");
        assert_eq!(
            registry.active_remote().map(RegisteredRuntime::server_kind),
            Some(vibex_core::RemoteServerKind::Unknown),
            "an older peer keeps the generic label instead of being guessed at"
        );
    }

    #[test]
    fn client_config_pins_the_saved_server() {
        let (credential, _) = sample_record();
        let config = credential.client_config().expect("config");
        assert_eq!(config.base_url, "https://vibex.example.com");
        assert_eq!(config.client_id, DESKTOP_CLIENT_ID);
        assert_eq!(config.client_type, RemoteClientType::DesktopWeb);
        assert_eq!(config.expected_server_id, Some("server-test".to_string()));
        assert!(
            !config.allow_insecure_local_dev,
            "release builds never allow plain HTTP"
        );
        assert!(
            config.pinned_tls_certificate_der.is_none(),
            "a credential paired by address keeps using the system roots"
        );
    }

    #[test]
    fn stored_pin_reaches_both_the_transport_and_the_direct_candidate() {
        let (mut credential, _) = sample_record();
        credential.record.server_url = "https://192.168.1.10:8765".to_string();
        credential.pinned_tls_certificate_der = Some(base64_url(&certificate_envelope()));
        credential.validate().expect("pinned credential");

        let config = credential.client_config().expect("pinned config");
        assert!(config.pinned_tls_certificate_der.is_some());
        assert!(
            !config.allow_insecure_local_dev,
            "a pinned LAN route is still HTTPS-only in release builds"
        );
    }

    /// The pin is what makes a LAN runtime reachable at all, so it has to come
    /// back out of the credential file exactly as it went in.
    #[test]
    fn a_pinned_certificate_survives_the_credentials_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DesktopRemoteCredentialStore::new(dir.path());
        let (mut credential, _) = sample_record();
        credential.record.server_url = "https://192.168.1.10:8765".to_string();
        credential.pinned_tls_certificate_der = Some(base64_url(&certificate_envelope()));

        store.save(&credential).expect("save");
        let loaded = store.load().expect("loaded");
        assert_eq!(loaded, credential);
        assert!(
            loaded
                .client_config()
                .expect("loaded config")
                .pinned_tls_certificate_der
                .is_some(),
            "a reloaded credential still verifies its server against the pin"
        );
    }

    #[test]
    fn a_pin_without_local_https_is_rejected() {
        let (mut credential, _) = sample_record();
        credential.pinned_tls_certificate_der = Some(base64_url(&certificate_envelope()));
        let error = credential
            .validate()
            .expect_err("a pin must never be attached to a public host");
        assert_eq!(error.code, "remote_pinned_tls_route_invalid");
    }

    #[test]
    fn pairing_entries_are_classified_into_three_kinds() {
        use PairingEntryKind::*;
        for (entry, expected) in [
            ("vibex://pair#/code/abc", CodeLink),
            ("  #/code/abc  ", CodeLink),
            ("vibex://open/tailnet#/pair/eyJmb3Jt", Offer),
            ("vibex://open/self_hosted_relay#/pair/eyJmb3Jt", Offer),
            ("vibex://open/direct#/pair/eyJmb3Jt", Offer),
            ("  #/pair/eyJmb3Jt ", Offer),
            ("https://host/#/pair/offer", Offer),
            // A truncated link is still a link, so the reader hears that the
            // link is wrong instead of being asked for an address.
            ("vibex://pair", CodeLink),
            ("123-456-789", BareCode),
            ("https://192.168.1.10:8765", BareCode),
            ("", BareCode),
        ] {
            assert_eq!(PairingEntryKind::classify(entry), expected, "{entry:?}");
        }
        assert!(CodeLink.carries_address());
        assert!(Offer.carries_address());
        assert!(!BareCode.carries_address());
    }

    fn pairing_offer(
        direct: &[(vibex_core::RemotePairingTransport, &str)],
        relay: bool,
    ) -> vibex_core::RemotePairingOffer {
        use vibex_core::{
            RemoteActionClass, RemoteDevicePermissionLevel, RemotePairingCandidate,
            RemotePairingOfferSummary, RemotePairingTransport, RemoteProtocolVersionRange,
            RequestId,
        };
        let candidate = |transport, url: &str| RemotePairingCandidate {
            transport,
            url: url.to_string(),
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        };
        vibex_core::RemotePairingOffer {
            summary: RemotePairingOfferSummary {
                format_version: 1,
                protocol_range: RemoteProtocolVersionRange::v2(),
                server_id: "server-desktop".into(),
                server_identity_public_key: "server-public-key".into(),
                offer_id: RequestId::new(),
                expires_at_ms: vibex_core::unix_timestamp_ms() + 90_000,
                direct_candidates: direct
                    .iter()
                    .map(|(transport, url)| candidate(*transport, url))
                    .collect(),
                relay_candidate: relay.then(|| RemotePairingCandidate {
                    relay_room_id: Some(vibex_core::RelayRoomId::new()),
                    relay_pc_peer_id: Some(vibex_core::RelayPeerId::new()),
                    relay_pc_public_key: Some("relay-public-key".into()),
                    ..candidate(
                        RemotePairingTransport::SelfHostedRelay,
                        "https://relay.example.test",
                    )
                }),
                permission_level: RemoteDevicePermissionLevel::FullControl,
                granted_permissions: vec![RemoteActionClass::ReadProject],
                canceled: false,
                claimed_device_id: None,
            },
            one_time_challenge: "pairing-challenge-at-least-twenty-four-bytes".into(),
            pinned_tls_certificate_der: None,
        }
    }

    fn offer_link(path: &str, offer: &vibex_core::RemotePairingOffer) -> String {
        format!(
            "vibex://open/{path}#/pair/{}",
            base64_url(&serde_json::to_vec(offer).expect("offer json"))
        )
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    /// A Relay link selects the host's Relay candidate; an offer without one
    /// is refused before any request rather than falling back to a route the
    /// host did not choose.
    #[test]
    fn a_relay_link_needs_the_host_to_offer_a_relay_route() {
        use vibex_core::RemotePairingTransport::Tailnet;
        let offer = pairing_offer(&[(Tailnet, "https://desk.tailnet.test")], false);
        let error = block_on(claim_desktop_pairing_offer(
            offer_link("self_hosted_relay", &offer),
            false,
        ))
        .expect_err("no Relay candidate was offered");
        assert_eq!(error.code, "remote_pairing_entry_route_mismatch");
    }

    #[test]
    fn a_relay_route_is_kept_only_when_the_offer_pins_all_of_it() {
        use vibex_core::RemotePairingTransport::Tailnet;
        let offer = pairing_offer(&[(Tailnet, "https://desk.tailnet.test")], true);
        let relay = DesktopRemoteRelay::from_offer(&offer).expect("complete relay candidate");
        assert_eq!(relay.url, "https://relay.example.test");
        assert_eq!(relay.pc_public_key, "relay-public-key");

        let mut partial = offer.clone();
        if let Some(candidate) = partial.summary.relay_candidate.as_mut() {
            candidate.relay_pc_public_key = Some("  ".into());
        }
        assert!(DesktopRemoteRelay::from_offer(&partial).is_none());
        assert!(DesktopRemoteRelay::from_offer(&pairing_offer(&[], false)).is_none());
    }

    fn with_relay(mut credential: DesktopRemoteCredential, url: &str) -> DesktopRemoteCredential {
        credential.relay = Some(DesktopRemoteRelay {
            url: url.to_string(),
            room_id: vibex_core::RelayRoomId::new(),
            local_peer_id: vibex_core::RelayPeerId::new(),
            pc_peer_id: vibex_core::RelayPeerId::new(),
            pc_public_key: "relay-public-key".to_string(),
        });
        credential
    }

    /// A relay-only runtime's saved URL is the Relay origin, which is not a
    /// Remote v2 endpoint, so it must never be dialed as a Direct candidate.
    #[test]
    fn a_relay_only_credential_has_no_direct_candidate() {
        let (mut credential, _) = sample_record();
        credential.record.server_url = "https://relay.example.test".to_string();
        let credential = with_relay(credential, "https://relay.example.test");
        credential.validate().expect("relay-only credential");
        assert!(credential.is_relay_only());
        let config = credential.transport_config().expect("transport config");
        assert!(config.direct_candidates.is_empty());
        let relay = config.relay.expect("relay route");
        assert_eq!(relay.relay_url, "https://relay.example.test");
        assert_eq!(relay.pc_public_key.as_deref(), Some("relay-public-key"));
    }

    /// A runtime paired over Direct or Tailnet keeps that address first and
    /// its Relay as the fallback route.
    #[test]
    fn a_direct_credential_keeps_its_relay_as_a_fallback() {
        let (credential, _) = sample_record();
        let credential = with_relay(credential, "https://relay.example.test");
        assert!(!credential.is_relay_only());
        let config = credential.transport_config().expect("transport config");
        assert_eq!(config.direct_candidates.len(), 1);
        assert_eq!(config.direct_candidates[0].url, "https://vibex.example.com");
        assert!(config.relay.is_some());

        let (plain, _) = sample_record();
        let config = plain.transport_config().expect("transport config");
        assert_eq!(config.direct_candidates.len(), 1);
        assert!(config.relay.is_none());
    }

    #[test]
    fn a_relay_route_without_a_host_key_is_rejected() {
        let (credential, _) = sample_record();
        let mut credential = with_relay(credential, "https://relay.example.test");
        if let Some(relay) = credential.relay.as_mut() {
            relay.pc_public_key = " ".to_string();
        }
        assert_eq!(
            credential.validate().unwrap_err().code,
            "desktop_remote_relay_invalid"
        );
    }

    /// The Relay field is additive: a record written before it existed reads
    /// back unchanged, and a record without a Relay never writes the key, so
    /// an older build can still read it.
    #[test]
    fn the_relay_field_is_optional_on_disk() {
        let (credential, _) = sample_record();
        let json = serde_json::to_value(&credential).expect("encode");
        assert!(
            json.get("relay").is_none(),
            "an absent Relay must not be serialized"
        );
        let decoded: DesktopRemoteCredential = serde_json::from_value(json).expect("decode");
        assert_eq!(decoded, credential);

        let relayed = with_relay(credential, "https://relay.example.test");
        let json = serde_json::to_value(&relayed).expect("encode");
        assert!(json.get("relay").is_some());
        let decoded: DesktopRemoteCredential = serde_json::from_value(json).expect("decode");
        assert_eq!(decoded, relayed);
    }

    /// The built-in Relay is the same origin for every user, so it is never
    /// shown as the peer's address or used as its name.
    #[test]
    fn the_official_relay_origin_is_never_a_host_label() {
        let official = vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN;
        let (mut credential, _) = sample_record();
        credential.record.server_url = official.to_string();
        let credential = with_relay(credential, official);
        assert_eq!(credential.address_label(), None);
        let runtime = RegisteredRuntime {
            id: credential.expected_server_id.clone(),
            display_name: None,
            credential,
            added_at_ms: 0,
            last_connected_at_ms: None,
            auto_connect: true,
            trust_tier: vibex_core::PeerTrustTier::SameOwner,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
        };
        assert_eq!(runtime.display_label(), "server-test");

        let (mut credential, _) = sample_record();
        credential.record.server_url = "https://relay.example.test".to_string();
        let credential = with_relay(credential, "https://relay.example.test");
        assert_eq!(
            credential.address_label(),
            Some("https://relay.example.test"),
            "a self-hosted Relay is the user's own server and stays visible"
        );
    }

    #[test]
    fn runtime_registry_migrates_legacy_official_relay_origin_on_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DesktopRuntimeRegistryStore::new(dir.path());
        let (mut credential, _) = sample_record();
        credential.record.server_url = "https://relay.peatboy.com".to_string();
        let credential = with_relay(credential, "https://relay.peatboy.com");
        let mut registry = DesktopRuntimeRegistry::default();
        let id = registry.upsert(credential, 100);
        store.save(&registry).expect("save registry");

        let loaded = store.load_or_migrate();
        let migrated = loaded.remote(&id).expect("migrated runtime");
        assert_eq!(
            migrated.credential.record.server_url,
            vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN
        );
        assert_eq!(
            migrated
                .credential
                .relay
                .as_ref()
                .map(|relay| relay.url.as_str()),
            Some(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN)
        );
        let persisted = std::fs::read_to_string(store.path()).expect("read registry");
        assert!(persisted.contains(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN));
        assert!(!persisted.contains("https://relay.peatboy.com"));
    }

    #[test]
    fn auto_connect_defaults_to_true_for_legacy_json_and_persists_override() {
        let (credential, _) = sample_record();
        let mut registry = DesktopRuntimeRegistry::default();
        let id = registry.upsert(credential, 100);
        assert!(registry.remote(&id).expect("inserted").auto_connect);

        let mut value = serde_json::to_value(&registry).expect("serialize registry");
        value["runtimes"][0]
            .as_object_mut()
            .expect("runtime object")
            .remove("autoConnect");
        let parsed: DesktopRuntimeRegistry =
            serde_json::from_value(value).expect("legacy json without autoConnect parses");
        assert!(
            parsed.remote(&id).expect("parsed").auto_connect,
            "legacy entries without autoConnect must default to true"
        );

        assert!(registry.set_auto_connect(&id, false));
        assert!(!registry.set_auto_connect(&id, false));
        let roundtrip: DesktopRuntimeRegistry =
            serde_json::from_slice(&serde_json::to_vec(&registry).expect("encode"))
                .expect("decode");
        assert!(!roundtrip.remote(&id).expect("roundtrip").auto_connect);
    }

    /// The link's transport has to name a candidate the host actually offered;
    /// it can select a route but never invent one.
    #[test]
    fn an_offer_link_cannot_select_a_transport_the_host_did_not_offer() {
        use vibex_core::RemotePairingTransport::Tailnet;
        let offer = pairing_offer(&[(Tailnet, "https://desk.tailnet.test")], false);
        let error = block_on(claim_desktop_pairing_offer(
            offer_link("direct", &offer),
            false,
        ))
        .expect_err("no Direct candidate was offered");
        assert_eq!(error.code, "remote_pairing_entry_route_mismatch");

        let error = block_on(claim_desktop_pairing_offer(
            offer_link("carrier_pigeon", &offer),
            false,
        ))
        .expect_err("unknown transports are rejected");
        assert_eq!(error.code, "remote_pairing_entry_invalid");
    }

    #[test]
    fn an_expired_or_tampered_offer_is_rejected_before_any_request() {
        use vibex_core::RemotePairingTransport::Tailnet;
        let mut expired = pairing_offer(&[(Tailnet, "https://desk.tailnet.test")], false);
        expired.summary.expires_at_ms = 1;
        let error = block_on(claim_desktop_pairing_offer(
            offer_link("tailnet", &expired),
            false,
        ))
        .expect_err("expired offers are rejected");
        assert_eq!(error.code, "remote_pairing_offer_expired");

        let error = block_on(claim_desktop_pairing_offer(
            "vibex://open/tailnet#/pair/not+base64".to_string(),
            false,
        ))
        .expect_err("malformed payloads are rejected");
        assert_eq!(error.code, "remote_pairing_fragment_invalid");
    }

    /// A minimal DER envelope: the transport only decodes and pins it, the TLS
    /// stack is what validates the certificate itself.
    fn certificate_envelope() -> Vec<u8> {
        let mut certificate = vec![0x30, 0x82, 0x01, 0x00];
        certificate.extend(std::iter::repeat_n(0x41_u8, 252));
        certificate
    }

    fn base64_url(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    #[test]
    fn write_private_sets_0700_missing_parents_0600_files_handles_concurrency_and_cleans_up() {
        let root = tempfile::tempdir().expect("tempdir");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o755))
                .expect("chmod root 0755");
        }

        let nested_home = root.path().join("private-home").join("nested");
        let store = DesktopRemoteCredentialStore::new(&nested_home);
        let (credential, _) = sample_record();
        store.save(&credential).expect("save into nested home");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(root.path())
                    .expect("root meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o755,
                "pre-existing ancestor directory permissions must not be tightened"
            );
            assert_eq!(
                std::fs::metadata(root.path().join("private-home"))
                    .expect("private-home meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700,
                "newly created parent directories must have 0700 mode"
            );
            assert_eq!(
                std::fs::metadata(&nested_home)
                    .expect("nested meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700,
                "newly created leaf parent directory must have 0700 mode"
            );
            assert_eq!(
                std::fs::metadata(store.path())
                    .expect("credential meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "written credential file must have 0600 mode"
            );
        }

        // Concurrent saves across threads must succeed cleanly with zero temp leftovers.
        let mut handles = Vec::new();
        for idx in 0..4 {
            let home_clone = nested_home.clone();
            handles.push(std::thread::spawn(move || {
                let thread_store = DesktopRemoteCredentialStore::new(&home_clone);
                for step in 0..10 {
                    let record = second_record(&format!("server-{idx}-{step}"));
                    thread_store.save(&record).expect("concurrent save");
                }
            }));
        }
        for handle in handles {
            handle.join().expect("writer thread");
        }
        assert!(store.load().is_some());

        // Rename failure onto a non-empty directory must return Err and leave zero temp files.
        let blocking_dir = root.path().join("blocked-target.json");
        std::fs::create_dir_all(&blocking_dir).expect("create blocking dir");
        std::fs::write(blocking_dir.join("child"), b"busy").expect("populate blocking dir");
        assert!(write_private(&blocking_dir, b"{}").is_err());

        for dir in [&nested_home, root.path()] {
            for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                assert!(
                    !name.contains(".tmp"),
                    "unexpected leftover temp file in {}: {name}",
                    dir.display()
                );
            }
        }
    }

    #[test]
    fn credential_and_registry_stores_reject_symlinks_and_oversized_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cred_store = DesktopRemoteCredentialStore::new(dir.path());
        let reg_store = DesktopRuntimeRegistryStore::new(dir.path());

        // Oversized credential and registry files (> 2 MiB) are rejected before allocation.
        let oversized_cred = std::fs::File::create(cred_store.path()).expect("create oversized");
        oversized_cred
            .set_len(MAX_REMOTE_REGISTRY_BYTES + 1)
            .expect("extend credential");
        drop(oversized_cred);
        assert!(cred_store.load().is_none());

        let oversized_reg = std::fs::File::create(reg_store.path()).expect("create oversized reg");
        oversized_reg
            .set_len(MAX_REMOTE_REGISTRY_BYTES + 1)
            .expect("extend registry");
        drop(oversized_reg);
        assert!(reg_store.load().is_none());

        #[cfg(unix)]
        {
            std::fs::remove_file(cred_store.path()).expect("remove oversized cred");
            std::fs::remove_file(reg_store.path()).expect("remove oversized reg");

            let (credential, _) = sample_record();
            let real_cred = dir.path().join("real-cred.json");
            std::fs::write(
                &real_cred,
                serde_json::to_vec(&credential).expect("encode cred"),
            )
            .expect("write real cred");
            std::os::unix::fs::symlink(&real_cred, cred_store.path()).expect("symlink cred");
            assert!(
                cred_store.load().is_none(),
                "symlinked credential file must be rejected"
            );

            let mut registry = DesktopRuntimeRegistry::default();
            let id = registry.upsert(second_record("server-link"), 100);
            registry.set_active(&id);
            let real_reg = dir.path().join("real-reg.json");
            std::fs::write(
                &real_reg,
                serde_json::to_vec(&registry).expect("encode registry"),
            )
            .expect("write real reg");
            std::os::unix::fs::symlink(&real_reg, reg_store.path()).expect("symlink reg");
            assert!(
                reg_store.load().is_none(),
                "symlinked runtime registry file must be rejected"
            );
        }
    }

    #[test]
    fn upsert_relay_only_preserves_existing_loopback_direct_ssh_route_and_pin() {
        let mut registry = DesktopRuntimeRegistry::default();
        let (mut ssh_cred, _) = sample_record();
        ssh_cred.expected_server_id = "srv-dev".to_string();
        ssh_cred.record.server_url = "https://127.0.0.1:43883".to_string();
        ssh_cred.pinned_tls_certificate_der = Some(base64_url(&certificate_envelope()));
        ssh_cred.relay = None;

        registry.upsert(ssh_cred.clone(), 1_000);

        let (mut relay_cred, _) = sample_record();
        relay_cred.expected_server_id = "srv-dev".to_string();
        relay_cred.record.server_url = vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string();
        relay_cred.pinned_tls_certificate_der = None;
        relay_cred.relay = Some(DesktopRemoteRelay {
            url: vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string(),
            room_id: vibex_core::RelayRoomId::new(),
            local_peer_id: vibex_core::RelayPeerId::new(),
            pc_peer_id: vibex_core::RelayPeerId::new(),
            pc_public_key: "host-relay-pub".to_string(),
        });
        assert!(relay_cred.is_relay_only());

        registry.upsert(relay_cred.clone(), 2_000);

        let merged = &registry.remote("srv-dev").expect("runtime").credential;
        assert!(
            !merged.is_relay_only(),
            "loopback SSH runtime must not become relay-only when relay pairing arrives"
        );
        assert_eq!(merged.record.server_url, "https://127.0.0.1:43883");
        assert_eq!(
            merged.pinned_tls_certificate_der,
            ssh_cred.pinned_tls_certificate_der
        );
        assert_eq!(merged.record.auth, relay_cred.record.auth);
        assert_eq!(merged.relay, relay_cred.relay);

        let transport = merged
            .transport_config()
            .expect("merged SSH direct + Relay fallback credential must validate");
        assert_eq!(transport.direct_candidates.len(), 1);
        assert_eq!(
            transport.direct_candidates[0].url,
            "https://127.0.0.1:43883"
        );
        assert!(transport.direct_candidates[0].tls_certificate_der.is_some());
        let relay_cfg = transport.relay.expect("relay fallback preserved");
        assert_eq!(
            relay_cfg.relay_url,
            vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN
        );
        assert!(
            relay_cfg.remote.pinned_tls_certificate_der.is_none(),
            "relay fallback transport must not inherit the direct loopback TLS pin"
        );
    }

    #[test]
    fn sanitize_pairing_device_display_name_trims_bounds_and_falls_back() {
        assert_eq!(
            sanitize_pairing_device_display_name(Some("  dev-home\n ")),
            "dev-home"
        );
        assert_eq!(
            sanitize_pairing_device_display_name(Some("   ")),
            "Vibex Desktop"
        );
        assert_eq!(sanitize_pairing_device_display_name(None), "Vibex Desktop");
        let long = "a".repeat(200);
        assert_eq!(
            sanitize_pairing_device_display_name(Some(&long))
                .chars()
                .count(),
            128
        );
    }
}
