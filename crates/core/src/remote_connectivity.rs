//! Shared remote connectivity publication and local-clients snapshot contracts.
//!
//! These DTOs describe the publication methods (Tailscale Serve, Direct HTTPS,
//! Official/Self-Hosted Relay) and same-machine local client listener owned by
//! `DesktopRuntime`'s `RemoteConnectivityController`. Keeping them in
//! `vibex-core` lets both native and Remote v2 clients render and drive the
//! full Device Pairing & Remote Access surface.

use std::fmt;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::{RelayProtocolVersion, RelayTrafficQuotaStatus, RequestId};

pub const REMOTE_CONNECTIVITY_SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteConnectivityMethod {
    TailscaleServe,
    Direct,
    SelfHostedRelay,
}

impl RemoteConnectivityMethod {
    pub const ALL: [Self; 3] = [Self::TailscaleServe, Self::Direct, Self::SelfHostedRelay];

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::TailscaleServe => "tailscale_serve",
            Self::Direct => "direct",
            Self::SelfHostedRelay => "self_hosted_relay",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteMethodState {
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
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRecoveryAction {
    #[default]
    None,
    Retry,
    ConfirmPort,
    RepairRoute,
    Configure,
    ManualCommand,
    RePair,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRouteOwnership {
    #[default]
    None,
    DesktopCreated,
    External,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMethodSnapshot {
    pub method: RemoteConnectivityMethod,
    pub desired_enabled: bool,
    pub state: RemoteMethodState,
    pub origin: Option<String>,
    pub https_port: Option<u16>,
    pub candidate_available: bool,
    pub last_validated_at_ms: Option<i64>,
    pub ownership: RemoteRouteOwnership,
    pub error_code: Option<String>,
    pub recovery_action: RemoteRecoveryAction,
}

impl fmt::Debug for RemoteMethodSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteMethodSnapshot")
            .field("method", &self.method)
            .field("desired_enabled", &self.desired_enabled)
            .field("state", &self.state)
            .field("origin", &self.origin)
            .field("https_port", &self.https_port)
            .field("candidate_available", &self.candidate_available)
            .field("last_validated_at_ms", &self.last_validated_at_ms)
            .field("ownership", &self.ownership)
            .field("error_code", &self.error_code)
            .field("recovery_action", &self.recovery_action)
            .finish()
    }
}

/// State of the loopback listener that serves clients on this machine.
///
/// `enabled` is the stored intent and `listening` is what actually happened, so
/// a port conflict reads as "requested but not listening" instead of a switch
/// that silently does nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalClientsSnapshot {
    pub enabled: bool,
    pub listening: bool,
    /// Where the local Gateway is bound. It is the loopback address when only
    /// same-machine clients are allowed, and the wildcard address when
    /// local-network pairing has widened it.
    pub bound_addr: Option<SocketAddr>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectivitySnapshot {
    pub schema_version: u16,
    pub desired_enabled: bool,
    pub running: bool,
    pub generation: u64,
    pub methods: Vec<RemoteMethodSnapshot>,
    pub active_route: Option<RemoteConnectivityMethod>,
    pub last_successful_pairing_entry: Option<RemoteConnectivityMethod>,
    pub direct_route_count: usize,
    pub relay_connected: bool,
    pub gateway_running: bool,
    pub gateway_bound_addr: Option<SocketAddr>,
    /// Same-machine client access, which is independent of every remote method
    /// above and reports separately so a settings surface can offer it without
    /// implying the desktop is reachable from outside this machine.
    pub local_clients: LocalClientsSnapshot,
}

impl fmt::Debug for RemoteConnectivitySnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteConnectivitySnapshot")
            .field("schema_version", &self.schema_version)
            .field("desired_enabled", &self.desired_enabled)
            .field("running", &self.running)
            .field("generation", &self.generation)
            .field("methods", &self.methods)
            .field("active_route", &self.active_route)
            .field(
                "last_successful_pairing_entry",
                &self.last_successful_pairing_entry,
            )
            .field("direct_route_count", &self.direct_route_count)
            .field("relay_connected", &self.relay_connected)
            .field("gateway_running", &self.gateway_running)
            .field("gateway_bound_addr", &self.gateway_bound_addr)
            .field("local_clients", &self.local_clients)
            .finish()
    }
}

impl RemoteConnectivitySnapshot {
    pub fn method(&self, method: RemoteConnectivityMethod) -> Option<&RemoteMethodSnapshot> {
        self.methods.iter().find(|item| item.method == method)
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPublicationFeatures {
    pub pc_websocket: bool,
    pub device_websocket: bool,
    pub websocket_frames: bool,
    pub http_pair_bridge: bool,
    #[serde(default = "default_true")]
    pub phone_live_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPublicationInfo {
    pub protocol_version: RelayProtocolVersion,
    pub features: RelayPublicationFeatures,
    #[serde(default)]
    pub traffic_quota: RelayTrafficQuotaStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectivityEnableRequest {
    pub method: RemoteConnectivityMethod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https_port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectivityClaimedEntryRequest {
    pub offer_id: RequestId,
    pub method: RemoteConnectivityMethod,
}
