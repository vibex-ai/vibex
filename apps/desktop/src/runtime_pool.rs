//! Concurrent multi-instance remote runtime connection pool.
//!
//! Keeps multiple remote runtimes (SSH, WSL, Direct/Relay) connected in the
//! background simultaneously so switching focal authorities is instant (`O(1)`)
//! without tearing down tunnels or dropping WebSocket connections.
//!
//! Key guarantees:
//! - Loopback SSH ports never collide across concurrent SSH profiles: when a
//!   profile's preferred `local_tunnel_port` is already in use, the pool
//!   allocates a fresh ephemeral loopback port and rewrites the credential URL
//!   in memory only (never mutating disk profiles or pinned server identity).
//! - Startup background auto-connect respects `MAX_AUTO_CONNECT_REMOTES` and
//!   never pops modal dialogs for SSH remote-home conflicts: when
//!   `RemoteHomeConflictPolicy::Ask` encounters a locked remote home in the
//!   background, the slot transitions silently to `NeedsAttention`.
//! - Dropping a slot or the pool releases loopback port reservations, cancels
//!   background tasks, and drops owned `TunnelProcess` / `WslKeepalive` child
//!   handles cleanly.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use gpui::Task;
use vibex_backend::BackendResult;
use vibex_remote_client::WebRemoteBackend;

use crate::remote_client::{DesktopRemoteCredential, LOCAL_RUNTIME_ID, RegisteredRuntime};
use crate::ssh_connection::profile::SshConnectionProfile;
use crate::ssh_connection::supervisor::RemoteHomeInspection;
use crate::ssh_connection::tunnel::{TunnelError, TunnelProcess, TunnelSpec, select_local_port};
use crate::ssh_connection::wsl::WslKeepalive;

/// Maximum number of remote instances auto-connected concurrently on startup
/// so low-memory machines never exhaust file descriptors or bandwidth.
pub const MAX_AUTO_CONNECT_REMOTES: usize = 8;

/// Exponential backoff ladder (seconds) for unexpected disconnects.
pub const RECONNECT_BACKOFF_SECS: &[u64] = &[2, 5, 10, 30, 60];

/// A paired remote runtime driving either the focal workbench or a background
/// connection pool slot.
#[derive(Clone)]
pub struct DesktopRemoteClient {
    pub runtime_id: String,
    pub credential: DesktopRemoteCredential,
    pub backend: Arc<WebRemoteBackend>,
}

impl DesktopRemoteClient {
    /// Builds the backend from the credential and verifies the handshake.
    pub async fn start(
        runtime_id: String,
        credential: DesktopRemoteCredential,
    ) -> BackendResult<Self> {
        let backend = credential.backend()?;
        backend.connect().await?;
        Ok(Self {
            runtime_id,
            credential,
            backend,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteRuntimeKind {
    Ssh,
    Wsl,
    DirectOrRelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeRouteBadge {
    Ssh,
    Wsl,
    LocalNetwork,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeAttentionReason {
    RemoteHomeConflict {
        inspection: Option<RemoteHomeInspection>,
        upgrade_required: bool,
    },
    AuthRequired,
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeConnectionState {
    Connecting { stage: String },
    Online { route: RuntimeRouteBadge },
    Reconnecting { attempt: u32, next_retry_at_ms: i64 },
    NeedsAttention { reason: RuntimeAttentionReason },
    Offline { last_error: Option<String> },
    Paused,
}

impl RuntimeConnectionState {
    pub fn is_online(&self) -> bool {
        matches!(self, Self::Online { .. })
    }

    pub fn is_connecting_or_reconnecting(&self) -> bool {
        matches!(self, Self::Connecting { .. } | Self::Reconnecting { .. })
    }

    pub fn is_paused(&self) -> bool {
        matches!(self, Self::Paused)
    }

    pub fn can_reconnect(&self) -> bool {
        matches!(
            self,
            Self::Offline { .. } | Self::Paused | Self::NeedsAttention { .. }
        )
    }
}

pub struct ManagedSshTunnel {
    pub process: TunnelProcess,
    pub spec: TunnelSpec,
    pub actual_local_port: u16,
    pub generation: u64,
    pub watchdog_task: Option<Task<()>>,
}

pub struct ManagedRemoteRuntime {
    pub runtime_id: String,
    pub kind: RemoteRuntimeKind,
    pub state: RuntimeConnectionState,
    pub generation: u64,
    pub client: Option<DesktopRemoteClient>,
    pub ssh_tunnel: Option<ManagedSshTunnel>,
    pub wsl_keepalive: Option<WslKeepalive>,
    pub wsl_watchdog_task: Option<Task<()>>,
    pub connect_task: Option<Task<()>>,
    pub sidebar_pump_task: Option<Task<()>>,
    pub reconnect_task: Option<Task<()>>,
    pub last_online_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub reconnect_attempt: u32,
}

impl ManagedRemoteRuntime {
    fn new(runtime_id: String, kind: RemoteRuntimeKind, state: RuntimeConnectionState) -> Self {
        Self {
            runtime_id,
            kind,
            state,
            generation: 0,
            client: None,
            ssh_tunnel: None,
            wsl_keepalive: None,
            wsl_watchdog_task: None,
            connect_task: None,
            sidebar_pump_task: None,
            reconnect_task: None,
            last_online_at_ms: None,
            last_error: None,
            reconnect_attempt: 0,
        }
    }
}

/// Manages concurrent background connections and loopback port reservations for
/// all registered remote runtimes.
#[derive(Default)]
pub struct RuntimeConnectionPool {
    remotes: BTreeMap<String, ManagedRemoteRuntime>,
    allocated_loopback_ports: BTreeMap<u16, String>,
    peer_pool: Arc<crate::peer_pool_adapter::DesktopPeerPool>,
}

impl RuntimeConnectionPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn peer_pool(&self) -> Arc<crate::peer_pool_adapter::DesktopPeerPool> {
        Arc::clone(&self.peer_pool)
    }

    pub fn slot(&self, runtime_id: &str) -> Option<&ManagedRemoteRuntime> {
        self.remotes.get(runtime_id)
    }

    pub fn slot_mut(&mut self, runtime_id: &str) -> Option<&mut ManagedRemoteRuntime> {
        self.remotes.get_mut(runtime_id)
    }

    pub fn state(&self, runtime_id: &str) -> Option<&RuntimeConnectionState> {
        self.remotes.get(runtime_id).map(|slot| &slot.state)
    }

    pub fn online_client(&self, runtime_id: &str) -> Option<DesktopRemoteClient> {
        self.remotes
            .get(runtime_id)
            .filter(|slot| slot.state.is_online())
            .and_then(|slot| slot.client.clone())
    }

    pub fn has_online_client(&self, runtime_id: &str) -> bool {
        self.remotes
            .get(runtime_id)
            .is_some_and(|slot| slot.client.is_some() && slot.state.is_online())
    }

    pub fn online_count(&self) -> usize {
        self.remotes
            .values()
            .filter(|slot| slot.state.is_online() && slot.client.is_some())
            .count()
    }

    pub fn online_clients(&self) -> Vec<(String, DesktopRemoteClient)> {
        self.remotes
            .iter()
            .filter_map(|(id, slot)| {
                slot.state
                    .is_online()
                    .then(|| slot.client.clone().map(|c| (id.clone(), c)))
                    .flatten()
            })
            .collect()
    }

    pub fn reconnecting_runtime_ids(&self) -> Vec<String> {
        self.remotes
            .iter()
            .filter(|(_, slot)| {
                matches!(
                    slot.state,
                    RuntimeConnectionState::Reconnecting { .. }
                        | RuntimeConnectionState::Offline { .. }
                )
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn reset_reconnect_backoff(&mut self, runtime_id: &str) {
        if let Some(slot) = self.remotes.get_mut(runtime_id) {
            slot.reconnect_attempt = 0;
            slot.reconnect_task = None;
        }
    }

    pub fn pending_home_conflict(
        &self,
        runtime_id: &str,
    ) -> Option<(Option<RemoteHomeInspection>, bool)> {
        match self.state(runtime_id) {
            Some(RuntimeConnectionState::NeedsAttention {
                reason:
                    RuntimeAttentionReason::RemoteHomeConflict {
                        inspection,
                        upgrade_required,
                    },
            }) => Some((inspection.clone(), *upgrade_required)),
            _ => None,
        }
    }

    pub fn last_online_at_ms(&self, runtime_id: &str) -> Option<i64> {
        self.remotes
            .get(runtime_id)
            .and_then(|slot| slot.last_online_at_ms)
    }

    pub fn generation(&self, runtime_id: &str) -> u64 {
        self.remotes
            .get(runtime_id)
            .map(|slot| slot.generation)
            .unwrap_or(0)
    }

    pub fn bump_generation(&mut self, runtime_id: &str, kind: RemoteRuntimeKind) -> u64 {
        let slot = self.ensure_slot(runtime_id, kind);
        slot.generation = slot.generation.wrapping_add(1);
        slot.generation
    }

    fn ensure_slot(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
    ) -> &mut ManagedRemoteRuntime {
        let slot = self
            .remotes
            .entry(runtime_id.to_string())
            .or_insert_with(|| {
                ManagedRemoteRuntime::new(
                    runtime_id.to_string(),
                    kind,
                    RuntimeConnectionState::Offline { last_error: None },
                )
            });
        slot.kind = kind;
        slot
    }

    /// Allocates a collision-free loopback port for `runtime_id`.
    ///
    /// Uses `preferred_port` when it is non-zero, unreserved by any other
    /// pooled runtime, and bindable on `127.0.0.1`; otherwise selects a fresh
    /// ephemeral loopback port.
    pub fn allocate_loopback_port(
        &mut self,
        runtime_id: &str,
        preferred_port: u16,
    ) -> Result<u16, TunnelError> {
        self.release_loopback_port(runtime_id);

        if preferred_port != 0
            && !self.allocated_loopback_ports.contains_key(&preferred_port)
            && TcpListener::bind((Ipv4Addr::LOCALHOST, preferred_port)).is_ok()
        {
            self.allocated_loopback_ports
                .insert(preferred_port, runtime_id.to_string());
            return Ok(preferred_port);
        }

        for _ in 0..16 {
            let candidate = select_local_port(0, 1)?;
            if let std::collections::btree_map::Entry::Vacant(entry) =
                self.allocated_loopback_ports.entry(candidate)
            {
                entry.insert(runtime_id.to_string());
                return Ok(candidate);
            }
        }

        select_local_port(0, 1).inspect(|&port| {
            self.allocated_loopback_ports
                .insert(port, runtime_id.to_string());
        })
    }

    /// Records a port already bound by an externally spawned tunnel (e.g.
    /// provisioning worker) so subsequent pool entries never pick it.
    pub fn reserve_external_port(&mut self, runtime_id: &str, port: u16) {
        if port == 0 {
            return;
        }
        self.release_loopback_port(runtime_id);
        self.allocated_loopback_ports
            .insert(port, runtime_id.to_string());
    }

    pub fn release_loopback_port(&mut self, runtime_id: &str) {
        self.allocated_loopback_ports
            .retain(|_, owner| owner != runtime_id);
    }

    pub fn allocated_port_for(&self, runtime_id: &str) -> Option<u16> {
        self.allocated_loopback_ports
            .iter()
            .find_map(|(port, owner)| (owner == runtime_id).then_some(*port))
    }

    pub fn mark_connecting(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        stage: impl Into<String>,
    ) -> u64 {
        let slot = self.ensure_slot(runtime_id, kind);
        slot.generation = slot.generation.wrapping_add(1);
        slot.reconnect_task = None;
        slot.state = RuntimeConnectionState::Connecting {
            stage: stage.into(),
        };
        slot.generation
    }

    pub fn set_connect_task(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        task: Option<Task<()>>,
    ) {
        let slot = self.ensure_slot(runtime_id, kind);
        slot.connect_task = task;
    }

    pub fn set_sidebar_pump_task(&mut self, runtime_id: &str, task: Option<Task<()>>) {
        if let Some(slot) = self.remotes.get_mut(runtime_id) {
            slot.sidebar_pump_task = task;
        }
    }

    pub fn set_reconnect_task(&mut self, runtime_id: &str, task: Option<Task<()>>) {
        if let Some(slot) = self.remotes.get_mut(runtime_id) {
            slot.reconnect_task = task;
        }
    }

    pub fn install_ssh_tunnel(
        &mut self,
        runtime_id: &str,
        process: TunnelProcess,
        spec: TunnelSpec,
        watchdog_task: Option<Task<()>>,
    ) -> u64 {
        let port = spec.local_port;
        self.reserve_external_port(runtime_id, port);
        let slot = self.ensure_slot(runtime_id, RemoteRuntimeKind::Ssh);
        let next_gen = slot
            .ssh_tunnel
            .as_ref()
            .map(|t| t.generation.wrapping_add(1))
            .unwrap_or(1);
        slot.ssh_tunnel = Some(ManagedSshTunnel {
            process,
            spec,
            actual_local_port: port,
            generation: next_gen,
            watchdog_task,
        });
        next_gen
    }

    pub fn set_ssh_tunnel_watchdog(&mut self, runtime_id: &str, task: Option<Task<()>>) {
        if let Some(tunnel) = self
            .remotes
            .get_mut(runtime_id)
            .and_then(|slot| slot.ssh_tunnel.as_mut())
        {
            tunnel.watchdog_task = task;
        }
    }

    /// Returns the live local forward port if this runtime owns a running SSH
    /// tunnel reaching `profile`'s destination and remote port.
    pub fn live_ssh_tunnel_port_for_profile(
        &mut self,
        runtime_id: &str,
        profile: &SshConnectionProfile,
    ) -> Option<u16> {
        let slot = self.remotes.get_mut(runtime_id)?;
        let tunnel = slot.ssh_tunnel.as_mut()?;
        if tunnel.process.try_wait().ok().flatten().is_some() {
            return None;
        }
        let dest = profile.ssh_destination();
        if tunnel.spec.remote_port == profile.remote_port
            && tunnel.spec.destination.host == dest.host
            && tunnel.spec.destination.user == dest.user
            && tunnel.spec.destination.port == dest.port
            && tunnel.spec.config_path == profile.ssh_config_path
        {
            Some(tunnel.actual_local_port)
        } else {
            None
        }
    }

    pub fn drop_ssh_tunnel(&mut self, runtime_id: &str) {
        if let Some(slot) = self.remotes.get_mut(runtime_id) {
            slot.ssh_tunnel = None;
        }
        self.release_loopback_port(runtime_id);
    }

    pub fn install_wsl_keepalive(
        &mut self,
        runtime_id: &str,
        keepalive: WslKeepalive,
        watchdog_task: Option<Task<()>>,
    ) {
        let slot = self.ensure_slot(runtime_id, RemoteRuntimeKind::Wsl);
        slot.wsl_keepalive = Some(keepalive);
        slot.wsl_watchdog_task = watchdog_task;
    }

    pub fn drop_wsl_keepalive(&mut self, runtime_id: &str) {
        if let Some(slot) = self.remotes.get_mut(runtime_id) {
            slot.wsl_keepalive = None;
            slot.wsl_watchdog_task = None;
        }
    }

    pub fn take_client(&mut self, runtime_id: &str) -> Option<DesktopRemoteClient> {
        self.remotes
            .get_mut(runtime_id)
            .and_then(|slot| slot.client.take())
    }

    pub fn install_online_client(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        route: RuntimeRouteBadge,
        client: DesktopRemoteClient,
        now_ms: i64,
    ) -> Option<DesktopRemoteClient> {
        self.install_online_client_with_trust(
            runtime_id,
            kind,
            route,
            client,
            vibex_core::PeerTrustTier::SameOwner,
            vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_online_client_with_trust(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        route: RuntimeRouteBadge,
        client: DesktopRemoteClient,
        trust_tier: vibex_core::PeerTrustTier,
        default_peer_link_preset: vibex_core::BotPeerLinkPreset,
        now_ms: i64,
    ) -> Option<DesktopRemoteClient> {
        self.peer_pool.mark_online_with_trust(
            runtime_id,
            kind,
            route,
            &client,
            trust_tier,
            default_peer_link_preset,
            true,
            now_ms,
        );
        let slot = self.ensure_slot(runtime_id, kind);
        let displaced = slot.client.replace(client).filter(|old| {
            slot.client
                .as_ref()
                .is_some_and(|new| !Arc::ptr_eq(&old.backend, &new.backend))
        });
        slot.state = RuntimeConnectionState::Online { route };
        slot.last_online_at_ms = Some(now_ms);
        slot.last_error = None;
        slot.reconnect_attempt = 0;
        slot.reconnect_task = None;
        slot.connect_task = None;
        displaced
    }

    pub fn mark_needs_attention(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        reason: RuntimeAttentionReason,
        note: Option<String>,
    ) {
        let slot = self.ensure_slot(runtime_id, kind);
        slot.connect_task = None;
        slot.reconnect_task = None;
        slot.last_error = note;
        slot.state = RuntimeConnectionState::NeedsAttention { reason };
    }

    pub fn mark_offline(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        last_error: Option<String>,
    ) -> Option<DesktopRemoteClient> {
        self.peer_pool.mark_offline(runtime_id, kind);
        let slot = self.ensure_slot(runtime_id, kind);
        slot.connect_task = None;
        slot.sidebar_pump_task = None;
        let retired = slot.client.take();
        slot.last_error = last_error.clone();
        slot.state = RuntimeConnectionState::Offline { last_error };
        retired
    }

    pub fn mark_reconnecting(
        &mut self,
        runtime_id: &str,
        kind: RemoteRuntimeKind,
        now_ms: i64,
        last_error: Option<String>,
    ) -> (u32, Duration) {
        self.peer_pool.mark_offline(runtime_id, kind);
        let slot = self.ensure_slot(runtime_id, kind);
        slot.connect_task = None;
        slot.sidebar_pump_task = None;
        slot.client = None;
        slot.reconnect_attempt = slot.reconnect_attempt.saturating_add(1);
        let attempt = slot.reconnect_attempt;
        let delay = reconnect_delay_for_attempt(attempt);
        let next_retry_at_ms = now_ms.saturating_add(delay.as_millis() as i64);
        slot.last_error = last_error;
        slot.state = RuntimeConnectionState::Reconnecting {
            attempt,
            next_retry_at_ms,
        };
        (attempt, delay)
    }

    pub fn mark_paused(&mut self, runtime_id: &str, kind: RemoteRuntimeKind) {
        self.peer_pool.mark_offline(runtime_id, kind);
        let slot = self.ensure_slot(runtime_id, kind);
        slot.state = RuntimeConnectionState::Paused;
    }

    /// Stops an in-flight background connect or reconnect timer without
    /// disturbing an online connection or an externally adopted tunnel.
    pub fn cancel_in_flight_connect(&mut self, runtime_id: &str) -> bool {
        let Some(slot) = self.remotes.get_mut(runtime_id) else {
            return false;
        };
        if !slot.state.is_connecting_or_reconnecting()
            && slot.connect_task.is_none()
            && slot.reconnect_task.is_none()
        {
            return false;
        }
        slot.generation = slot.generation.wrapping_add(1);
        slot.connect_task = None;
        slot.reconnect_task = None;
        if slot.state.is_connecting_or_reconnecting() {
            slot.state = RuntimeConnectionState::Offline {
                last_error: slot.last_error.clone(),
            };
        }
        true
    }

    /// Explicitly pauses and disconnects a runtime (user clicked Disconnect or
    /// disabled auto-connect while offline). Returns the detached client so the
    /// caller can close its WebSocket cleanly on Tokio.
    pub fn pause_runtime(&mut self, runtime_id: &str) -> Option<DesktopRemoteClient> {
        self.release_loopback_port(runtime_id);
        let slot = self.remotes.get_mut(runtime_id)?;
        let kind = slot.kind;
        slot.generation = slot.generation.wrapping_add(1);
        slot.connect_task = None;
        slot.sidebar_pump_task = None;
        slot.reconnect_task = None;
        slot.ssh_tunnel = None;
        slot.wsl_keepalive = None;
        slot.wsl_watchdog_task = None;
        slot.reconnect_attempt = 0;
        slot.state = RuntimeConnectionState::Paused;
        let client = slot.client.take();
        self.peer_pool.mark_offline(runtime_id, kind);
        client
    }

    /// Removes a runtime from the pool completely, tearing down its tunnel,
    /// keepalive, and background tasks. Returns any live client for async
    /// WebSocket disconnect.
    pub fn remove_runtime(&mut self, runtime_id: &str) -> Option<DesktopRemoteClient> {
        self.release_loopback_port(runtime_id);
        self.peer_pool.remove(runtime_id);
        self.remotes
            .remove(runtime_id)
            .and_then(|mut slot| slot.client.take())
    }

    /// Tears down every pooled connection, tunnel, keepalive, and task.
    pub fn shutdown_all(&mut self) -> Vec<DesktopRemoteClient> {
        self.allocated_loopback_ports.clear();
        self.peer_pool.clear();
        let slots = std::mem::take(&mut self.remotes);
        slots
            .into_values()
            .filter_map(|mut slot| slot.client.take())
            .collect()
    }
}

/// Computes the reconnect backoff delay for 1-based `attempt`:
/// `2s -> 5s -> 10s -> 30s -> 60s` (capped at 60s).
pub fn reconnect_delay_for_attempt(attempt: u32) -> Duration {
    let idx = attempt
        .saturating_sub(1)
        .min((RECONNECT_BACKOFF_SECS.len() - 1) as u32) as usize;
    Duration::from_secs(RECONNECT_BACKOFF_SECS[idx])
}

/// Picks up to `limit` registered remote runtimes eligible for startup
/// background auto-connect, prioritizing the most recently connected hosts.
pub fn select_auto_connect_candidates(
    runtimes: &[RegisteredRuntime],
    exclude_id: Option<&str>,
    limit: usize,
) -> Vec<RegisteredRuntime> {
    let mut eligible: Vec<RegisteredRuntime> = runtimes
        .iter()
        .filter(|runtime| {
            runtime.id != LOCAL_RUNTIME_ID
                && runtime.auto_connect
                && exclude_id != Some(runtime.id.as_str())
        })
        .cloned()
        .collect();
    eligible.sort_by(|a, b| {
        b.last_connected_at_ms
            .unwrap_or(0)
            .cmp(&a.last_connected_at_ms.unwrap_or(0))
            .then_with(|| b.added_at_ms.cmp(&a.added_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    eligible.truncate(limit);
    eligible
}

/// Rewrites the TCP port component of an HTTP/WS URL while preserving scheme,
/// host (including IPv6 brackets), and path/query suffix.
pub fn rewrite_url_port(server_url: &str, new_port: u16) -> String {
    let Some((scheme, rest)) = server_url.split_once("://") else {
        return server_url.to_string();
    };
    let (authority, path_tail) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let host = if authority.starts_with('[') {
        authority
            .find(']')
            .map(|end| &authority[..=end])
            .unwrap_or(authority)
    } else {
        authority
            .rsplit_once(':')
            .map(|(host_part, _)| host_part)
            .unwrap_or(authority)
    };
    format!("{scheme}://{host}:{new_port}{path_tail}")
}

/// Returns a cloned credential whose direct `server_url` points at
/// `actual_local_port`, leaving server identity keys, non-loopback/relay-only
/// URLs, and relay routing intact.
pub fn credential_with_local_port(
    credential: &DesktopRemoteCredential,
    actual_local_port: u16,
) -> DesktopRemoteCredential {
    let mut cloned = credential.clone();
    if !cloned.is_relay_only()
        && crate::remote_client::is_loopback_server_url(&cloned.record.server_url)
    {
        cloned.record.server_url = rewrite_url_port(&cloned.record.server_url, actual_local_port);
    }
    cloned
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::RemoteServerKind;
    use vibex_remote_client::RemoteCredentialRecord;

    fn sample_runtime(
        id: &str,
        auto_connect: bool,
        last_connected: Option<i64>,
    ) -> RegisteredRuntime {
        let credential = DesktopRemoteCredential {
            schema_version: "1".to_string(),
            record: RemoteCredentialRecord {
                server_url: "http://127.0.0.1:18765".to_string(),
                auth: vibex_core::RemoteAuthProof {
                    device_id: vibex_core::DeviceId::new(),
                    auth_token: "token".to_string(),
                },
                device_identity_public_key: "pub".to_string(),
                server_identity_public_key: Some("srv".to_string()),
            },
            identity_private_key: "priv".to_string(),
            expected_server_id: id.to_string(),
            allow_insecure_local_dev: true,
            display_name: Some(id.to_string()),
            server_kind: RemoteServerKind::Headless,
            pinned_tls_certificate_der: None,
            relay: None,
        };
        RegisteredRuntime {
            id: id.to_string(),
            display_name: None,
            credential,
            added_at_ms: 100,
            last_connected_at_ms: last_connected,
            auto_connect,
            trust_tier: vibex_core::PeerTrustTier::SameOwner,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
        }
    }

    #[test]
    fn loopback_port_allocator_avoids_collisions_across_concurrent_ssh_runtimes() {
        let mut pool = RuntimeConnectionPool::new();
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral port");
        let preferred = probe.local_addr().expect("addr").port();
        drop(probe);

        let p1 = pool
            .allocate_loopback_port("ssh-a", preferred)
            .expect("first runtime claims preferred port");
        assert_eq!(p1, preferred);

        let p2 = pool
            .allocate_loopback_port("ssh-b", preferred)
            .expect("second runtime falls back to fresh ephemeral port");
        assert_ne!(p2, preferred);
        assert_eq!(pool.allocated_port_for("ssh-a"), Some(p1));
        assert_eq!(pool.allocated_port_for("ssh-b"), Some(p2));

        // Releasing ssh-a frees preferred so ssh-c can reuse it cleanly.
        pool.release_loopback_port("ssh-a");
        let p3 = pool
            .allocate_loopback_port("ssh-c", preferred)
            .expect("released port becomes available again");
        assert_eq!(p3, preferred);
    }

    #[test]
    fn loopback_port_allocator_skips_externally_bound_port() {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind port");
        let busy_port = occupied.local_addr().expect("addr").port();

        let mut pool = RuntimeConnectionPool::new();
        let assigned = pool
            .allocate_loopback_port("ssh-busy", busy_port)
            .expect("falls back when external process holds preferred port");
        assert_ne!(assigned, busy_port);
        drop(occupied);
    }

    #[test]
    fn rewrite_url_port_preserves_scheme_ipv4_ipv6_and_path() {
        assert_eq!(
            rewrite_url_port("http://127.0.0.1:18765/api", 49123),
            "http://127.0.0.1:49123/api"
        );
        assert_eq!(
            rewrite_url_port("https://[::1]:18765/v1/ws", 50001),
            "https://[::1]:50001/v1/ws"
        );
        assert_eq!(
            rewrite_url_port("http://localhost", 41234),
            "http://localhost:41234"
        );

        let rt = sample_runtime("srv-1", true, None);
        let rewritten = credential_with_local_port(&rt.credential, 45678);
        assert_eq!(rewritten.record.server_url, "http://127.0.0.1:45678");
        assert_eq!(rewritten.expected_server_id, "srv-1");

        let mut relay_only = rt.credential.clone();
        relay_only.record.server_url = vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string();
        relay_only.relay = Some(crate::remote_client::DesktopRemoteRelay {
            url: vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string(),
            room_id: vibex_core::RelayRoomId::new(),
            local_peer_id: vibex_core::RelayPeerId::new(),
            pc_peer_id: vibex_core::RelayPeerId::new(),
            pc_public_key: "pub".to_string(),
        });
        let untouched = credential_with_local_port(&relay_only, 45678);
        assert_eq!(
            untouched.record.server_url,
            vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN
        );
    }

    #[test]
    fn reconnect_backoff_ladder_caps_at_sixty_seconds() {
        assert_eq!(reconnect_delay_for_attempt(1), Duration::from_secs(2));
        assert_eq!(reconnect_delay_for_attempt(2), Duration::from_secs(5));
        assert_eq!(reconnect_delay_for_attempt(3), Duration::from_secs(10));
        assert_eq!(reconnect_delay_for_attempt(4), Duration::from_secs(30));
        assert_eq!(reconnect_delay_for_attempt(5), Duration::from_secs(60));
        assert_eq!(reconnect_delay_for_attempt(12), Duration::from_secs(60));
    }

    #[test]
    fn auto_connect_selection_filters_disabled_excludes_active_and_caps_concurrency() {
        let mut runtimes = Vec::new();
        for i in 0..12 {
            runtimes.push(sample_runtime(
                &format!("r-{i:02}"),
                i != 10, // disable r-10
                Some(1000 + i as i64 * 10),
            ));
        }

        let selected =
            select_auto_connect_candidates(&runtimes, Some("r-11"), MAX_AUTO_CONNECT_REMOTES);
        assert_eq!(selected.len(), MAX_AUTO_CONNECT_REMOTES);
        assert!(selected.iter().all(|r| r.id != "r-11" && r.id != "r-10"));
        assert_eq!(selected[0].id, "r-09", "most recently connected goes first");
    }

    #[test]
    fn needs_attention_home_conflict_is_tracked_and_cleared_on_pause() {
        let mut pool = RuntimeConnectionPool::new();
        let inspection = RemoteHomeInspection {
            schema_version: "1".to_string(),
            home: "/home/dev/.vibex".to_string(),
            locked: true,
            owner_kind: Some("desktop".to_string()),
            version: Some("0.1.15".to_string()),
            process_id: Some(42),
            active_agent_turns: 2,
            active_terminals: 1,
            connected_clients: 0,
            can_attach: true,
            can_yield: true,
            controllable: true,
            is_parked: false,
            local_gateway: None,
        };
        pool.mark_needs_attention(
            "ssh-conflict",
            RemoteRuntimeKind::Ssh,
            RuntimeAttentionReason::RemoteHomeConflict {
                inspection: Some(inspection.clone()),
                upgrade_required: false,
            },
            Some("locked".to_string()),
        );
        let (got, upgrade_req) = pool
            .pending_home_conflict("ssh-conflict")
            .expect("pending conflict present");
        assert_eq!(got.expect("inspection present").home, inspection.home);
        assert!(!upgrade_req);

        pool.pause_runtime("ssh-conflict");
        assert!(pool.pending_home_conflict("ssh-conflict").is_none());
        assert_eq!(
            pool.state("ssh-conflict"),
            Some(&RuntimeConnectionState::Paused)
        );
    }

    #[test]
    fn pause_runtime_cancels_connecting_and_reconnecting_slots() {
        let mut pool = RuntimeConnectionPool::new();
        let gen1 = pool.mark_connecting("ssh-mac", RemoteRuntimeKind::Ssh, "connecting");
        pool.reserve_external_port("ssh-mac", 49876);
        assert_eq!(pool.allocated_port_for("ssh-mac"), Some(49876));

        assert!(pool.pause_runtime("ssh-mac").is_none());
        assert_ne!(pool.generation("ssh-mac"), gen1);
        assert_eq!(pool.allocated_port_for("ssh-mac"), None);
        assert_eq!(pool.state("ssh-mac"), Some(&RuntimeConnectionState::Paused));

        let (attempt, _) = pool.mark_reconnecting(
            "ssh-mac",
            RemoteRuntimeKind::Ssh,
            1_000,
            Some("timeout".to_string()),
        );
        assert_eq!(attempt, 1);
        assert!(
            pool.state("ssh-mac")
                .is_some_and(RuntimeConnectionState::is_connecting_or_reconnecting)
        );

        let gen_before_pause = pool.generation("ssh-mac");
        assert!(pool.pause_runtime("ssh-mac").is_none());
        assert_ne!(pool.generation("ssh-mac"), gen_before_pause);
        assert_eq!(pool.state("ssh-mac"), Some(&RuntimeConnectionState::Paused));
        assert_eq!(pool.slot("ssh-mac").map(|s| s.reconnect_attempt), Some(0));
    }

    #[test]
    fn cancel_in_flight_connect_stops_connecting_without_disturbing_paused() {
        let mut pool = RuntimeConnectionPool::new();
        let gen_connecting = pool.mark_connecting("ssh-mac", RemoteRuntimeKind::Ssh, "connecting");
        assert!(pool.cancel_in_flight_connect("ssh-mac"));
        assert_ne!(pool.generation("ssh-mac"), gen_connecting);
        assert!(matches!(
            pool.state("ssh-mac"),
            Some(RuntimeConnectionState::Offline { .. })
        ));

        pool.mark_paused("ssh-mac", RemoteRuntimeKind::Ssh);
        let gen_paused = pool.generation("ssh-mac");
        assert!(!pool.cancel_in_flight_connect("ssh-mac"));
        assert_eq!(pool.generation("ssh-mac"), gen_paused);
        assert_eq!(pool.state("ssh-mac"), Some(&RuntimeConnectionState::Paused));
    }
}
