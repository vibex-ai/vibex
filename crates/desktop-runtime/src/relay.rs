//! Framework-neutral PC Relay client owned by the desktop runtime.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use vibex_core::{
    RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE, RELAY_NETWORK_BLOCKED_CODE, RelayBridgeMessage,
    RelayControlMessage, RelayError, RelayErrorCode, RelayFrameKind, RelayHandshakeHello,
    RelayHandshakeReady, RelayHeartbeat, RelayPeerId, RelayPeerMessage, RelayPeerRole,
    RelayPlaintextEnvelope, RelayProtocolVersion, RelayRefusal, RelayRemoteHandshakeContext,
    RelayRoomId, RelaySessionId, RemoteClaimPairingOfferRequest, RemoteJsonMessageV2,
    RemoteProtocolError, RemoteRequestEnvelope, RemoteRpcResponseV2, RemoteRpcResultMetadata,
    VibexError, VibexResult, unix_timestamp_ms,
};
use vibex_relay::{
    RELAY_CAPABILITY_BINARY_V1, RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1, RELAY_CRYPTO_SUITE_V2,
    RelayCryptoSuite, RelayKeypair, RelaySession, RelaySessionConfig,
    relay_handshake_authentication_tag, relay_handshake_transcript,
    relay_transcript_hash_with_ephemeral, verify_relay_handshake_authentication_tag,
};
use vibex_remote::{RelayAttachmentTasks, RelayRemoteOutbound, RemoteDispatcher};

use crate::relay_pacer::{self, PeerPacing, RelayAdvertisedLimits, RelayPacing, TokenBucket};

/// Most frames the writer hands the socket before it looks at the reader
/// and the timers again.
const RELAY_SEND_BATCH: usize = 16;
/// Bulk frames (background RPC responses, binary streams) the gateway may
/// have waiting for a session's forwarder; past them its producers wait. See
/// `relay_pacer::PeerIntake`.
const RELAY_BULK_CHANNEL_CAPACITY: usize = 4;

const RELAY_WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RELAY_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const RELAY_WS_TCP_KEEPALIVE: Duration = Duration::from_secs(20);
const RELAY_WS_ERROR_BODY_MAX_BYTES: usize = 64 * 1024;
const MAX_MISSED_HEARTBEAT_ACKS: u32 = 3;
/// Longest `Retry-After` the desktop honours; the Relay's longest ban is 24 h.
const RELAY_MAX_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the desktop stays away after the Relay refuses it at a limit.
///
/// Retrying a refused connection every few seconds is what turns one limit hit
/// into an address ban: each refused room hello counts as a violation, and a
/// ban then cuts every device on the network off the Relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RelayRefusalBackoff {
    /// First wait after an address ban. The Relay's first ban lasts 10 min.
    ban_initial: Duration,
    /// Longest wait between attempts while banned. Each repeat multiplies the
    /// wait by six, like the Relay's own escalation, but stops here: an
    /// attempt against a banned address costs no violation, and a longer
    /// wait would only keep the desktop offline after a short ban has lifted.
    ban_max: Duration,
    /// Shortest wait after any other limit refusal (instead of the 1 s
    /// reconnect an ordinary disconnect gets).
    limit_floor: Duration,
}

impl Default for RelayRefusalBackoff {
    fn default() -> Self {
        Self {
            ban_initial: Duration::from_secs(10 * 60),
            ban_max: Duration::from_secs(60 * 60),
            limit_floor: Duration::from_secs(60),
        }
    }
}

impl RelayRefusalBackoff {
    fn ban_delay(&self, strikes: u32) -> Duration {
        let mut delay = self.ban_initial;
        for _ in 1..strikes {
            delay = delay.saturating_mul(6);
            if delay >= self.ban_max {
                break;
            }
        }
        delay.min(self.ban_max)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayClientSettings {
    pub enabled: bool,
    pub relay_url: Option<String>,
    pub room_id: RelayRoomId,
    pub pc_peer_id: RelayPeerId,
    pub heartbeat_interval_ms: u64,
    pub reconnect_initial_ms: u64,
    pub reconnect_max_ms: u64,
}

impl Default for RelayClientSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            relay_url: None,
            room_id: RelayRoomId::new(),
            pc_peer_id: RelayPeerId::new(),
            heartbeat_interval_ms: 15_000,
            reconnect_initial_ms: 1_000,
            reconnect_max_ms: 30_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RelayClientSettingsUpdate {
    pub enabled: Option<bool>,
    pub relay_url: Option<Option<String>>,
    pub room_id: Option<RelayRoomId>,
    pub pc_peer_id: Option<RelayPeerId>,
    pub heartbeat_interval_ms: Option<u64>,
    pub reconnect_initial_ms: Option<u64>,
    pub reconnect_max_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayClientConnectionState {
    Disabled,
    Disconnected,
    Connecting,
    Connected,
    Retrying,
    Degraded,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayClientStatus {
    pub state: RelayClientConnectionState,
    pub room_id: RelayRoomId,
    pub pc_peer_id: RelayPeerId,
    pub relay_url: Option<String>,
    pub connected_at_ms: Option<i64>,
    pub last_heartbeat_ack_ms: Option<i64>,
    pub reconnect_attempt: u32,
    pub next_retry_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<String>,
    pub last_error: Option<String>,
    pub pc_public_key: String,
}

impl RelayClientStatus {
    fn disabled(settings: &RelayClientSettings) -> Self {
        Self {
            state: RelayClientConnectionState::Disabled,
            room_id: settings.room_id.clone(),
            pc_peer_id: settings.pc_peer_id.clone(),
            relay_url: settings.relay_url.clone(),
            connected_at_ms: None,
            last_heartbeat_ack_ms: None,
            reconnect_attempt: 0,
            next_retry_at_ms: None,
            last_error_code: None,
            last_error: None,
            pc_public_key: String::new(),
        }
    }

    fn with_state(
        settings: &RelayClientSettings,
        state: RelayClientConnectionState,
        reconnect_attempt: u32,
        next_retry_at_ms: Option<i64>,
        last_error: Option<String>,
    ) -> Self {
        Self::with_error(
            settings,
            state,
            reconnect_attempt,
            next_retry_at_ms,
            None,
            last_error,
        )
    }

    fn with_error(
        settings: &RelayClientSettings,
        state: RelayClientConnectionState,
        reconnect_attempt: u32,
        next_retry_at_ms: Option<i64>,
        last_error_code: Option<String>,
        last_error: Option<String>,
    ) -> Self {
        Self {
            state,
            room_id: settings.room_id.clone(),
            pc_peer_id: settings.pc_peer_id.clone(),
            relay_url: settings.relay_url.clone(),
            connected_at_ms: (state == RelayClientConnectionState::Connected)
                .then(unix_timestamp_ms),
            last_heartbeat_ack_ms: None,
            reconnect_attempt,
            next_retry_at_ms,
            last_error_code,
            last_error,
            pc_public_key: String::new(),
        }
    }
}

#[derive(Clone)]
pub struct RelayClientRuntime {
    inner: Arc<RelayClientRuntimeInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RelayTarget {
    relay_url: Option<String>,
    room_id: RelayRoomId,
    pc_peer_id: RelayPeerId,
}

impl RelayTarget {
    fn from_settings(settings: &RelayClientSettings) -> Self {
        Self {
            relay_url: settings.relay_url.clone(),
            room_id: settings.room_id.clone(),
            pc_peer_id: settings.pc_peer_id.clone(),
        }
    }
}

struct RelayClientRuntimeInner {
    settings: Mutex<RelayClientSettings>,
    status: Mutex<RelayClientStatus>,
    dispatcher: RemoteDispatcher,
    keypair: RelayKeypair,
    remote_gateway: Option<vibex_remote::RemoteGateway>,
    task: Mutex<Option<JoinHandle<()>>>,
    stop_tx: Mutex<Option<oneshot::Sender<()>>>,
    reconnect_tx: watch::Sender<u64>,
    active_target: Mutex<Option<RelayTarget>>,
    connecting_proxy_revision: AtomicU64,
    refusal_backoff: RelayRefusalBackoff,
    /// What the Relay's advertised limits allow; see `relay_pacer`.
    pacing: std::sync::Mutex<RelayPacing>,
    /// Test-only source of bulk frames for a session paired without a
    /// gateway, standing in for the gateway's bulk outbound.
    #[cfg(test)]
    test_outbound: std::sync::Mutex<Option<mpsc::Receiver<RelayRemoteOutbound>>>,
}

struct ActiveRelaySession {
    crypto: RelaySession,
    remote_context: Option<RelayRemoteHandshakeContext>,
    remote_auth: Option<vibex_core::RemoteAuthProof>,
    subscriptions: Arc<std::sync::Mutex<vibex_remote::GatewaySubscriptions>>,
    binary_sequences: HashMap<(String, u64), u64>,
    attachment_tasks: RelayAttachmentTasks,
    outbound_sender: Option<mpsc::Sender<RelayRemoteOutbound>>,
    outbound: Option<mpsc::Receiver<RelayRemoteOutbound>>,
    /// The session's bulk traffic (background RPC responses and binary
    /// streams), which the gateway sends apart from `outbound` so that it can
    /// be throttled without holding anything else back.
    bulk_outbound: Option<mpsc::Receiver<RelayRemoteOutbound>>,
    /// Owns the agent event pumps feeding this device.
    ///
    /// Held so the pumps stop when the session is dropped. `relay_outbound`
    /// spawns them into a background loop that only aborts them if a send
    /// happens to fail afterwards; a session dropped while the desktop still
    /// reads kept them alive, and they kept sealing timeline and notification
    /// frames for a device that had already reconnected.
    event_tasks: Option<Arc<vibex_remote::GatewayEventTasks>>,
    /// The task moving this session's outbound frames onto the Relay socket.
    ///
    /// It owns the `outbound` receiver, so it is the thing that has to be
    /// stopped: while it lives, the gateway's outbound pump keeps finding a
    /// receiver to hand frames to and never observes the session going away.
    forwarder: Option<tokio::task::JoinHandle<()>>,
    /// Lanes and flow window for everything sent to this peer.
    /// Frames wait here unsealed and are sealed only as they go out.
    pacing: PeerPacing,
}

impl Drop for ActiveRelaySession {
    /// Stops everything this session owns.
    ///
    /// A `JoinHandle` only detaches on drop, so aborting has to be explicit.
    /// Without this, a session the desktop replaced (`sessions.retain` on a
    /// device reconnect) left its forwarder running, that forwarder kept the
    /// gateway's outbound receiver alive, and the gateway's pump therefore
    /// never noticed the session was gone — it kept sealing timeline and
    /// notification frames for a peer that had already reconnected. On the
    /// Relay link that showed up as the desktop writing hundreds of KB/s while
    /// reading almost nothing, and the phone timing out on heartbeats.
    fn drop(&mut self) {
        if let Some(forwarder) = self.forwarder.take() {
            forwarder.abort();
        }
        // `event_tasks` aborts its pumps through its own `Drop`.
        self.event_tasks.take();
        self.outbound.take();
        self.bulk_outbound.take();
        self.outbound_sender.take();
    }
}

struct SessionOutbound {
    session_id: RelaySessionId,
    message: RelayRemoteOutbound,
    /// `Some` for a frame from the bulk outbound: what the forwarder counted
    /// for it in the peer's intake.
    bulk_bytes: Option<usize>,
}

impl RelayClientRuntime {
    pub fn new(dispatcher: RemoteDispatcher) -> Self {
        Self::new_inner(dispatcher, None, RelayKeypair::generate())
    }

    pub fn with_remote_gateway(
        dispatcher: RemoteDispatcher,
        gateway: vibex_remote::RemoteGateway,
    ) -> VibexResult<Self> {
        let keypair = RelayKeypair::from_private_key_bytes(gateway.relay_transport_private_key()?);
        Ok(Self::new_inner(dispatcher, Some(gateway), keypair))
    }

    fn new_inner(
        dispatcher: RemoteDispatcher,
        remote_gateway: Option<vibex_remote::RemoteGateway>,
        keypair: RelayKeypair,
    ) -> Self {
        let settings = RelayClientSettings::default();
        let (reconnect_tx, _) = watch::channel(0_u64);
        Self {
            inner: Arc::new(RelayClientRuntimeInner {
                status: Mutex::new(RelayClientStatus::disabled(&settings)),
                settings: Mutex::new(settings),
                dispatcher,
                keypair,
                remote_gateway,
                task: Mutex::new(None),
                stop_tx: Mutex::new(None),
                reconnect_tx,
                active_target: Mutex::new(None),
                connecting_proxy_revision: AtomicU64::new(0),
                refusal_backoff: RelayRefusalBackoff::default(),
                pacing: std::sync::Mutex::new(RelayPacing::default()),
                #[cfg(test)]
                test_outbound: std::sync::Mutex::new(None),
            }),
        }
    }

    fn current_pacing(&self) -> RelayPacing {
        *self
            .inner
            .pacing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    fn set_pacing_for_test(&self, pacing: RelayPacing) {
        *self.inner.pacing.lock().unwrap() = pacing;
    }

    #[cfg(test)]
    fn set_test_outbound(&self, receiver: mpsc::Receiver<RelayRemoteOutbound>) {
        *self.inner.test_outbound.lock().unwrap() = Some(receiver);
    }

    #[cfg(test)]
    fn with_refusal_backoff(dispatcher: RemoteDispatcher, backoff: RelayRefusalBackoff) -> Self {
        let runtime = Self::new(dispatcher);
        let inner = Arc::try_unwrap(runtime.inner).unwrap_or_else(|_| unreachable!());
        Self {
            inner: Arc::new(RelayClientRuntimeInner {
                refusal_backoff: backoff,
                ..inner
            }),
        }
    }

    pub async fn get_settings(&self) -> RelayClientSettings {
        self.inner.settings.lock().await.clone()
    }

    pub async fn update_settings(
        &self,
        update: RelayClientSettingsUpdate,
    ) -> VibexResult<RelayClientSettings> {
        let updated = {
            let mut settings = self.inner.settings.lock().await;
            if let Some(enabled) = update.enabled {
                settings.enabled = enabled;
            }
            if let Some(relay_url) = update.relay_url {
                settings.relay_url = normalize_optional_url(relay_url)?;
            }
            if let Some(room_id) = update.room_id {
                settings.room_id = room_id;
            }
            if let Some(pc_peer_id) = update.pc_peer_id {
                settings.pc_peer_id = pc_peer_id;
            }
            if let Some(heartbeat_interval_ms) = update.heartbeat_interval_ms {
                settings.heartbeat_interval_ms =
                    validate_positive_ms(heartbeat_interval_ms, "relay_heartbeat_invalid")?;
            }
            if let Some(reconnect_initial_ms) = update.reconnect_initial_ms {
                settings.reconnect_initial_ms =
                    validate_positive_ms(reconnect_initial_ms, "relay_reconnect_initial_invalid")?;
            }
            if let Some(reconnect_max_ms) = update.reconnect_max_ms {
                settings.reconnect_max_ms =
                    validate_positive_ms(reconnect_max_ms, "relay_reconnect_max_invalid")?;
            }
            if settings.reconnect_initial_ms > settings.reconnect_max_ms {
                return Err(VibexError::validation(
                    "relay_reconnect_range_invalid",
                    "Relay reconnect initial delay must not exceed the maximum delay",
                ));
            }
            settings.clone()
        };

        let mut status = self.inner.status.lock().await;
        if matches!(
            status.state,
            RelayClientConnectionState::Disabled
                | RelayClientConnectionState::Disconnected
                | RelayClientConnectionState::Error
        ) {
            *status = if updated.enabled {
                RelayClientStatus::with_state(
                    &updated,
                    RelayClientConnectionState::Disconnected,
                    0,
                    None,
                    None,
                )
            } else {
                RelayClientStatus::disabled(&updated)
            };
        } else {
            status.room_id = updated.room_id.clone();
            status.pc_peer_id = updated.pc_peer_id.clone();
            status.relay_url = updated.relay_url.clone();
        }

        Ok(updated)
    }

    pub async fn get_status(&self) -> RelayClientStatus {
        let mut status = self.inner.status.lock().await.clone();
        status.pc_public_key = self.inner.keypair.public_key_base64();
        status
    }

    fn bump_reconnect_signal(&self) {
        let next = self.inner.reconnect_tx.borrow().wrapping_add(1);
        let _ = self.inner.reconnect_tx.send(next);
    }

    pub async fn start(&self) -> VibexResult<RelayClientStatus> {
        self.start_inner(false).await
    }

    /// Ensures the Relay loop is running against the current settings and wakes
    /// any backoff sleep immediately so an explicit enable or retry action does
    /// not wait behind a long reconnect timer.
    pub async fn reconnect_now(&self) -> VibexResult<RelayClientStatus> {
        self.start_inner(true).await
    }

    async fn start_inner(&self, force_wake: bool) -> VibexResult<RelayClientStatus> {
        let settings = self.get_settings().await;
        if !settings.enabled {
            self.set_status(RelayClientStatus::disabled(&settings))
                .await;
            return Ok(self.get_status().await);
        }
        let relay_url = settings.relay_url.clone().ok_or_else(|| {
            VibexError::validation(
                "relay_url_required",
                "Relay URL is required before starting the Relay client",
            )
        })?;
        let _ = relay_websocket_url(&relay_url)?;
        let desired_target = RelayTarget::from_settings(&settings);

        let needs_restart = {
            let mut task = self.inner.task.lock().await;
            if task.as_ref().is_some_and(|handle| !handle.is_finished()) {
                let target_matches =
                    self.inner.active_target.lock().await.as_ref() == Some(&desired_target);
                if !target_matches {
                    true
                } else {
                    let mut status = self.inner.status.lock().await;
                    match status.state {
                        RelayClientConnectionState::Connected => {
                            drop(status);
                            drop(task);
                            return Ok(self.get_status().await);
                        }
                        RelayClientConnectionState::Connecting => {
                            let proxy_changed =
                                self.inner.connecting_proxy_revision.load(Ordering::SeqCst)
                                    != crate::network_proxy::revision();
                            drop(status);
                            if force_wake && proxy_changed {
                                true
                            } else {
                                drop(task);
                                return Ok(self.get_status().await);
                            }
                        }
                        RelayClientConnectionState::Retrying => {
                            let wake = force_wake || status.last_error_code.is_none();
                            if wake {
                                *status = RelayClientStatus::with_state(
                                    &settings,
                                    RelayClientConnectionState::Connecting,
                                    0,
                                    None,
                                    None,
                                );
                                drop(status);
                                self.bump_reconnect_signal();
                            } else {
                                drop(status);
                            }
                            drop(task);
                            return Ok(self.get_status().await);
                        }
                        RelayClientConnectionState::Disabled
                        | RelayClientConnectionState::Disconnected
                        | RelayClientConnectionState::Degraded
                        | RelayClientConnectionState::Error => {
                            drop(status);
                            true
                        }
                    }
                }
            } else {
                *self.inner.active_target.lock().await = Some(desired_target);
                let (stop_tx, stop_rx) = oneshot::channel();
                *self.inner.stop_tx.lock().await = Some(stop_tx);
                let runtime = self.clone();
                *task = Some(tokio::spawn(async move {
                    Box::pin(runtime.run_loop(stop_rx)).await;
                }));
                drop(task);
                return Ok(self.get_status().await);
            }
        };

        if needs_restart {
            let _ = self.stop().await;
            let mut task = self.inner.task.lock().await;
            if !task.as_ref().is_some_and(|handle| !handle.is_finished()) {
                *self.inner.active_target.lock().await = Some(desired_target);
                let (stop_tx, stop_rx) = oneshot::channel();
                *self.inner.stop_tx.lock().await = Some(stop_tx);
                let runtime = self.clone();
                *task = Some(tokio::spawn(async move {
                    Box::pin(runtime.run_loop(stop_rx)).await;
                }));
            }
            drop(task);
        }

        Ok(self.get_status().await)
    }

    pub async fn stop(&self) -> VibexResult<RelayClientStatus> {
        if let Some(stop_tx) = self.inner.stop_tx.lock().await.take() {
            let _ = stop_tx.send(());
        }
        {
            let mut task = self.inner.task.lock().await;
            if let Some(handle) = task.take() {
                handle.abort();
            }
            *self.inner.active_target.lock().await = None;
        }
        if let Some(gateway) = self.inner.remote_gateway.as_ref() {
            gateway.set_relay_server_live_preview(true);
        }
        let settings = self.get_settings().await;
        self.set_status(if settings.enabled {
            RelayClientStatus::with_state(
                &settings,
                RelayClientConnectionState::Disconnected,
                0,
                None,
                None,
            )
        } else {
            RelayClientStatus::disabled(&settings)
        })
        .await;
        Ok(self.get_status().await)
    }

    async fn run_loop(&self, stop_rx: oneshot::Receiver<()>) {
        Box::pin(self.run_loop_inner(stop_rx)).await;
        *self.inner.active_target.lock().await = None;
    }

    async fn run_loop_inner(&self, mut stop_rx: oneshot::Receiver<()>) {
        let mut reconnect_attempt = 0_u32;
        // Address bans seen in a row; a connection that heartbeats clears it.
        let mut ban_strikes = 0_u32;
        let mut reconnect_rx = self.inner.reconnect_tx.subscribe();
        let mut proxy_rev_rx = crate::network_proxy::subscribe_revision();
        loop {
            let settings = self.get_settings().await;
            if !settings.enabled {
                self.set_status(RelayClientStatus::disabled(&settings))
                    .await;
                return;
            }
            let Some(relay_url) = settings.relay_url.clone() else {
                self.set_status(RelayClientStatus::with_state(
                    &settings,
                    RelayClientConnectionState::Error,
                    reconnect_attempt,
                    None,
                    Some("Relay URL is required".to_string()),
                ))
                .await;
                return;
            };
            let ws_url = match relay_websocket_url(&relay_url) {
                Ok(ws_url) => ws_url,
                Err(err) => {
                    self.set_status(RelayClientStatus::with_state(
                        &settings,
                        RelayClientConnectionState::Error,
                        reconnect_attempt,
                        None,
                        Some(err.message),
                    ))
                    .await;
                    return;
                }
            };

            *self.inner.active_target.lock().await = Some(RelayTarget::from_settings(&settings));
            self.inner
                .connecting_proxy_revision
                .store(crate::network_proxy::revision(), Ordering::SeqCst);
            let _ = reconnect_rx.borrow_and_update();
            let _ = proxy_rev_rx.borrow_and_update();

            self.set_status(RelayClientStatus::with_state(
                &settings,
                RelayClientConnectionState::Connecting,
                reconnect_attempt,
                None,
                None,
            ))
            .await;

            let exit = Box::pin(self.connect_once(settings.clone(), &ws_url, &mut stop_rx)).await;
            match exit {
                RelayLoopExit::Stopped => return,
                RelayLoopExit::Fatal { code, message } => {
                    eprintln!("vibex relay: stopped with fatal error ({code}): {message}");
                    self.set_status(RelayClientStatus::with_error(
                        &settings,
                        RelayClientConnectionState::Error,
                        reconnect_attempt,
                        None,
                        Some(code),
                        Some(message),
                    ))
                    .await;
                    return;
                }
                RelayLoopExit::Refused(refused) => {
                    let RefusalRetry {
                        delay,
                        code,
                        message,
                    } = plan_refusal_retry(
                        &settings,
                        self.inner.refusal_backoff,
                        &mut reconnect_attempt,
                        &mut ban_strikes,
                        refused,
                    );
                    eprintln!("vibex relay: refused by the Relay ({code}): {message}");
                    let next_retry_at_ms = unix_timestamp_ms()
                        .saturating_add(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX));
                    self.set_status(RelayClientStatus::with_error(
                        &settings,
                        RelayClientConnectionState::Retrying,
                        reconnect_attempt,
                        Some(next_retry_at_ms),
                        Some(code),
                        Some(message),
                    ))
                    .await;
                    match self
                        .wait_or_stop(
                            RelayWaitKind::Refusal,
                            &settings,
                            delay,
                            reconnect_attempt,
                            &mut stop_rx,
                            &mut reconnect_rx,
                            &mut proxy_rev_rx,
                        )
                        .await
                    {
                        RelayWaitOutcome::Elapsed => {}
                        RelayWaitOutcome::ReconnectNow => {
                            reconnect_attempt = 0;
                        }
                        RelayWaitOutcome::Stopped => return,
                    }
                }
                RelayLoopExit::Disconnected {
                    reason,
                    reset_backoff,
                } => {
                    if reset_backoff {
                        reconnect_attempt = 0;
                        ban_strikes = 0;
                    }
                    reconnect_attempt = reconnect_attempt.saturating_add(1);
                    let delay_ms = u64::try_from(
                        with_jitter(Duration::from_millis(reconnect_delay_ms(
                            &settings,
                            reconnect_attempt,
                        )))
                        .as_millis(),
                    )
                    .unwrap_or(u64::MAX);
                    // The Relay link is the only path a phone has to this
                    // desktop, and a reconnect loop here looks exactly like
                    // "the room does not exist" from the device side. Nothing
                    // recorded why the loop reconnected, and the desktop
                    // installs no tracing subscriber, so report it on stderr
                    // where a run from a terminal can see it.
                    eprintln!(
                        "vibex relay: disconnected (attempt {reconnect_attempt}, retry in {delay_ms}ms): {reason}"
                    );
                    let next_retry_at_ms = unix_timestamp_ms() + delay_ms as i64;
                    self.set_status(RelayClientStatus::with_state(
                        &settings,
                        RelayClientConnectionState::Retrying,
                        reconnect_attempt,
                        Some(next_retry_at_ms),
                        Some(reason),
                    ))
                    .await;
                    match self
                        .wait_or_stop(
                            RelayWaitKind::Disconnect,
                            &settings,
                            Duration::from_millis(delay_ms),
                            reconnect_attempt,
                            &mut stop_rx,
                            &mut reconnect_rx,
                            &mut proxy_rev_rx,
                        )
                        .await
                    {
                        RelayWaitOutcome::Elapsed => {}
                        RelayWaitOutcome::ReconnectNow => {
                            reconnect_attempt = 0;
                        }
                        RelayWaitOutcome::Stopped => return,
                    }
                }
            }
        }
    }

    /// Sleeps before the next attempt, waking early when stopped, explicitly
    /// nudged by [`Self::reconnect_now`], or (after an ordinary disconnect)
    /// when the process network proxy configuration changes.
    #[allow(clippy::too_many_arguments)]
    async fn wait_or_stop(
        &self,
        kind: RelayWaitKind,
        settings: &RelayClientSettings,
        delay: Duration,
        reconnect_attempt: u32,
        stop_rx: &mut oneshot::Receiver<()>,
        reconnect_rx: &mut watch::Receiver<u64>,
        proxy_rev_rx: &mut watch::Receiver<u64>,
    ) -> RelayWaitOutcome {
        match kind {
            RelayWaitKind::Disconnect => tokio::select! {
                _ = tokio::time::sleep(delay) => RelayWaitOutcome::Elapsed,
                changed = reconnect_rx.changed() => {
                    if changed.is_ok() {
                        let _ = reconnect_rx.borrow_and_update();
                        RelayWaitOutcome::ReconnectNow
                    } else {
                        RelayWaitOutcome::Stopped
                    }
                }
                changed = proxy_rev_rx.changed() => {
                    if changed.is_ok() {
                        let _ = proxy_rev_rx.borrow_and_update();
                        RelayWaitOutcome::ReconnectNow
                    } else {
                        RelayWaitOutcome::Elapsed
                    }
                }
                _ = &mut *stop_rx => {
                    self.set_status(RelayClientStatus::with_state(
                        settings,
                        RelayClientConnectionState::Disconnected,
                        reconnect_attempt,
                        None,
                        None,
                    )).await;
                    RelayWaitOutcome::Stopped
                }
            },
            RelayWaitKind::Refusal => tokio::select! {
                _ = tokio::time::sleep(delay) => RelayWaitOutcome::Elapsed,
                changed = reconnect_rx.changed() => {
                    if changed.is_ok() {
                        let _ = reconnect_rx.borrow_and_update();
                        RelayWaitOutcome::ReconnectNow
                    } else {
                        RelayWaitOutcome::Stopped
                    }
                }
                _ = &mut *stop_rx => {
                    self.set_status(RelayClientStatus::with_state(
                        settings,
                        RelayClientConnectionState::Disconnected,
                        reconnect_attempt,
                        None,
                        None,
                    )).await;
                    RelayWaitOutcome::Stopped
                }
            },
        }
    }

    /// Reads the Relay's `/api/info`: whether phone live preview is allowed,
    /// and the limits the writer paces itself by.
    async fn refresh_relay_policy(
        &self,
        relay_url: &str,
        stop_rx: &mut oneshot::Receiver<()>,
    ) -> bool {
        let Some(gateway) = self.inner.remote_gateway.as_ref() else {
            return true;
        };
        let Some(info_url) = relay_info_url(relay_url) else {
            return true;
        };
        let Ok(builder) = crate::network_proxy::async_client_builder() else {
            return true;
        };
        let Ok(client) = builder.timeout(Duration::from_secs(3)).build() else {
            return true;
        };
        let probe_result = tokio::select! {
            result = fetch_relay_policy(&client, &info_url) => result,
            _ = &mut *stop_rx => return false,
        };
        // A Relay that cannot be asked keeps the previous limits (or the
        // conservative fallbacks), never "unlimited".
        if let Some(policy) = probe_result {
            gateway.set_relay_server_live_preview(policy.features.phone_live_preview);
            let pacing = RelayPacing::from_limits(&policy.limits);
            *self
                .inner
                .pacing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = pacing;
        }
        true
    }

    async fn connect_once(
        &self,
        settings: RelayClientSettings,
        ws_url: &str,
        stop_rx: &mut oneshot::Receiver<()>,
    ) -> RelayLoopExit {
        if let Some(relay_url) = settings.relay_url.as_deref()
            && !self.refresh_relay_policy(relay_url, stop_rx).await
        {
            return RelayLoopExit::Stopped;
        }
        let connect_result = tokio::select! {
            result = tokio::time::timeout(RELAY_WS_CONNECT_TIMEOUT, connect_relay_websocket(ws_url)) => result,
            _ = &mut *stop_rx => return RelayLoopExit::Stopped,
        };
        let ws_stream = match connect_result {
            Ok(Ok(connected)) => connected,
            Ok(Err(RelayWsConnectError::Http {
                status,
                relay_error,
                retry_after,
            })) => {
                if let Some(relay_error) = relay_error {
                    if relay_error.code == RelayErrorCode::TrafficLimitExceeded {
                        return RelayLoopExit::Fatal {
                            code: relay_error.code.as_str().to_string(),
                            message: redact_error(relay_error.message),
                        };
                    }
                    let refusal = relay_error.refusal();
                    if refusal != RelayRefusal::Other {
                        return RelayLoopExit::Refused(RefusedExit {
                            // The body's millisecond hint is more precise than
                            // the header's whole seconds; older Relays send
                            // neither.
                            retry_after: relay_error_retry_after(&relay_error).or(retry_after),
                            error: relay_error,
                            refusal,
                            reset_backoff: false,
                        });
                    }
                    return RelayLoopExit::disconnected(redact_error(relay_error.message), false);
                }
                return RelayLoopExit::disconnected(format!("HTTP error: {status}"), false);
            }
            Ok(Err(RelayWsConnectError::Transport(reason))) => {
                return RelayLoopExit::disconnected(redact_error(reason), false);
            }
            Err(_) => {
                return RelayLoopExit::disconnected("Relay WebSocket handshake timed out", false);
            }
        };
        let (mut writer, mut reader) = ws_stream.split();
        let hello = RelayControlMessage::Hello(RelayHandshakeHello::new(
            settings.room_id.clone(),
            settings.pc_peer_id.clone(),
            self.inner.keypair.public_key_base64(),
        ));
        let hello = match hello {
            RelayControlMessage::Hello(mut hello) => {
                hello.role = RelayPeerRole::Pc;
                hello.endpoint = Some(
                    ws_url
                        .strip_suffix("/ws")
                        .unwrap_or(ws_url)
                        .trim_end_matches('/')
                        .to_string(),
                );
                hello.capabilities = vec![
                    "websocket_frames".to_string(),
                    "opaque_peer_routing".to_string(),
                    "http_bridge".to_string(),
                    // Ask to be told when the Relay refuses a frame at a
                    // queue or bandwidth limit; see `handle_peer_message`.
                    vibex_core::RELAY_CAPABILITY_SENDER_FEEDBACK_V1.to_string(),
                ];
                hello.crypto_suite = Some(RELAY_CRYPTO_SUITE_V2.to_string());
                RelayControlMessage::Hello(hello)
            }
            _ => unreachable!(),
        };
        let encoded = match serde_json::to_string(&hello) {
            Ok(encoded) => encoded,
            Err(_) => {
                return RelayLoopExit::disconnected(
                    "Relay registration frame could not be encoded",
                    false,
                );
            }
        };
        if !send_ws_message(&mut writer, Message::Text(encoded.into())).await {
            return RelayLoopExit::disconnected(
                "Relay registration frame could not be sent",
                false,
            );
        }

        self.set_status(RelayClientStatus::with_state(
            &settings,
            RelayClientConnectionState::Connected,
            0,
            None,
            None,
        ))
        .await;

        let mut heartbeat =
            tokio::time::interval(Duration::from_millis(settings.heartbeat_interval_ms.max(1)));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut heartbeat_sequence = 0_u64;
        let mut unacked_heartbeats = 0_u32;
        let mut received_heartbeat_ack = false;
        let mut sessions = HashMap::new();
        let (session_outbound_tx, mut session_outbound_rx) = mpsc::channel::<SessionOutbound>(128);
        let bucket = relay_pacer::shared_bucket(ws_url, &self.current_pacing(), Instant::now());
        let mut served = 0_u64;

        loop {
            // Hand the socket what the pacer releases now; a long backlog
            // yields to the reader and the timers every few frames.
            let mut sent = 0;
            let wake = loop {
                if sent >= RELAY_SEND_BATCH {
                    break Some(Instant::now());
                }
                match next_paced_frame(&settings, &mut sessions, &bucket, &mut served) {
                    PacedFrame::Send(text) => {
                        if !send_ws_message(&mut writer, Message::Text(text.into())).await {
                            return RelayLoopExit::disconnected(
                                "Relay session frame could not be sent",
                                received_heartbeat_ack,
                            );
                        }
                        sent += 1;
                    }
                    PacedFrame::Reset(peer_id) => {
                        // A peer that will never acknowledge again: end its
                        // session and tell the device, so it reconnects now
                        // instead of waiting on frames that cannot come.
                        if let Some(reset) = reset_peer_sessions(
                            &settings,
                            &mut sessions,
                            &settings.room_id,
                            &peer_id,
                            RELAY_WINDOW_STALLED_MESSAGE,
                        ) && !send_plaintext(&mut writer, &bucket, &reset).await
                        {
                            return RelayLoopExit::disconnected(
                                "Relay session reset could not be sent",
                                received_heartbeat_ack,
                            );
                        }
                        sent += 1;
                    }
                    PacedFrame::Wait(wake) => break wake,
                }
            };
            let paced = async move {
                match wake {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = paced => {}
                _ = &mut *stop_rx => {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(500),
                        writer.send(Message::Close(None)),
                    )
                    .await;
                    return RelayLoopExit::Stopped;
                }
                _ = heartbeat.tick() => {
                    if unacked_heartbeats >= MAX_MISSED_HEARTBEAT_ACKS {
                        return RelayLoopExit::disconnected(
                            "Relay heartbeat acknowledgment timed out",
                            received_heartbeat_ack,
                        );
                    }
                    unacked_heartbeats = unacked_heartbeats.saturating_add(1);
                    heartbeat_sequence = heartbeat_sequence.saturating_add(1);
                    let heartbeat = RelayControlMessage::Heartbeat(RelayHeartbeat {
                        room_id: settings.room_id.clone(),
                        peer_id: settings.pc_peer_id.clone(),
                        connection_id: None,
                        sequence: heartbeat_sequence,
                        sent_at_ms: unix_timestamp_ms(),
                    });
                    let Ok(encoded) = serde_json::to_string(&heartbeat) else {
                        return RelayLoopExit::disconnected(
                            "Relay heartbeat could not be encoded",
                            received_heartbeat_ack,
                        );
                    };
                    charge(&bucket, encoded.len());
                    if !send_ws_message(&mut writer, Message::Text(encoded.into())).await {
                        return RelayLoopExit::disconnected(
                            "Relay heartbeat could not be sent",
                            received_heartbeat_ack,
                        );
                    }
                }
                Some(outbound) = session_outbound_rx.recv() => {
                    // Queued unsealed; `next_paced_frame` seals it when its
                    // lane, the peer's window and the bucket let it go.
                    if let Some(session) = sessions.get_mut(&outbound.session_id) {
                        match outbound.bulk_bytes {
                            Some(bytes) => session.pacing.enqueue_bulk(outbound.message, bytes),
                            None => {
                                session.pacing.enqueue(outbound.message);
                            }
                        }
                    }
                }
                message = reader.next() => {
                    let Some(message) = message else {
                        return RelayLoopExit::disconnected(
                            "Relay WebSocket closed",
                            received_heartbeat_ack,
                        );
                    };
                    let message = match message {
                        Ok(Message::Text(text)) => text.to_string(),
                        Ok(Message::Close(_)) => {
                            return RelayLoopExit::disconnected(
                                "Relay WebSocket closed",
                                received_heartbeat_ack,
                            );
                        }
                        Ok(Message::Ping(payload)) => {
                            charge(&bucket, payload.len());
                            if !send_ws_message(&mut writer, Message::Pong(payload)).await {
                                return RelayLoopExit::disconnected(
                                    "Relay WebSocket pong could not be sent",
                                    received_heartbeat_ack,
                                );
                            }
                            continue;
                        }
                        Ok(Message::Pong(_)) | Ok(Message::Binary(_)) | Ok(Message::Frame(_)) => continue,
                        Err(err) => {
                            return RelayLoopExit::disconnected(
                                redact_error(err.to_string()),
                                received_heartbeat_ack,
                            );
                        }
                    };
                    if let Ok(peer) = serde_json::from_str::<RelayPeerMessage>(&message) {
                        // The Relay refused a frame at a bandwidth limit: the
                        // room and address budgets it counts are shared by
                        // every peer, so all of them hold for the wait it
                        // named, not only the refused one. Only a notice
                        // about a peer with a session counts (the notice
                        // ends that session), so a device cannot keep the
                        // others held by sending such errors itself.
                        if let RelayControlMessage::Error(error) = &peer.message
                            && error.code == RelayErrorCode::BandwidthLimit
                            && sessions.values().any(|session| {
                                session.crypto.remote_peer_id() == &peer.sender_peer_id
                            })
                            && let Ok(mut bucket) = bucket.lock()
                        {
                            bucket.hold_until(
                                Instant::now() + relay_pacer::feedback_hold(error.retry_after_ms),
                            );
                        }
                        // Encrypted answers are queued on the peer's lanes;
                        // what comes back here is plaintext (pairing, peer
                        // errors), which the Relay carries on its control
                        // queue, outside the flow window.
                        let responses = Box::pin(self.handle_peer_inbound(peer, &mut sessions)).await;
                        for response in responses {
                            let Ok(encoded) = serde_json::to_string(&response) else {
                                return RelayLoopExit::disconnected(
                                    "Relay peer response could not be encoded",
                                    received_heartbeat_ack,
                                );
                            };
                            charge(&bucket, encoded.len());
                            if !send_ws_message(&mut writer, Message::Text(encoded.into())).await {
                                return RelayLoopExit::disconnected(
                                    "Relay peer response could not be sent",
                                    received_heartbeat_ack,
                                );
                            }
                        }
                        self.install_session_outbound_forwarders(
                            &mut sessions,
                            &session_outbound_tx,
                        );
                        continue;
                    }
                    if let Ok(bridge) = serde_json::from_str::<RelayBridgeMessage>(&message) {
                        let response =
                            Box::pin(self.handle_bridge_message(bridge, &mut sessions)).await;
                        let Ok(encoded) = serde_json::to_string(&response) else {
                            return RelayLoopExit::disconnected(
                                "Relay bridge response could not be encoded",
                                received_heartbeat_ack,
                            );
                        };
                        charge(&bucket, encoded.len());
                        if !send_ws_message(&mut writer, Message::Text(encoded.into())).await {
                            return RelayLoopExit::disconnected(
                                "Relay bridge response could not be sent",
                                received_heartbeat_ack,
                            );
                        }
                        continue;
                    }
                    match serde_json::from_str::<RelayControlMessage>(&message) {
                        Ok(RelayControlMessage::HeartbeatAck(ack)) => {
                            unacked_heartbeats = 0;
                            received_heartbeat_ack = true;
                            let mut status = self.inner.status.lock().await;
                            status.last_heartbeat_ack_ms = Some(ack.acknowledged_at_ms);
                            status.state = RelayClientConnectionState::Connected;
                        }
                        Ok(RelayControlMessage::Error(err))
                            if err.code == RelayErrorCode::TrafficLimitExceeded =>
                        {
                            return RelayLoopExit::Fatal {
                                code: err.code.as_str().to_string(),
                                message: redact_error(err.message),
                            };
                        }
                        // A limit refusal (a room over its daily allowance, a
                        // ban, a rate limit) is not a dropped link: the same
                        // hello would be refused again, and each refusal
                        // counts towards an address ban.
                        Ok(RelayControlMessage::Error(err))
                            if err.refusal() != RelayRefusal::Other =>
                        {
                            let refusal = err.refusal();
                            return RelayLoopExit::Refused(RefusedExit {
                                retry_after: relay_error_retry_after(&err),
                                error: err,
                                refusal,
                                reset_backoff: received_heartbeat_ack,
                            });
                        }
                        Ok(RelayControlMessage::Error(err)) => {
                            return RelayLoopExit::disconnected(
                                format!(
                                    "Relay server error ({}): {}",
                                    err.code.as_str(),
                                    redact_error(err.message)
                                ),
                                received_heartbeat_ack,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    async fn handle_bridge_message(
        &self,
        bridge: RelayBridgeMessage,
        sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    ) -> RelayBridgeMessage {
        let settings = self.get_settings().await;
        if bridge.room_id != settings.room_id {
            return bridge_error(
                &bridge,
                RelayErrorCode::InvalidRoom,
                "Relay bridge room does not match this PC client",
                false,
            );
        }

        match bridge.message.clone() {
            RelayControlMessage::Hello(hello) => self.handle_pair(bridge, hello, sessions).await,
            RelayControlMessage::Encrypted(frame)
                if matches!(
                    frame.kind,
                    RelayFrameKind::Command | RelayFrameKind::PairRequest
                ) =>
            {
                let session_id = frame.session_id.clone();
                let Some(session) = sessions.get_mut(&session_id) else {
                    return bridge_error(
                        &bridge,
                        RelayErrorCode::InvalidFrame,
                        "Relay command session is unknown",
                        false,
                    );
                };
                let (plaintext, binary) = match session.crypto.open_frame(&frame) {
                    Ok(opened) => (opened.envelope, opened.binary),
                    Err(err) => {
                        return bridge_error(
                            &bridge,
                            relay_error_code(&err),
                            "Relay command frame could not be decrypted",
                            false,
                        );
                    }
                };
                if frame.kind == RelayFrameKind::PairRequest {
                    // A claim is refused only once this session has actually
                    // authenticated as a paired device. Testing
                    // `remote_context` instead was wrong: `handle_pair` sets it
                    // whenever the Hello names a device the desktop already
                    // knows, which is exactly the re-pairing case, so a phone
                    // could pair once and never again — every later claim came
                    // back as `relay_invalid_frame`.
                    if session.remote_auth.is_some() {
                        return bridge_error(
                            &bridge,
                            RelayErrorCode::InvalidFrame,
                            "Relay pairing claim is only valid before Remote authentication",
                            false,
                        );
                    }
                    let Some(gateway) = self.inner.remote_gateway.as_ref() else {
                        return bridge_error(
                            &bridge,
                            RelayErrorCode::InvalidFrame,
                            "Relay pairing claim is unavailable without a RemoteGateway",
                            false,
                        );
                    };
                    let request = match serde_json::from_value::<RemoteClaimPairingOfferRequest>(
                        plaintext.business_payload_json,
                    ) {
                        Ok(request) => request,
                        Err(_) => {
                            return bridge_error(
                                &bridge,
                                RelayErrorCode::InvalidFrame,
                                "Relay pairing claim payload is invalid",
                                false,
                            );
                        }
                    };
                    let request_id = request.offer_id.clone();
                    let (payload, error) = match gateway.relay_claim_pairing_offer(request) {
                        Ok(response) => match serde_json::to_value(response) {
                            Ok(payload) => (Some(payload), None),
                            Err(_) => {
                                return bridge_error(
                                    &bridge,
                                    RelayErrorCode::InvalidFrame,
                                    "Relay pairing response could not be encoded",
                                    false,
                                );
                            }
                        },
                        Err(error) => (None, Some(RemoteProtocolError::from_error(error))),
                    };
                    let response = RemoteRpcResponseV2 {
                        request_id,
                        correlation_id: Some(bridge.correlation_id.clone()),
                        payload,
                        error,
                        metadata: RemoteRpcResultMetadata::default(),
                        completed_at_ms: unix_timestamp_ms(),
                    };
                    let encrypted = match session.crypto.seal_json(
                        RelayFrameKind::PairResponse,
                        Some(bridge.correlation_id.clone()),
                        serde_json::to_value(response).unwrap_or_default(),
                    ) {
                        Ok(encrypted) => encrypted,
                        Err(error) => {
                            return bridge_error(
                                &bridge,
                                relay_error_code(&error),
                                "Relay pairing response could not be encrypted",
                                false,
                            );
                        }
                    };
                    return RelayBridgeMessage {
                        correlation_id: bridge.correlation_id,
                        room_id: bridge.room_id,
                        message: RelayControlMessage::Encrypted(encrypted),
                    };
                }
                if self.inner.remote_gateway.is_some() && session.remote_context.is_none() {
                    return bridge_error(
                        &bridge,
                        RelayErrorCode::SessionRevoked,
                        "Relay session must complete pairing before Remote commands",
                        false,
                    );
                }
                // Whether the answer may be deflated inside the encryption:
                // the gateway's rule for what it answers, never for the
                // legacy dispatcher's envelopes.
                let mut compressible = false;
                let response_json = if let (Some(gateway), Some(context)) = (
                    self.inner.remote_gateway.as_ref(),
                    session.remote_context.as_ref(),
                ) {
                    if let Some(message) = opened_json_message(binary.as_ref(), &plaintext) {
                        match Box::pin(gateway.relay_process_json(
                            context,
                            message,
                            &session.subscriptions,
                            session.remote_auth.as_ref(),
                            None,
                            &mut session.attachment_tasks,
                        ))
                        .await
                        {
                            Ok(mut messages) if messages.len() == 1 => {
                                let reply = RelayRemoteOutbound::reply(messages.remove(0));
                                compressible = reply.is_compressible();
                                match reply {
                                    RelayRemoteOutbound::Json { message, .. } => {
                                        serde_json::to_value(message)
                                    }
                                    RelayRemoteOutbound::Binary(_) => {
                                        Err(serde_json::Error::io(std::io::Error::other(
                                            "legacy Relay bridge cannot return binary",
                                        )))
                                    }
                                }
                            }
                            Ok(_) => Err(serde_json::Error::io(std::io::Error::other(
                                "unexpected relay response count",
                            ))),
                            Err(_) => Err(serde_json::Error::io(std::io::Error::other(
                                "remote v2 relay dispatch failed",
                            ))),
                        }
                    } else if let Ok(bytes) =
                        opened_binary_payload(binary, &plaintext.business_payload_json)
                    {
                        match gateway
                            .relay_process_binary(
                                context,
                                &bytes,
                                &mut session.binary_sequences,
                                session.remote_auth.as_ref(),
                            )
                            .await
                        {
                            Ok(mut messages) if messages.len() == 1 => match messages.remove(0) {
                                RelayRemoteOutbound::Json {
                                    message,
                                    compressible: marked,
                                } => {
                                    compressible = marked;
                                    serde_json::to_value(message)
                                }
                                RelayRemoteOutbound::Binary(_) => {
                                    Err(serde_json::Error::io(std::io::Error::other(
                                        "legacy Relay bridge cannot return binary",
                                    )))
                                }
                            },
                            _ => Err(serde_json::Error::io(std::io::Error::other(
                                "remote v2 relay binary dispatch failed",
                            ))),
                        }
                    } else {
                        Err(serde_json::Error::io(std::io::Error::other(
                            "relay payload was not Remote v2",
                        )))
                    }
                } else {
                    let request = serde_json::from_value::<RemoteRequestEnvelope>(
                        plaintext.business_payload_json,
                    );
                    match request {
                        Ok(request) => serde_json::to_value(
                            Box::pin(self.inner.dispatcher.dispatch(request)).await,
                        ),
                        Err(error) => Err(error),
                    }
                };
                let response_json = match response_json {
                    Ok(response_json) => response_json,
                    Err(_) => {
                        return bridge_error(
                            &bridge,
                            RelayErrorCode::InvalidFrame,
                            "Remote response could not be encoded for Relay",
                            false,
                        );
                    }
                };
                let encrypted = match session.crypto.seal_json_with(
                    RelayFrameKind::Response,
                    Some(bridge.correlation_id.clone()),
                    response_json,
                    compressible,
                ) {
                    Ok(encrypted) => encrypted,
                    Err(err) => {
                        return bridge_error(
                            &bridge,
                            relay_error_code(&err),
                            "Remote response could not be encrypted for Relay",
                            false,
                        );
                    }
                };
                RelayBridgeMessage {
                    correlation_id: bridge.correlation_id,
                    room_id: bridge.room_id,
                    message: RelayControlMessage::Encrypted(encrypted),
                }
            }
            RelayControlMessage::Encrypted(_) => bridge_error(
                &bridge,
                RelayErrorCode::InvalidFrame,
                "Relay bridge command requires an encrypted command frame",
                false,
            ),
            _ => bridge_error(
                &bridge,
                RelayErrorCode::InvalidFrame,
                "Relay bridge message type is not supported by the PC client",
                false,
            ),
        }
    }

    /// Seals and returns everything the peers' lanes hold, ignoring the
    /// pacer, the way the writer would eventually send it.
    #[cfg(test)]
    async fn handle_peer_message(
        &self,
        peer: RelayPeerMessage,
        sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    ) -> Vec<RelayPeerMessage> {
        let mut responses = self.handle_peer_inbound(peer, sessions).await;
        let settings = self.get_settings().await;
        for session in sessions.values_mut() {
            let recipient = session.crypto.remote_peer_id().clone();
            while let Some((_, message)) = session.pacing.pop_next() {
                if let Ok(sealed) =
                    seal_peer_outbound(&settings, &recipient, &settings.room_id, session, message)
                {
                    responses.push(sealed);
                }
            }
        }
        responses
    }

    /// Handles one frame a peer sent through the Relay. Encrypted answers go
    /// onto the session's lanes; the plaintext replies returned here are sent
    /// at once.
    async fn handle_peer_inbound(
        &self,
        peer: RelayPeerMessage,
        sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    ) -> Vec<RelayPeerMessage> {
        if let RelayControlMessage::Error(error) = peer.message {
            if error.code == RelayErrorCode::PeerNotFound {
                let before = sessions.len();
                sessions
                    .retain(|_, session| session.crypto.remote_peer_id() != &peer.sender_peer_id);
                let evicted = before.saturating_sub(sessions.len());
                if evicted > 0 {
                    tracing::info!(
                        room_id = peer.room_id.as_str(),
                        peer_id = peer.sender_peer_id.as_str(),
                        evicted,
                        reason = error.message.as_str(),
                        "evicted disconnected relay peer session"
                    );
                }
            } else if matches!(
                error.code,
                RelayErrorCode::QueueLimit
                    | RelayErrorCode::BandwidthLimit
                    | RelayErrorCode::RateLimit
            ) {
                // The Relay's notice that it refused (dropped) one of our
                // frames to this peer at a limit (`sender_feedback_v1`).
                // The device opens frames strictly in counter order, so the
                // session cannot carry another encrypted frame: the next one
                // would fail `FrameOutOfOrder` on the device, and the lost
                // frame would never be acknowledged, leaving the window full
                // for good. End the session here and tell the device, which
                // ends its side on any `Error` frame and reconnects with a
                // fresh session, counter space and window, and catches up.
                // The shared bucket already holds for a bandwidth limit.
                tracing::info!(
                    room_id = peer.room_id.as_str(),
                    peer_id = peer.sender_peer_id.as_str(),
                    code = error.code.as_str(),
                    retry_after_ms = error.retry_after_ms,
                    "relay dropped a frame to this peer; resetting its session"
                );
                return reset_peer_sessions(
                    &self.get_settings().await,
                    sessions,
                    &peer.room_id,
                    &peer.sender_peer_id,
                    RELAY_FRAME_DROPPED_MESSAGE,
                )
                .into_iter()
                .collect();
            } else {
                tracing::debug!(
                    room_id = peer.room_id.as_str(),
                    peer_id = peer.sender_peer_id.as_str(),
                    code = error.code.as_str(),
                    reason = error.message.as_str(),
                    retry_after_ms = error.retry_after_ms,
                    "ignored inbound relay peer error"
                );
            }
            return Vec::new();
        }
        let settings = self.get_settings().await;
        let recipient_peer_id = peer.sender_peer_id.clone();
        let bridge = RelayBridgeMessage {
            correlation_id: match &peer.message {
                RelayControlMessage::Encrypted(frame) => frame
                    .correlation_id
                    .clone()
                    .unwrap_or_else(vibex_core::CorrelationId::new),
                _ => vibex_core::CorrelationId::new(),
            },
            room_id: peer.room_id.clone(),
            message: peer.message,
        };
        if !matches!(bridge.message, RelayControlMessage::Encrypted(_)) {
            let response = Box::pin(self.handle_bridge_message(bridge, sessions)).await;
            return vec![RelayPeerMessage {
                room_id: response.room_id,
                sender_peer_id: settings.pc_peer_id,
                recipient_peer_id,
                message: response.message,
            }];
        }
        Box::pin(self.handle_encrypted_peer_message(bridge, recipient_peer_id, sessions)).await
    }

    async fn handle_encrypted_peer_message(
        &self,
        bridge: RelayBridgeMessage,
        recipient_peer_id: RelayPeerId,
        sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    ) -> Vec<RelayPeerMessage> {
        let settings = self.get_settings().await;
        let RelayControlMessage::Encrypted(frame) = bridge.message.clone() else {
            return Vec::new();
        };
        let session_id = frame.session_id.clone();
        let Some(session) = sessions.get_mut(&session_id) else {
            return vec![peer_error(
                &settings,
                &recipient_peer_id,
                &bridge,
                RelayErrorCode::InvalidFrame,
                "Relay session is unknown",
            )];
        };
        let (plaintext, binary) = match session.crypto.open_frame(&frame) {
            Ok(opened) => (opened.envelope, opened.binary),
            Err(error) => {
                return vec![peer_error(
                    &settings,
                    &recipient_peer_id,
                    &bridge,
                    relay_error_code(&error),
                    "Relay frame could not be decrypted",
                )];
            }
        };
        let json_message = opened_json_message(binary.as_ref(), &plaintext);
        match &json_message {
            // The device read up to this frame: release it from the window.
            // It concerns this writer only, so the gateway never sees it.
            Some(RemoteJsonMessageV2::Control(vibex_core::RemoteControlMessageV2::FlowAck(
                ack,
            ))) => {
                session.pacing.on_ack(ack.received_counter, Instant::now());
                return Vec::new();
            }
            // Remember whether the answer is one a person is waiting on.
            Some(RemoteJsonMessageV2::RpcRequest(request)) => {
                session.pacing.note_request(request);
            }
            _ => {}
        }
        let (Some(gateway), Some(context)) = (
            self.inner.remote_gateway.as_ref(),
            session.remote_context.as_ref(),
        ) else {
            return vec![peer_error(
                &settings,
                &recipient_peer_id,
                &bridge,
                RelayErrorCode::InvalidFrame,
                "Relay v2 session is not attached to RemoteGateway",
            )];
        };
        let (result, authenticated_device_id) = if let Some(message) = json_message {
            let hello_auth = match &message {
                RemoteJsonMessageV2::Control(vibex_core::RemoteControlMessageV2::Hello(hello)) => {
                    hello.relay_auth.clone()
                }
                _ => None,
            };
            let is_hello = matches!(
                message,
                RemoteJsonMessageV2::Control(vibex_core::RemoteControlMessageV2::Hello(_))
            );
            let result = Box::pin(gateway.relay_process_json(
                context,
                message,
                &session.subscriptions,
                session.remote_auth.as_ref(),
                session.outbound_sender.as_ref(),
                &mut session.attachment_tasks,
            ))
            .await
            .map(|messages| {
                messages
                    .into_iter()
                    .map(RelayRemoteOutbound::reply)
                    .collect::<Vec<_>>()
            });
            // A hello the gateway accepted set the device's capabilities:
            // batch its live events if it reads `event_batch` frames.
            if is_hello && result.is_ok() {
                let event_batches = session
                    .subscriptions
                    .lock()
                    .map(|subscriptions| subscriptions.event_batches())
                    .unwrap_or(false);
                session.pacing.set_event_batch(event_batches);
            }
            let authenticated_device_id = if result.is_ok()
                && let Some(auth) = hello_auth
            {
                let device_id = auth.device_id.clone();
                session.remote_auth = Some(auth);
                Some(device_id)
            } else {
                None
            };
            (result, authenticated_device_id)
        } else if let Ok(bytes) = opened_binary_payload(binary, &plaintext.business_payload_json) {
            if session.remote_auth.is_none() {
                return vec![peer_error(
                    &settings,
                    &recipient_peer_id,
                    &bridge,
                    RelayErrorCode::SessionRevoked,
                    "Remote v2 Relay binary frame arrived before authentication",
                )];
            }
            let result = gateway
                .relay_process_binary(
                    context,
                    &bytes,
                    &mut session.binary_sequences,
                    session.remote_auth.as_ref(),
                )
                .await;
            (result, None)
        } else {
            (
                Err(VibexError::validation(
                    "remote_relay_payload_invalid",
                    "relay payload was not a Remote v2 JSON or binary frame",
                )),
                None,
            )
        };
        if let Some(device_id) = authenticated_device_id {
            evict_superseded_device_sessions(sessions, &session_id, &device_id);
        }
        let outbound = match result {
            Ok(outbound) => outbound,
            Err(error) => {
                let code = relay_error_code(&error);
                if code == RelayErrorCode::SessionRevoked {
                    sessions.remove(&session_id);
                }
                return vec![peer_error(
                    &settings,
                    &recipient_peer_id,
                    &bridge,
                    code,
                    "Remote v2 Relay session was rejected",
                )];
            }
        };
        if let Some(session) = sessions.get_mut(&session_id) {
            for message in outbound {
                session.pacing.enqueue(message);
            }
        }
        Vec::new()
    }

    fn install_session_outbound_forwarders(
        &self,
        sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
        sender: &mpsc::Sender<SessionOutbound>,
    ) {
        for (session_id, session) in sessions.iter_mut() {
            let priority = session.outbound.take();
            let bulk = session.bulk_outbound.take();
            if priority.is_none() && bulk.is_none() {
                continue;
            }
            // Replacing a forwarder aborts the previous one: it was still
            // holding the old receivers, and two forwarders for one session
            // would duplicate every frame.
            if let Some(previous) = session.forwarder.take() {
                previous.abort();
            }
            session.forwarder = Some(tokio::spawn(forward_session_outbound(
                session_id.clone(),
                priority,
                bulk,
                session.pacing.intake(),
                session.pacing.raw_binary(),
                sender.clone(),
            )));
        }
    }

    async fn handle_pair(
        &self,
        bridge: RelayBridgeMessage,
        hello: RelayHandshakeHello,
        sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    ) -> RelayBridgeMessage {
        let settings = self.get_settings().await;
        if hello.protocol_version != RelayProtocolVersion::foundation()
            || hello.room_id != bridge.room_id
        {
            return bridge_error(
                &bridge,
                RelayErrorCode::UnsupportedProtocol,
                "Relay pair request protocol or room is not supported",
                false,
            );
        }
        // A device can reconnect while the old synthetic RemoteGateway
        // outbound task is still draining. Keep only the newest crypto/session
        // context for that peer so asynchronous notifications cannot be sealed
        // with a stale room/session route.
        sessions.retain(|_, session| session.crypto.remote_peer_id() != &hello.peer_id);
        let session_id = RelaySessionId::new();
        let suite = match RelayCryptoSuite::negotiate(hello.crypto_suite.as_deref()) {
            Ok(suite) => suite,
            Err(err) => {
                return bridge_error(
                    &bridge,
                    relay_error_code(&err),
                    "Relay pair request crypto suite is not supported",
                    false,
                );
            }
        };
        let endpoint = hello.endpoint.as_deref();
        let session_config = RelaySessionConfig {
            room_id: bridge.room_id.clone(),
            session_id: session_id.clone(),
            local_peer_id: settings.pc_peer_id.clone(),
            remote_peer_id: hello.peer_id.clone(),
        };
        let mut pc_ephemeral = None;
        let mut session = match if suite == RelayCryptoSuite::DirectionalV2 {
            let device_ephemeral = hello.ephemeral_public_key.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "relay_ephemeral_key_required",
                    "Relay v2 hello requires a fresh ephemeral public key",
                )
            });
            let proof = hello.ephemeral_proof.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "relay_ephemeral_proof_required",
                    "Relay v2 hello requires an authenticated ephemeral key",
                )
            });
            device_ephemeral.and_then(|device_ephemeral| {
                proof.and_then(|proof| {
                    let transcript = relay_handshake_transcript(
                        hello.protocol_version,
                        hello.endpoint.as_deref().unwrap_or_default(),
                        &bridge.room_id,
                        None,
                        &hello.peer_id,
                        &hello.public_key,
                        device_ephemeral,
                        &settings.pc_peer_id,
                        &self.inner.keypair.public_key_base64(),
                        "",
                        None,
                        suite,
                    )?;
                    verify_relay_handshake_authentication_tag(
                        &self.inner.keypair,
                        &hello.public_key,
                        &transcript,
                        proof,
                    )?;
                    let ephemeral = RelayKeypair::generate();
                    let established = RelaySession::establish_with_ephemeral(
                        &ephemeral,
                        device_ephemeral,
                        session_config.clone(),
                        endpoint,
                        &self.inner.keypair.public_key_base64(),
                        &hello.public_key,
                    )?;
                    pc_ephemeral = Some(ephemeral);
                    Ok(established)
                })
            })
        } else {
            RelaySession::establish_with_suite(
                &self.inner.keypair,
                &hello.public_key,
                session_config,
                suite,
                endpoint,
            )
        } {
            Ok(session) => session,
            Err(err) => {
                return bridge_error(
                    &bridge,
                    relay_error_code(&err),
                    "Relay pair request could not establish an encrypted session",
                    false,
                );
            }
        };
        let supports_deflate = hello
            .capabilities
            .iter()
            .any(|capability| capability == RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1);
        session.set_compress_outbound(supports_deflate);
        // Terminal output and file chunks go as raw bytes to a device that
        // opens binary plaintexts, base64url-encoded to any other.
        let opens_binary = hello
            .capabilities
            .iter()
            .any(|capability| capability == RELAY_CAPABILITY_BINARY_V1);
        session.set_binary_outbound(opens_binary);
        // A device that acknowledges what it reads gets a flow window; any
        // other is paced at half rate.
        let acknowledges = hello
            .capabilities
            .iter()
            .any(|capability| capability == vibex_core::REMOTE_CAPABILITY_FLOW_ACK_V1);
        #[cfg(test)]
        let test_outbound = self
            .inner
            .test_outbound
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        #[cfg(not(test))]
        let test_outbound = None;
        sessions.insert(
            session_id.clone(),
            ActiveRelaySession {
                crypto: session,
                remote_context: None,
                remote_auth: None,
                subscriptions: Arc::new(std::sync::Mutex::new(
                    vibex_remote::GatewaySubscriptions::default(),
                )),
                binary_sequences: HashMap::new(),
                attachment_tasks: RelayAttachmentTasks::default(),
                outbound_sender: None,
                outbound: None,
                bulk_outbound: test_outbound,
                event_tasks: None,
                forwarder: None,
                pacing: PeerPacing::new(acknowledges, &self.current_pacing(), Instant::now())
                    .with_raw_binary(opens_binary),
            },
        );
        let mut ready = RelayHandshakeReady::new(
            bridge.room_id.clone(),
            session_id,
            settings.pc_peer_id,
            self.inner.keypair.public_key_base64(),
        );
        ready.role = RelayPeerRole::Pc;
        ready.transport_mode = vibex_core::RelayTransportMode::WebSocket;
        ready.crypto_suite = Some(suite.as_str().to_string());
        ready.ephemeral_public_key = pc_ephemeral.as_ref().map(RelayKeypair::public_key_base64);
        if let (Some(gateway), Some(device_id), Some(device_public_key)) = (
            self.inner.remote_gateway.as_ref(),
            hello.remote_device_id.as_ref(),
            hello.remote_device_identity_public_key.as_ref(),
        ) {
            match gateway.relay_handshake_context(
                device_id,
                device_public_key,
                hello.endpoint.as_deref().unwrap_or_default(),
            ) {
                Ok(context) => {
                    if let Some(session) = sessions.get_mut(&ready.session_id) {
                        session.remote_context = Some(context.clone());
                        if let Ok((sender, receiver, event_tasks)) =
                            gateway.relay_outbound(&context, session.subscriptions.clone())
                        {
                            let (bulk_sender, bulk_receiver) =
                                mpsc::channel(RELAY_BULK_CHANNEL_CAPACITY);
                            session.attachment_tasks.set_bulk_outbound(bulk_sender);
                            session.outbound_sender = Some(sender);
                            session.outbound = Some(receiver);
                            session.bulk_outbound = Some(bulk_receiver);
                            session.event_tasks = Some(event_tasks);
                        }
                    }
                    ready.proof_challenge = Some(context.proof_challenge);
                    ready.remote_session_epoch = Some(context.session_epoch);
                    ready.desktop_identity_public_key = Some(context.desktop_identity_public_key);
                    ready.permission_context_hash = Some(context.permission_context_hash);
                }
                Err(error) if error.code == "remote_device_unknown" => {
                    // A Relay-only first pairing has no Remote device record
                    // yet. Keep the outer E2EE session in a restricted state;
                    // only an encrypted PairRequest may be processed below.
                }
                Err(error) => {
                    sessions.remove(&ready.session_id);
                    return bridge_error(
                        &bridge,
                        if error.code == "remote_device_revoked" {
                            RelayErrorCode::SessionRevoked
                        } else {
                            RelayErrorCode::CryptoSetupFailed
                        },
                        "Relay device identity could not start a Remote v2 session",
                        false,
                    );
                }
            }
        } else if suite == RelayCryptoSuite::DirectionalV2 {
            sessions.remove(&ready.session_id);
            return bridge_error(
                &bridge,
                RelayErrorCode::CryptoSetupFailed,
                "Relay v2 pairing requires a bound Remote device identity",
                false,
            );
        }
        if suite == RelayCryptoSuite::DirectionalV2 {
            let permission_context = ready.permission_context_hash.as_deref();
            let device_ephemeral = hello.ephemeral_public_key.as_deref().unwrap_or_default();
            let pc_ephemeral_public = ready.ephemeral_public_key.as_deref().unwrap_or_default();
            match relay_transcript_hash_with_ephemeral(
                ready.protocol_version,
                hello.endpoint.as_deref().unwrap_or_default(),
                &ready.room_id,
                &ready.session_id,
                &hello.peer_id,
                &hello.public_key,
                device_ephemeral,
                &ready.peer_id,
                &ready.public_key,
                pc_ephemeral_public,
                permission_context,
                suite,
            ) {
                Ok(hash) => ready.transcript_hash = Some(hash),
                Err(_) => {
                    sessions.remove(&ready.session_id);
                    return bridge_error(
                        &bridge,
                        RelayErrorCode::CryptoSetupFailed,
                        "Relay handshake transcript could not be bound",
                        false,
                    );
                }
            }
            let proof_transcript = relay_handshake_transcript(
                ready.protocol_version,
                hello.endpoint.as_deref().unwrap_or_default(),
                &ready.room_id,
                Some(&ready.session_id),
                &hello.peer_id,
                &hello.public_key,
                device_ephemeral,
                &ready.peer_id,
                &ready.public_key,
                pc_ephemeral_public,
                permission_context,
                suite,
            );
            ready.ephemeral_proof = match proof_transcript.and_then(|transcript| {
                relay_handshake_authentication_tag(
                    &self.inner.keypair,
                    &hello.public_key,
                    &transcript,
                )
            }) {
                Ok(proof) => Some(proof),
                Err(_) => {
                    sessions.remove(&ready.session_id);
                    return bridge_error(
                        &bridge,
                        RelayErrorCode::CryptoSetupFailed,
                        "Relay handshake proof could not be created",
                        false,
                    );
                }
            };
        }
        RelayBridgeMessage {
            correlation_id: bridge.correlation_id,
            room_id: bridge.room_id.clone(),
            message: RelayControlMessage::Ready(ready),
        }
    }

    async fn set_status(&self, status: RelayClientStatus) {
        *self.inner.status.lock().await = status;
    }
}

enum RelayLoopExit {
    Stopped,
    Disconnected {
        reason: String,
        reset_backoff: bool,
    },
    /// The Relay refused the desktop at one of its limits.
    Refused(RefusedExit),
    Fatal {
        code: String,
        message: String,
    },
}

impl RelayLoopExit {
    fn disconnected(reason: impl Into<String>, reset_backoff: bool) -> Self {
        Self::Disconnected {
            reason: reason.into(),
            reset_backoff,
        }
    }
}

/// A refusal as `connect_once` reported it.
struct RefusedExit {
    error: RelayError,
    refusal: RelayRefusal,
    retry_after: Option<Duration>,
    /// The connection was healthy (a heartbeat was acknowledged) before the
    /// refusal, so earlier failures no longer escalate the backoff.
    reset_backoff: bool,
}

/// How long to wait after a refusal, and what the status says about it.
struct RefusalRetry {
    delay: Duration,
    code: String,
    message: String,
}

/// Picks the wait after a refusal and updates the retry counters.
///
/// A refusal that ends a healthy connection (one whose heartbeat the Relay
/// acknowledged) starts from a clean slate, like a healthy disconnect: a ban
/// long after the last one is a first strike again. The jitter is applied
/// before the message is written, so the wait it names is the wait the
/// status's `next_retry_at_ms` shows.
fn plan_refusal_retry(
    settings: &RelayClientSettings,
    backoff: RelayRefusalBackoff,
    reconnect_attempt: &mut u32,
    ban_strikes: &mut u32,
    refused: RefusedExit,
) -> RefusalRetry {
    let RefusedExit {
        error,
        refusal,
        retry_after,
        reset_backoff,
    } = refused;
    if reset_backoff {
        *reconnect_attempt = 0;
        *ban_strikes = 0;
    }
    match refusal {
        RelayRefusal::NetworkBlocked => {
            *ban_strikes = ban_strikes.saturating_add(1);
            let delay = with_jitter(
                retry_after
                    .unwrap_or_else(|| backoff.ban_delay(*ban_strikes))
                    .max(backoff.limit_floor.min(backoff.ban_initial)),
            );
            RefusalRetry {
                delay,
                code: RELAY_NETWORK_BLOCKED_CODE.to_string(),
                message: format!(
                    "The Relay has temporarily blocked this network after repeated limit violations; Vibex will try again in {}",
                    describe_delay(delay)
                ),
            }
        }
        RelayRefusal::DailyAllowanceExhausted => {
            let delay = with_jitter(
                retry_after
                    .unwrap_or_else(|| until_next_utc_day(unix_timestamp_ms()))
                    .max(backoff.limit_floor),
            );
            RefusalRetry {
                delay,
                code: RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE.to_string(),
                message: format!(
                    "The Relay's daily traffic allowance for this desktop is used up; Vibex will reconnect after it resets at 00:00 UTC (in {})",
                    describe_delay(delay)
                ),
            }
        }
        RelayRefusal::Limited | RelayRefusal::Other => {
            *reconnect_attempt = reconnect_attempt.saturating_add(1);
            let delay = with_jitter(
                retry_after
                    .unwrap_or_else(|| {
                        Duration::from_millis(reconnect_delay_ms(settings, *reconnect_attempt))
                    })
                    .max(backoff.limit_floor),
            );
            RefusalRetry {
                delay,
                code: error.code.as_str().to_string(),
                message: format!(
                    "The Relay refused the connection at one of its limits ({}); Vibex will try again in {}",
                    redact_error(error.message),
                    describe_delay(delay)
                ),
            }
        }
    }
}

/// Moves one session's gateway frames to the Relay writer.
///
/// `priority` (interactive responses, events, keepalives, `Close`) is always
/// read. `bulk` (background responses, binary streams) is read only while
/// the peer's queued bulk frames are under `PeerIntake`'s limit, and each
/// bulk frame is counted there before it is handed on, so a burst cannot
/// slip past the limit while it is in transit. Nothing on `priority` ever
/// waits behind bulk traffic.
async fn forward_session_outbound(
    session_id: RelaySessionId,
    mut priority: Option<mpsc::Receiver<RelayRemoteOutbound>>,
    mut bulk: Option<mpsc::Receiver<RelayRemoteOutbound>>,
    intake: Arc<relay_pacer::PeerIntake>,
    raw_binary: bool,
    sender: mpsc::Sender<SessionOutbound>,
) {
    async fn next(
        receiver: Option<&mut mpsc::Receiver<RelayRemoteOutbound>>,
    ) -> Option<RelayRemoteOutbound> {
        match receiver {
            Some(receiver) => receiver.recv().await,
            None => std::future::pending().await,
        }
    }
    let has_priority = priority.is_some();
    let has_bulk = bulk.is_some();
    loop {
        let outbound = tokio::select! {
            biased;
            message = next(priority.as_mut()), if has_priority => {
                let Some(message) = message else {
                    break;
                };
                SessionOutbound {
                    session_id: session_id.clone(),
                    message,
                    bulk_bytes: None,
                }
            }
            message = async {
                intake.admit().await;
                next(bulk.as_mut()).await
            }, if has_bulk => {
                let Some(message) = message else {
                    break;
                };
                let bytes = relay_pacer::estimate_sealed_bytes(&message, raw_binary);
                intake.reserve(bytes);
                SessionOutbound {
                    session_id: session_id.clone(),
                    message,
                    bulk_bytes: Some(bytes),
                }
            }
            else => break,
        };
        if sender.send(outbound).await.is_err() {
            break;
        }
    }
}

/// What the pacer lets the writer do next.
enum PacedFrame {
    /// Send this sealed frame now.
    Send(String),
    /// Nothing may go now; look again at this time (`None`: when something
    /// arrives).
    Wait(Option<Instant>),
    /// This peer's window stalled; its sessions must be reset.
    Reset(RelayPeerId),
}

/// Picks, seals and accounts the next frame for the Relay.
///
/// Among the peers whose window (or, without acknowledgements, own bucket)
/// lets their next frame go, the most urgent lane goes first, and peers on the same lane take turns. The
/// frame is sealed only once the peer's window and the shared bucket both let
/// it go, so Relay frame counters leave in order and nothing sealed ever
/// waits.
fn next_paced_frame(
    settings: &RelayClientSettings,
    sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    bucket: &std::sync::Mutex<TokenBucket>,
    served: &mut u64,
) -> PacedFrame {
    let now = Instant::now();
    let mut wake: Option<Instant> = None;
    let mut wake_at = |at: Instant| {
        wake = Some(wake.map_or(at, |held: Instant| held.min(at)));
    };
    let mut candidates: Vec<(relay_pacer::Lane, u64, RelaySessionId)> = Vec::new();
    for (session_id, session) in sessions.iter_mut() {
        let Some((lane, bytes)) = session.pacing.peek_next() else {
            continue;
        };
        // A live event for a device that reads batches waits a moment for
        // the events that may follow it (`event_batch_v1`).
        if let Some(at) = session.pacing.hold_until(now) {
            wake_at(at);
            continue;
        }
        match session.pacing.fits(lane, bytes, now) {
            Ok(()) => candidates.push((lane, session.pacing.last_served(), session_id.clone())),
            Err(relay_pacer::Blocked::Until(at)) => wake_at(at),
            // An acknowledgement arrives as an inbound frame, which wakes
            // the loop; without one, look again when the window would stall.
            Err(relay_pacer::Blocked::Window { stall_at }) => wake_at(stall_at),
            Err(relay_pacer::Blocked::Stalled) => {
                return PacedFrame::Reset(session.crypto.remote_peer_id().clone());
            }
        }
    }
    candidates.sort();
    for (_, _, session_id) in candidates {
        let Some(session) = sessions.get_mut(&session_id) else {
            continue;
        };
        let Some((lane, bytes)) = session.pacing.peek_next() else {
            continue;
        };
        // Control frames are charged but never wait (`Lane::Control`).
        let shared_wait = if lane == relay_pacer::Lane::Control {
            Duration::ZERO
        } else {
            bucket
                .lock()
                .map(|mut bucket| bucket.wait_for(bytes, now))
                .unwrap_or_default()
        };
        if !shared_wait.is_zero() {
            wake_at(now + shared_wait);
            return PacedFrame::Wait(wake);
        }
        let Some((_, message)) = session.pacing.pop_next() else {
            continue;
        };
        let recipient = session.crypto.remote_peer_id().clone();
        let sealed = seal_peer_outbound(settings, &recipient, &settings.room_id, session, message)
            .and_then(|peer| {
                let counter = match &peer.message {
                    RelayControlMessage::Encrypted(frame) => Some(frame.counter),
                    _ => None,
                };
                serde_json::to_string(&peer)
                    .map(|text| (text, counter))
                    .map_err(|_| {
                        VibexError::validation(
                            "remote_relay_frame_encode_failed",
                            "Relay session frame could not be encoded",
                        )
                    })
            });
        match sealed {
            Ok((text, counter)) => {
                *served = served.saturating_add(1);
                session.pacing.on_sent(counter, text.len(), now, *served);
                charge(bucket, text.len());
                return PacedFrame::Send(text);
            }
            Err(error) => {
                // The frame cannot be sent at all; the writer has always
                // dropped such a frame.
                tracing::warn!(
                    code = error.code.as_str(),
                    "relay pacer could not seal an outbound frame"
                );
                return PacedFrame::Wait(Some(now));
            }
        }
    }
    PacedFrame::Wait(wake)
}

/// Spends `bytes` from the shared bucket for a frame sent outside the lanes
/// (heartbeats, pongs, pairing and bridge replies): small, but the Relay
/// counts them.
fn charge(bucket: &std::sync::Mutex<TokenBucket>, bytes: usize) {
    if let Ok(mut bucket) = bucket.lock() {
        bucket.take(bytes, Instant::now());
    }
}

/// Sends a plaintext peer message at once, charged to the shared bucket.
async fn send_plaintext<S>(
    writer: &mut S,
    bucket: &std::sync::Mutex<TokenBucket>,
    message: &RelayPeerMessage,
) -> bool
where
    S: SinkExt<Message> + Unpin,
{
    let Ok(encoded) = serde_json::to_string(message) else {
        return false;
    };
    charge(bucket, encoded.len());
    send_ws_message(writer, Message::Text(encoded.into())).await
}

/// Why the desktop ended a device's session after the Relay dropped a frame
/// to it.
const RELAY_FRAME_DROPPED_MESSAGE: &str =
    "the Relay dropped a frame to this device; reconnect to resume";
/// Why the desktop ended a device's session whose flow window stalled.
const RELAY_WINDOW_STALLED_MESSAGE: &str =
    "this device acknowledged nothing for too long; reconnect to resume";

/// Ends every session with `peer_id` whose encrypted frame order can no
/// longer hold (a frame to it was lost), and returns the plaintext `Error`
/// that tells the device so; `None` when there was no such session.
///
/// The device ends its side on any `Error` frame and reconnects with a fresh
/// Relay session, which starts a new counter space and flow window, and
/// catches up on what it missed. Dropping the sessions stops their gateway
/// pumps and frees whatever waited in their lanes. Should the `Error` itself
/// be lost, the device's next encrypted frame reaches no session and is
/// answered with an `Error` anyway.
fn reset_peer_sessions(
    settings: &RelayClientSettings,
    sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    room_id: &RelayRoomId,
    peer_id: &RelayPeerId,
    reason: &'static str,
) -> Option<RelayPeerMessage> {
    let before = sessions.len();
    sessions.retain(|_, session| session.crypto.remote_peer_id() != peer_id);
    let reset = before.saturating_sub(sessions.len());
    if reset == 0 {
        return None;
    }
    tracing::info!(
        room_id = room_id.as_str(),
        peer_id = peer_id.as_str(),
        reset,
        reason,
        "reset relay peer session"
    );
    Some(RelayPeerMessage {
        room_id: room_id.clone(),
        sender_peer_id: settings.pc_peer_id.clone(),
        recipient_peer_id: peer_id.clone(),
        message: RelayControlMessage::Error(
            RelayError::new(RelayErrorCode::FrameOutOfOrder, reason).retryable(true),
        ),
    })
}

async fn send_ws_message<S>(writer: &mut S, message: Message) -> bool
where
    S: SinkExt<Message> + Unpin,
{
    matches!(
        tokio::time::timeout(RELAY_WS_WRITE_TIMEOUT, writer.send(message)).await,
        Ok(Ok(()))
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayWaitKind {
    Disconnect,
    Refusal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayWaitOutcome {
    Elapsed,
    ReconnectNow,
    Stopped,
}

#[derive(Debug)]
enum RelayWsConnectError {
    Http {
        status: reqwest::StatusCode,
        relay_error: Option<RelayError>,
        retry_after: Option<Duration>,
    },
    Transport(String),
}

fn relay_ws_http_url(ws_url: &str) -> Result<String, RelayWsConnectError> {
    if let Some(rest) = ws_url.strip_prefix("ws://") {
        Ok(format!("http://{rest}"))
    } else if let Some(rest) = ws_url.strip_prefix("wss://") {
        Ok(format!("https://{rest}"))
    } else if ws_url.starts_with("http://") || ws_url.starts_with("https://") {
        Ok(ws_url.to_string())
    } else {
        Err(RelayWsConnectError::Transport(
            "Relay WebSocket URL must use ws or wss".to_string(),
        ))
    }
}

/// Dials the Relay WebSocket through the process-wide `network_proxy` client so
/// system proxies, custom HTTP/HTTPS/SOCKS5 proxies, and bypass rules apply the
/// same way they do for `/api/info` probes.
async fn connect_relay_websocket(
    ws_url: &str,
) -> Result<WebSocketStream<reqwest::Upgraded>, RelayWsConnectError> {
    let builder =
        crate::network_proxy::async_client_builder().map_err(RelayWsConnectError::Transport)?;
    connect_relay_websocket_with_builder(ws_url, builder).await
}

async fn connect_relay_websocket_with_builder(
    ws_url: &str,
    builder: reqwest::ClientBuilder,
) -> Result<WebSocketStream<reqwest::Upgraded>, RelayWsConnectError> {
    let http_url = relay_ws_http_url(ws_url)?;
    // Force HTTP/1.1 (and TLS ALPN `http/1.1`) so RFC 6455 Upgrade works over
    // TLS tunnels and proxies. Leave total request timeout unset so the
    // upgraded stream stays alive; handshake time is bounded by the caller.
    let client = builder
        .http1_only()
        .connect_timeout(RELAY_WS_CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .tcp_nodelay(true)
        .tcp_keepalive(Some(RELAY_WS_TCP_KEEPALIVE))
        .build()
        .map_err(|err| RelayWsConnectError::Transport(format_reqwest_error(err)))?;

    let ws_key = generate_key();
    let response = client
        .get(&http_url)
        .version(reqwest::Version::HTTP_11)
        .header(reqwest::header::CONNECTION, "Upgrade")
        .header(reqwest::header::UPGRADE, "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", &ws_key)
        .send()
        .await
        .map_err(|err| RelayWsConnectError::Transport(format_reqwest_error(err)))?;

    let status = response.status();
    if status != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        let retry_after = parse_retry_after_header(response.headers());
        let body = read_bounded_ws_error_body(response).await;
        let relay_error = serde_json::from_slice::<RelayError>(&body).ok();
        return Err(RelayWsConnectError::Http {
            status,
            relay_error,
            retry_after,
        });
    }

    if !header_contains_token(response.headers(), reqwest::header::UPGRADE, "websocket")
        || !header_contains_token(response.headers(), reqwest::header::CONNECTION, "upgrade")
    {
        return Err(RelayWsConnectError::Transport(
            "Relay WebSocket upgrade response missed Upgrade/Connection headers".to_string(),
        ));
    }

    let expected_accept = derive_accept_key(ws_key.as_bytes());
    let actual_accept = response
        .headers()
        .get("sec-websocket-accept")
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    if actual_accept != Some(expected_accept.as_str()) {
        return Err(RelayWsConnectError::Transport(
            "Relay WebSocket upgrade response had an invalid Sec-WebSocket-Accept header"
                .to_string(),
        ));
    }

    let upgraded = response
        .upgrade()
        .await
        .map_err(|err| RelayWsConnectError::Transport(format_reqwest_error(err)))?;
    Ok(WebSocketStream::from_raw_socket(upgraded, Role::Client, None).await)
}

fn header_contains_token(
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

async fn read_bounded_ws_error_body(mut response: reqwest::Response) -> Vec<u8> {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = RELAY_WS_ERROR_BODY_MAX_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if body.len() >= RELAY_WS_ERROR_BODY_MAX_BYTES {
            break;
        }
    }
    body
}

fn format_reqwest_error(err: reqwest::Error) -> String {
    let mut deepest: Option<String> = None;
    let mut current = std::error::Error::source(&err);
    while let Some(source) = current {
        let text = source.to_string();
        if !text.trim().is_empty() {
            deepest = Some(text);
        }
        current = source.source();
    }
    let message = deepest.unwrap_or_else(|| err.without_url().to_string());
    scrub_url_credentials(&message)
}

fn scrub_url_credentials(input: &str) -> String {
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

/// The wait a refusal's body asks for (`retryAfterMs`, else `bannedUntilMs`),
/// when the Relay sent one. Relays before these fields send neither. A zero
/// wait (a `bannedUntilMs` already past by this clock, or `retryAfterMs: 0`)
/// is no hint, so the caller still falls back to `Retry-After`.
fn relay_error_retry_after(error: &RelayError) -> Option<Duration> {
    error
        .retry_after(unix_timestamp_ms())
        .filter(|wait| !wait.is_zero())
        .map(|wait| wait.min(RELAY_MAX_RETRY_AFTER))
}

/// `Retry-After` (in seconds) on a refused WebSocket upgrade, when present.
fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let seconds = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    Some(Duration::from_secs(seconds).clamp(Duration::from_secs(1), RELAY_MAX_RETRY_AFTER))
}

/// Time until the next 00:00 UTC, when the Relay resets daily allowances.
fn until_next_utc_day(now_ms: i64) -> Duration {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let next = (now_ms.div_euclid(DAY_MS) + 1) * DAY_MS;
    Duration::from_millis(u64::try_from(next - now_ms).unwrap_or(0))
}

/// Adds up to 20 % so desktops refused together do not come back together.
fn with_jitter(delay: Duration) -> Duration {
    use std::hash::BuildHasher as _;
    let random = std::collections::hash_map::RandomState::new().hash_one(unix_timestamp_ms());
    let spread = delay.as_millis() / 5;
    if spread == 0 {
        return delay;
    }
    let extra = u64::try_from(u128::from(random) % spread).unwrap_or(0);
    delay.saturating_add(Duration::from_millis(extra))
}

fn describe_delay(delay: Duration) -> String {
    let minutes = delay.as_secs().div_ceil(60);
    match minutes {
        0..=1 => format!("{} s", delay.as_secs().max(1)),
        2..=119 => format!("{minutes} min"),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

fn normalize_optional_url(value: Option<String>) -> VibexResult<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim().trim_end_matches('/').to_string();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let _ = relay_websocket_url(&trimmed)?;
    Ok(Some(trimmed))
}

fn validate_positive_ms(value: u64, code: &'static str) -> VibexResult<u64> {
    if value == 0 {
        return Err(VibexError::validation(
            code,
            "Relay duration settings must be greater than zero",
        ));
    }
    Ok(value)
}

fn relay_websocket_url(relay_url: &str) -> VibexResult<String> {
    let trimmed = relay_url.trim().trim_end_matches('/');
    let base = if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
        trimmed.to_string()
    } else {
        return Err(VibexError::validation(
            "relay_url_invalid",
            "Relay URL must use http, https, ws, or wss",
        ));
    };
    Ok(format!("{base}/ws"))
}

fn relay_info_url(relay_url: &str) -> Option<String> {
    let trimmed = relay_url.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_suffix("/ws").unwrap_or(trimmed);
    let base = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        let rest = trimmed.strip_prefix("wss://")?;
        format!("https://{rest}")
    };
    Some(format!("{base}/api/info"))
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayPolicyInfoProbe {
    #[serde(default)]
    features: RelayPolicyFeaturesProbe,
    #[serde(default)]
    limits: RelayAdvertisedLimits,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayPolicyFeaturesProbe {
    #[serde(default = "default_true")]
    phone_live_preview: bool,
}

impl Default for RelayPolicyFeaturesProbe {
    fn default() -> Self {
        Self {
            phone_live_preview: true,
        }
    }
}

async fn fetch_relay_policy(
    client: &reqwest::Client,
    info_url: &str,
) -> Option<RelayPolicyInfoProbe> {
    let response = client.get(info_url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<RelayPolicyInfoProbe>().await.ok()
}

fn reconnect_delay_ms(settings: &RelayClientSettings, attempt: u32) -> u64 {
    let exponent = attempt.saturating_sub(1).min(16);
    let multiplier = 1_u64 << exponent;
    settings
        .reconnect_initial_ms
        .saturating_mul(multiplier)
        .min(settings.reconnect_max_ms)
        .max(1)
}

fn bridge_error(
    bridge: &RelayBridgeMessage,
    code: RelayErrorCode,
    message: &'static str,
    retryable: bool,
) -> RelayBridgeMessage {
    RelayBridgeMessage {
        correlation_id: bridge.correlation_id.clone(),
        room_id: bridge.room_id.clone(),
        message: RelayControlMessage::Error(
            RelayError::new(code, message)
                .with_correlation_id(bridge.correlation_id.clone())
                .retryable(retryable),
        ),
    }
}

fn peer_error(
    settings: &RelayClientSettings,
    recipient_peer_id: &RelayPeerId,
    bridge: &RelayBridgeMessage,
    code: RelayErrorCode,
    message: &'static str,
) -> RelayPeerMessage {
    RelayPeerMessage {
        room_id: bridge.room_id.clone(),
        sender_peer_id: settings.pc_peer_id.clone(),
        recipient_peer_id: recipient_peer_id.clone(),
        message: RelayControlMessage::Error(
            RelayError::new(code, message)
                .with_correlation_id(bridge.correlation_id.clone())
                .retryable(false),
        ),
    }
}

fn evict_superseded_device_sessions(
    sessions: &mut HashMap<RelaySessionId, ActiveRelaySession>,
    keep_session_id: &RelaySessionId,
    device_id: &vibex_core::DeviceId,
) {
    // A device that reconnects with a fresh ephemeral Relay peer ID
    // (for example after a proxy/VPN drop) leaves its previous session
    // under the old peer ID. Evict the superseded session only after
    // `RemoteHello` authentication succeeds so stale forwarders and
    // event pumps stop sealing frames for the dead route.
    sessions.retain(|other_id, other| {
        other_id == keep_session_id
            || other.remote_auth.as_ref().map(|auth| &auth.device_id) != Some(device_id)
    });
}

fn seal_peer_outbound(
    settings: &RelayClientSettings,
    recipient_peer_id: &RelayPeerId,
    room_id: &RelayRoomId,
    session: &mut ActiveRelaySession,
    message: RelayRemoteOutbound,
) -> VibexResult<RelayPeerMessage> {
    let encrypted = match message {
        RelayRemoteOutbound::Json {
            message,
            compressible,
        } => {
            let correlation_id = match &message {
                RemoteJsonMessageV2::RpcRequest(request) => request.correlation_id.clone(),
                RemoteJsonMessageV2::RpcResponse(response) => response.correlation_id.clone(),
                RemoteJsonMessageV2::Event(event) => event.correlation_id.clone(),
                RemoteJsonMessageV2::DeviceRpcRequest(request) => {
                    vibex_core::CorrelationId::parse(request.request_id.as_str()).ok()
                }
                RemoteJsonMessageV2::DeviceRpcResponse(response) => {
                    vibex_core::CorrelationId::parse(response.request_id.as_str()).ok()
                }
                RemoteJsonMessageV2::RpcResponseChunk(_)
                | RemoteJsonMessageV2::EventBatch(_)
                | RemoteJsonMessageV2::DeviceEvent(_)
                | RemoteJsonMessageV2::Control(_)
                | RemoteJsonMessageV2::Unknown => None,
            };
            let payload = serde_json::to_value(message).map_err(|_| {
                VibexError::validation(
                    "remote_relay_response_encode_failed",
                    "Remote v2 Relay response could not be encoded",
                )
            })?;
            // Deflated (`plaintext_deflate_v1`) only when the gateway
            // marked it compressible: never an answer that carries a secret.
            session.crypto.seal_json_with(
                RelayFrameKind::Response,
                correlation_id,
                payload,
                compressible,
            )?
        }
        // Raw bytes to a device that advertised `relay_binary_v1`, the
        // base64url envelope to any other (`RelaySession::seal_binary`).
        RelayRemoteOutbound::Binary(bytes) => {
            session
                .crypto
                .seal_binary(RelayFrameKind::Event, None, &bytes)?
        }
    };
    Ok(RelayPeerMessage {
        room_id: room_id.clone(),
        sender_peer_id: settings.pc_peer_id.clone(),
        recipient_peer_id: recipient_peer_id.clone(),
        message: RelayControlMessage::Encrypted(encrypted),
    })
}

/// The Remote v2 JSON message an opened frame carries, if it carries one.
///
/// A frame with raw bytes (`relay_binary_v1`) carries none, whatever its
/// envelope says: a well-formed one holds `{"encoding":
/// "remote_binary_raw"}`, and one that also held a JSON message would
/// otherwise have that message handled and its bytes silently dropped. It
/// goes to [`opened_binary_payload`] instead, which refuses it unless the
/// envelope is the binary one.
fn opened_json_message(
    binary: Option<&Vec<u8>>,
    plaintext: &RelayPlaintextEnvelope,
) -> Option<RemoteJsonMessageV2> {
    if binary.is_some() {
        return None;
    }
    serde_json::from_value::<RemoteJsonMessageV2>(plaintext.business_payload_json.clone()).ok()
}

/// The binary payload of an opened frame: the raw bytes of a
/// `relay_binary_v1` plaintext, or the base64url envelope older devices send.
fn opened_binary_payload(
    binary: Option<Vec<u8>>,
    payload: &serde_json::Value,
) -> Result<Vec<u8>, ()> {
    match binary {
        // Raw bytes come only with the binary envelope: a frame that pairs
        // them with anything else (a JSON message) is malformed.
        Some(bytes)
            if payload.get("encoding").and_then(serde_json::Value::as_str)
                == Some(vibex_relay::RELAY_BINARY_PLAINTEXT_ENCODING) =>
        {
            Ok(bytes)
        }
        Some(_) => Err(()),
        None => decode_remote_binary_payload(payload),
    }
}

fn decode_remote_binary_payload(value: &serde_json::Value) -> Result<Vec<u8>, ()> {
    use base64::Engine as _;
    let object = value.as_object().ok_or(())?;
    if object.get("encoding").and_then(serde_json::Value::as_str) != Some("remote_binary_base64url")
    {
        return Err(());
    }
    let encoded = object
        .get("bytes")
        .and_then(serde_json::Value::as_str)
        .ok_or(())?;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| ())
}

fn relay_error_code(error: &VibexError) -> RelayErrorCode {
    match error.code.as_str() {
        "relay_unsupported_protocol" => RelayErrorCode::UnsupportedProtocol,
        "relay_invalid_room" => RelayErrorCode::InvalidRoom,
        "relay_invalid_correlation" => RelayErrorCode::InvalidCorrelation,
        "relay_crypto_setup_failed" => RelayErrorCode::CryptoSetupFailed,
        "relay_decrypt_failed" => RelayErrorCode::DecryptFailed,
        "relay_replay_detected" => RelayErrorCode::ReplayDetected,
        "relay_frame_out_of_order" => RelayErrorCode::FrameOutOfOrder,
        // A hello that fails its role or identity check is not a bad frame
        // the device may resend: the session it opened is evicted so nothing
        // it registered outlives the failure.
        "remote_device_revoked"
        | "remote_device_unknown"
        | "remote_device_identity_mismatch"
        | "remote_device_identity_required"
        | "remote_device_identity_key_invalid"
        | "remote_device_identity_proof_invalid"
        | "remote_device_role_mismatch"
        | "remote_relay_session_epoch_stale"
        | "remote_permission_context_changed" => RelayErrorCode::SessionRevoked,
        _ => RelayErrorCode::InvalidFrame,
    }
}

fn redact_error(message: String) -> String {
    if message.is_empty() {
        "Relay transport failed".to_string()
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_agent::AgentManager;
    use vibex_core::{
        AgentId, CorrelationId, RemoteAgentRequest, RemoteAgentSendMessageRequest,
        RemoteAgentSessionListRequest, RemoteAgentSessionListResponse, RemoteAuthProof,
        RemoteClaimPairingCodeRequest, RemoteCreatePairingCodeRequest, RemoteDevicePermissionLevel,
        RemoteEnvelopeStatus, RemoteOperationKind, RemoteResponseEnvelope, RequestId,
        SendAgentMessageRequest, SessionRuntimeSelection, UserMessageDelivery, WorkspaceMode,
    };
    use vibex_db::{
        RemoteDeviceRepository, SessionRepository, WorkspaceRepository, apply_migrations,
        open_database,
    };
    use vibex_remote::{RemoteServiceConfig, RemoteTrustService};

    #[tokio::test]
    async fn default_settings_and_status_are_disabled() {
        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));

        let settings = runtime.get_settings().await;
        let status = runtime.get_status().await;

        assert!(!settings.enabled);
        assert_eq!(status.state, RelayClientConnectionState::Disabled);
        assert_eq!(status.room_id, settings.room_id);
    }

    #[test]
    fn hello_role_and_identity_failures_evict_the_relay_session() {
        for code in [
            "remote_device_role_mismatch",
            "remote_device_identity_proof_invalid",
            "remote_device_identity_required",
            "remote_device_identity_key_invalid",
            "remote_device_identity_mismatch",
        ] {
            assert_eq!(
                relay_error_code(&VibexError::new(
                    vibex_core::ErrorCategory::Permission,
                    code,
                    "rejected",
                )),
                RelayErrorCode::SessionRevoked,
                "{code}"
            );
        }
        // A frame a worker may not send is refused without evicting it.
        assert_eq!(
            relay_error_code(&VibexError::new(
                vibex_core::ErrorCategory::Permission,
                "remote_device_role_frame_forbidden",
                "rejected",
            )),
            RelayErrorCode::InvalidFrame
        );
    }

    #[tokio::test]
    async fn start_when_disabled_does_not_connect() {
        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));

        let status = runtime.start().await.unwrap();

        assert_eq!(status.state, RelayClientConnectionState::Disabled);
        assert_eq!(
            runtime.get_status().await.state,
            RelayClientConnectionState::Disabled
        );
    }

    #[tokio::test]
    async fn pair_and_command_dispatch_through_remote_dispatcher() {
        let (db_path, manager) = test_agent_manager("relay-command");
        let session = create_mock_session(&manager, "Relay command").await;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Phone");
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager);
        let runtime = RelayClientRuntime::new(dispatcher);
        let settings = runtime.get_settings().await;
        let mobile_keypair = RelayKeypair::from_private_key_bytes([9_u8; 32]);
        let mobile_peer_id = RelayPeerId::new();
        let mut pc_sessions = HashMap::new();
        let pair_correlation_id = CorrelationId::new();
        let pair = RelayBridgeMessage {
            correlation_id: pair_correlation_id.clone(),
            room_id: settings.room_id.clone(),
            message: RelayControlMessage::Hello(RelayHandshakeHello::new(
                settings.room_id.clone(),
                mobile_peer_id.clone(),
                mobile_keypair.public_key_base64(),
            )),
        };

        let ready_bridge = runtime.handle_bridge_message(pair, &mut pc_sessions).await;
        let RelayControlMessage::Ready(ready) = ready_bridge.message else {
            panic!("expected relay ready response");
        };
        assert_eq!(ready_bridge.correlation_id, pair_correlation_id);
        assert_eq!(ready.room_id, settings.room_id);
        assert_eq!(pc_sessions.len(), 1);

        let mut mobile_session = RelaySession::establish(
            &mobile_keypair,
            &ready.public_key,
            RelaySessionConfig {
                room_id: settings.room_id.clone(),
                session_id: ready.session_id,
                local_peer_id: mobile_peer_id,
                remote_peer_id: settings.pc_peer_id.clone(),
            },
        )
        .unwrap();
        let command_correlation_id = CorrelationId::new();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession).with_payload(
            serde_json::to_value(RemoteAgentRequest::ListSessions(
                RemoteAgentSessionListRequest {
                    auth,
                    include_archived: Some(false),
                    timeline_limit: Some(10),
                },
            ))
            .unwrap(),
        );
        let command_frame = mobile_session
            .seal_json(
                RelayFrameKind::Command,
                Some(command_correlation_id.clone()),
                serde_json::to_value(request).unwrap(),
            )
            .unwrap();
        let command = RelayBridgeMessage {
            correlation_id: command_correlation_id.clone(),
            room_id: settings.room_id.clone(),
            message: RelayControlMessage::Encrypted(command_frame),
        };

        let response_bridge = runtime
            .handle_bridge_message(command, &mut pc_sessions)
            .await;
        let RelayControlMessage::Encrypted(response_frame) = response_bridge.message else {
            panic!("expected encrypted relay response");
        };
        assert_eq!(response_bridge.correlation_id, command_correlation_id);
        let opened = mobile_session.open_json(&response_frame).unwrap();
        let response: RemoteResponseEnvelope =
            serde_json::from_value(opened.business_payload_json).unwrap();
        let payload: RemoteAgentSessionListResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(payload.sessions.len(), 1);
        assert_eq!(payload.sessions[0].session.id, session.id);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn revoked_device_fails_after_relay_decrypt_without_plaintext_leak() {
        let (db_path, manager) = test_agent_manager("relay-revoked");
        let session = create_mock_session(&manager, "Relay revoked").await;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Phone");
        revoke_device(&db_path, &auth);
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager);
        let runtime = RelayClientRuntime::new(dispatcher);
        let (mut mobile_session, mut pc_sessions, settings) = pair_mobile(&runtime).await;
        let command_correlation_id = CorrelationId::new();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession).with_payload(
            serde_json::to_value(RemoteAgentRequest::ListSessions(
                RemoteAgentSessionListRequest {
                    auth,
                    include_archived: Some(false),
                    timeline_limit: Some(10),
                },
            ))
            .unwrap(),
        );
        let command_frame = mobile_session
            .seal_json(
                RelayFrameKind::Command,
                Some(command_correlation_id.clone()),
                serde_json::to_value(request).unwrap(),
            )
            .unwrap();

        let response_bridge = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: command_correlation_id,
                    room_id: settings.room_id,
                    message: RelayControlMessage::Encrypted(command_frame),
                },
                &mut pc_sessions,
            )
            .await;
        let RelayControlMessage::Encrypted(response_frame) = response_bridge.message else {
            panic!("expected encrypted relay response");
        };
        let opened = mobile_session.open_json(&response_frame).unwrap();
        let response: RemoteResponseEnvelope =
            serde_json::from_value(opened.business_payload_json).unwrap();
        let error = response.error.unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Error);
        assert_eq!(error.code, "remote_device_revoked");
        assert!(!format!("{response_frame:?}").contains(&session.title));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn under_permissioned_relay_command_returns_encrypted_remote_error() {
        let (db_path, manager) = test_agent_manager("relay-denied");
        let session = create_mock_session(&manager, "Relay denied").await;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Phone");
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager);
        let runtime = RelayClientRuntime::new(dispatcher);
        let (mut mobile_session, mut pc_sessions, settings) = pair_mobile(&runtime).await;
        let command_correlation_id = CorrelationId::new();
        let prompt = "relay prompt body with token secret";
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession).with_payload(
            serde_json::to_value(RemoteAgentRequest::SendMessage(
                RemoteAgentSendMessageRequest {
                    auth,
                    request: SendAgentMessageRequest {
                        mentions: Vec::new(),
                        session_id: session.id.clone(),
                        message_idempotency_key: "relay-denied-message".to_string(),
                        desired_runtime: SessionRuntimeSelection::provider(
                            session.agent_id.clone(),
                            vibex_core::ProviderProfileId::parse("provider_acp_relay_test")
                                .unwrap(),
                            "relay-stub",
                        ),
                        text: prompt.to_string(),
                        attachments: Vec::new(),
                        reasoning_effort: None,
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: vibex_core::MessageProvenance::HumanInput,
                    },
                },
            ))
            .unwrap(),
        );
        let command_frame = mobile_session
            .seal_json(
                RelayFrameKind::Command,
                Some(command_correlation_id.clone()),
                serde_json::to_value(request).unwrap(),
            )
            .unwrap();

        let response_bridge = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: command_correlation_id,
                    room_id: settings.room_id,
                    message: RelayControlMessage::Encrypted(command_frame),
                },
                &mut pc_sessions,
            )
            .await;
        let RelayControlMessage::Encrypted(response_frame) = response_bridge.message else {
            panic!("expected encrypted relay response");
        };
        let frame_debug = format!("{response_frame:?}");
        let opened = mobile_session.open_json(&response_frame).unwrap();
        let response: RemoteResponseEnvelope =
            serde_json::from_value(opened.business_payload_json).unwrap();
        let error = response.error.unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Error);
        assert_eq!(error.code, "remote_permission_denied");
        assert!(!frame_debug.contains(prompt));

        cleanup_db(db_path);
    }

    /// A device the desktop already knows must still be able to claim a fresh
    /// pairing offer over the Relay.
    ///
    /// `handle_pair` resolves a Remote handshake context as soon as the Hello
    /// names a device the PC has paired before, so the encrypted PairRequest
    /// that follows arrives on a session whose `remote_context` is already
    /// set. The claim path used to reject exactly that case as "only valid
    /// before Remote authentication", so a phone could pair once and never
    /// again: every later claim came back as `relay_invalid_frame`, which the
    /// phone reported as "unable to reach the runtime". Deleting the pairing
    /// on the phone does not help, because the device identity survives and
    /// the desktop still recognizes it.
    #[tokio::test]
    async fn a_known_device_can_claim_a_pairing_offer_over_relay() {
        use base64::Engine as _;
        use vibex_core::{
            RemoteClaimPairingOfferRequest, RemoteClaimPairingOfferResponse,
            RemoteCreatePairingOfferRequest, RemotePairingCandidate, RemotePairingTransport,
            RemoteRpcResponseV2,
        };
        use vibex_remote::{RemoteGateway, RemoteGatewayConfig, RemoteGatewayPairingRoutes};

        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("vibex.db");
        let dispatcher = RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled());
        let config = RemoteGatewayConfig {
            pairing_routes: RemoteGatewayPairingRoutes {
                direct_candidates: Vec::new(),
                relay_candidate: Some(RemotePairingCandidate {
                    transport: RemotePairingTransport::SelfHostedRelay,
                    url: "https://relay.example".to_string(),
                    relay_room_id: Some(RelayRoomId::new()),
                    relay_pc_peer_id: Some(RelayPeerId::new()),
                    relay_pc_public_key: Some("pc-relay-public-key".to_string()),
                }),
            },
            ..Default::default()
        };
        let gateway = RemoteGateway::new(
            config,
            dispatcher.clone(),
            db_path.clone(),
            directory.path().join("relay/desktop-identity.json"),
        );

        // The phone's long-lived identity. The Relay transport key and the
        // Remote device identity are the same key here because the test only
        // needs the two sides to agree; the alphabets differ on the wire.
        let device_relay = RelayKeypair::from_private_key_bytes([21_u8; 32]);
        let identity_public_key = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(device_relay.public_key_bytes());
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let known = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: "Phone".to_string(),
                public_key: Some(identity_public_key.clone()),
            },
        )
        .unwrap();
        drop(conn);

        let offer = gateway
            .create_pairing_offer(RemoteCreatePairingOfferRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
                direct_candidates: Vec::new(),
                relay_candidate: None,
            })
            .unwrap();

        let runtime = RelayClientRuntime::with_remote_gateway(dispatcher, gateway).unwrap();
        let settings = runtime.get_settings().await;
        let room_id = settings.room_id.clone();
        let pc_peer_id = settings.pc_peer_id.clone();
        let pc_public_key = runtime.inner.keypair.public_key_base64();
        let endpoint = "https://relay.example".to_string();
        let mobile_peer_id = RelayPeerId::new();
        let mobile_ephemeral = RelayKeypair::generate();
        let device_relay_public_key = device_relay.public_key_base64();

        let mut hello = RelayHandshakeHello::new(
            room_id.clone(),
            mobile_peer_id.clone(),
            device_relay_public_key.clone(),
        );
        hello.role = RelayPeerRole::Device;
        hello.endpoint = Some(endpoint.clone());
        hello.crypto_suite = Some(RELAY_CRYPTO_SUITE_V2.to_string());
        hello.remote_device_id = Some(known.device.device_id.clone());
        hello.remote_device_identity_public_key = Some(identity_public_key.clone());
        hello.ephemeral_public_key = Some(mobile_ephemeral.public_key_base64());
        let hello_transcript = relay_handshake_transcript(
            hello.protocol_version,
            &endpoint,
            &room_id,
            None,
            &mobile_peer_id,
            &device_relay_public_key,
            &mobile_ephemeral.public_key_base64(),
            &pc_peer_id,
            &pc_public_key,
            "",
            None,
            RelayCryptoSuite::DirectionalV2,
        )
        .unwrap();
        hello.ephemeral_proof = Some(
            relay_handshake_authentication_tag(&device_relay, &pc_public_key, &hello_transcript)
                .unwrap(),
        );

        let mut pc_sessions = HashMap::new();
        let ready_bridge = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: CorrelationId::new(),
                    room_id: room_id.clone(),
                    message: RelayControlMessage::Hello(hello),
                },
                &mut pc_sessions,
            )
            .await;
        let RelayControlMessage::Ready(ready) = ready_bridge.message else {
            panic!("a known device must still receive a Relay Ready");
        };
        assert!(
            ready.permission_context_hash.is_some(),
            "the PC resolves a permission context for a device it already knows"
        );

        let mut mobile_session = RelaySession::establish_with_ephemeral(
            &mobile_ephemeral,
            ready.ephemeral_public_key.as_deref().unwrap(),
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id: ready.session_id,
                local_peer_id: mobile_peer_id,
                remote_peer_id: pc_peer_id,
            },
            Some(&endpoint),
            &device_relay_public_key,
            &pc_public_key,
        )
        .unwrap();

        let correlation_id = CorrelationId::new();
        let claim_frame = mobile_session
            .seal_json(
                RelayFrameKind::PairRequest,
                Some(correlation_id.clone()),
                serde_json::to_value(RemoteClaimPairingOfferRequest {
                    offer_id: offer.offer.summary.offer_id.clone(),
                    one_time_challenge: offer.offer.one_time_challenge.clone(),
                    expected_server_id: offer.offer.summary.server_id.clone(),
                    expected_server_identity_public_key: offer
                        .offer
                        .summary
                        .server_identity_public_key
                        .clone(),
                    display_name: "Phone".to_string(),
                    device_identity_public_key: identity_public_key.clone(),
                    claim_nonce: "claim-nonce-0123456789".to_string(),
                })
                .unwrap(),
            )
            .unwrap();
        let claim_bridge = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: correlation_id.clone(),
                    room_id: room_id.clone(),
                    message: RelayControlMessage::Encrypted(claim_frame),
                },
                &mut pc_sessions,
            )
            .await;
        let RelayControlMessage::Encrypted(response_frame) = claim_bridge.message else {
            panic!("a known device's pairing claim was refused instead of answered");
        };
        let opened = mobile_session.open_json(&response_frame).unwrap();
        let response: RemoteRpcResponseV2 =
            serde_json::from_value(opened.business_payload_json).unwrap();
        assert!(response.error.is_none(), "{:?}", response.error);
        let granted: RemoteClaimPairingOfferResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(granted.device.device_id, known.device.device_id);
        assert!(
            granted.device.grant_revision > known.device.grant_revision,
            "a re-pair must replace the old grant"
        );
    }

    async fn pair_mobile(
        runtime: &RelayClientRuntime,
    ) -> (
        RelaySession,
        HashMap<RelaySessionId, ActiveRelaySession>,
        RelayClientSettings,
    ) {
        let settings = runtime.get_settings().await;
        let mobile_keypair = RelayKeypair::from_private_key_bytes([13_u8; 32]);
        let mobile_peer_id = RelayPeerId::new();
        let mut pc_sessions = HashMap::new();
        let pair = RelayBridgeMessage {
            correlation_id: CorrelationId::new(),
            room_id: settings.room_id.clone(),
            message: RelayControlMessage::Hello(RelayHandshakeHello::new(
                settings.room_id.clone(),
                mobile_peer_id.clone(),
                mobile_keypair.public_key_base64(),
            )),
        };
        let ready_bridge = runtime.handle_bridge_message(pair, &mut pc_sessions).await;
        let RelayControlMessage::Ready(ready) = ready_bridge.message else {
            panic!("expected relay ready response");
        };
        let mobile_session = RelaySession::establish(
            &mobile_keypair,
            &ready.public_key,
            RelaySessionConfig {
                room_id: settings.room_id.clone(),
                session_id: ready.session_id,
                local_peer_id: mobile_peer_id,
                remote_peer_id: settings.pc_peer_id.clone(),
            },
        )
        .unwrap();
        (mobile_session, pc_sessions, settings)
    }

    /// Session-creation-only stand-in so relay tests can run against an
    /// AgentManager without spawning real provider runtimes.
    fn test_agent_manager(label: &str) -> (std::path::PathBuf, Arc<AgentManager>) {
        let db_path = std::env::temp_dir().join(format!(
            "vibex-desktop-relay-{label}-{}.db",
            RequestId::new().as_str()
        ));
        (
            db_path.clone(),
            Arc::new(AgentManager::new(&db_path).unwrap()),
        )
    }

    async fn create_mock_session(manager: &AgentManager, title: &str) -> vibex_core::AgentSession {
        let mut conn = open_database(manager.database_path()).unwrap();
        apply_migrations(&mut conn).unwrap();
        let workspace_root = format!("/tmp/vibex-desktop-relay-{title}");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let now = vibex_core::unix_timestamp_ms();
        let session = vibex_core::AgentSession {
            id: vibex_core::VibexSessionId::new(),
            title: title.to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        session
    }

    fn pair_device(
        db_path: &std::path::Path,
        permission_level: RemoteDevicePermissionLevel,
        display_name: &str,
    ) -> RemoteAuthProof {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: display_name.to_string(),
                public_key: None,
            },
        )
        .unwrap();
        RemoteAuthProof {
            device_id: claimed.device.device_id,
            auth_token: claimed.auth_token,
        }
    }

    fn revoke_device(db_path: &std::path::Path, auth: &RemoteAuthProof) {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let stored = RemoteDeviceRepository::get(&conn, &auth.device_id)
            .unwrap()
            .unwrap();
        RemoteDeviceRepository::revoke(&conn, &stored.detail.device_id, unix_timestamp_ms())
            .unwrap();
    }

    #[tokio::test]
    async fn handle_pair_enables_plaintext_deflate_only_when_peer_advertises_it() {
        let dispatcher = RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled());
        let runtime = RelayClientRuntime::new(dispatcher);
        let settings = runtime.get_settings().await;
        let room_id = settings.room_id.clone();

        let make_hello = |peer_id: RelayPeerId, keypair: &RelayKeypair, caps: Vec<String>| {
            let mut hello =
                RelayHandshakeHello::new(room_id.clone(), peer_id, keypair.public_key_base64());
            hello.role = RelayPeerRole::Device;
            hello.capabilities = caps;
            hello
        };

        let mut sessions = HashMap::new();
        let legacy_key = RelayKeypair::generate();
        let legacy_ready = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: CorrelationId::new(),
                    room_id: room_id.clone(),
                    message: RelayControlMessage::Hello(make_hello(
                        RelayPeerId::new(),
                        &legacy_key,
                        vec!["remote_v2".to_string()],
                    )),
                },
                &mut sessions,
            )
            .await;
        let RelayControlMessage::Ready(legacy_ready) = legacy_ready.message else {
            panic!("expected Ready for legacy peer");
        };
        assert!(
            !sessions[&legacy_ready.session_id]
                .crypto
                .compress_outbound()
        );

        let modern_key = RelayKeypair::generate();
        let modern_ready = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: CorrelationId::new(),
                    room_id: room_id.clone(),
                    message: RelayControlMessage::Hello(make_hello(
                        RelayPeerId::new(),
                        &modern_key,
                        vec![
                            "remote_v2".to_string(),
                            RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1.to_string(),
                        ],
                    )),
                },
                &mut sessions,
            )
            .await;
        let RelayControlMessage::Ready(modern_ready) = modern_ready.message else {
            panic!("expected Ready for compression-capable peer");
        };
        assert!(
            sessions[&modern_ready.session_id]
                .crypto
                .compress_outbound()
        );
    }

    /// `relay_binary_v1`: a device that opens binary plaintexts gets raw
    /// bytes, any other the base64url envelope; the pacer's estimate follows
    /// the encoding each device gets.
    #[tokio::test]
    async fn handle_pair_sends_raw_binary_only_to_peers_that_advertise_it() {
        let dispatcher = RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled());
        let runtime = RelayClientRuntime::new(dispatcher);
        let settings = runtime.get_settings().await;
        let room_id = settings.room_id.clone();
        let mut sessions = HashMap::new();
        let pair = |caps: Vec<String>| {
            let mut hello = RelayHandshakeHello::new(
                room_id.clone(),
                RelayPeerId::new(),
                RelayKeypair::generate().public_key_base64(),
            );
            hello.role = RelayPeerRole::Device;
            hello.capabilities = caps;
            RelayBridgeMessage {
                correlation_id: CorrelationId::new(),
                room_id: room_id.clone(),
                message: RelayControlMessage::Hello(hello),
            }
        };
        let legacy = pair(vec!["remote_v2".to_string()]);
        let modern = pair(vec![
            "remote_v2".to_string(),
            RELAY_CAPABILITY_BINARY_V1.to_string(),
        ]);
        let mut ready = Vec::new();
        for hello in [legacy, modern] {
            let RelayControlMessage::Ready(accepted) = runtime
                .handle_bridge_message(hello, &mut sessions)
                .await
                .message
            else {
                panic!("expected Ready");
            };
            ready.push(accepted.session_id);
        }
        let (legacy_id, modern_id) = (&ready[0], &ready[1]);
        assert!(!sessions[legacy_id].crypto.binary_outbound());
        assert!(!sessions[legacy_id].pacing.raw_binary());
        assert!(sessions[modern_id].crypto.binary_outbound());
        assert!(sessions[modern_id].pacing.raw_binary());

        // Bytes deflate cannot shrink, as a compressed file chunk would be.
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let bytes: Vec<u8> = (0..32 * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect();
        let mut sealed_len = |session_id: &RelaySessionId| {
            let session = sessions.get_mut(session_id).unwrap();
            let recipient = session.crypto.remote_peer_id().clone();
            let message = seal_peer_outbound(
                &settings,
                &recipient,
                &settings.room_id,
                session,
                RelayRemoteOutbound::Binary(bytes.clone()),
            )
            .unwrap();
            serde_json::to_string(&message).unwrap().len()
        };
        let legacy_len = sealed_len(legacy_id);
        let modern_len = sealed_len(modern_id);
        // One base64 instead of two: about three quarters of the size.
        assert!(
            modern_len * 4 < legacy_len * 3 + 4096,
            "raw={modern_len} base64={legacy_len}"
        );
        // The pacer's estimate (lane thresholds, intake) tracks what is
        // sent, without the base64 step a raw frame no longer takes; the
        // window and the buckets charge the exact size.
        let message = RelayRemoteOutbound::Binary(bytes.clone());
        for (raw, sent) in [(false, legacy_len), (true, modern_len)] {
            let estimate = relay_pacer::estimate_sealed_bytes(&message, raw);
            assert!(
                estimate.abs_diff(sent) <= 1024,
                "raw={raw} estimate={estimate} sent={sent}"
            );
        }
    }

    /// `plaintext_deflate_v1` deflates only what the gateway marked
    /// compressible: an answer that may carry a secret is sealed as it is.
    #[tokio::test]
    async fn only_frames_marked_compressible_are_deflated_for_the_relay() {
        let dispatcher = RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled());
        let runtime = RelayClientRuntime::new(dispatcher);
        let settings = runtime.get_settings().await;
        let mut sessions = HashMap::new();
        let mut hello = RelayHandshakeHello::new(
            settings.room_id.clone(),
            RelayPeerId::new(),
            RelayKeypair::generate().public_key_base64(),
        );
        hello.role = RelayPeerRole::Device;
        hello.capabilities = vec![
            "remote_v2".to_string(),
            RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1.to_string(),
        ];
        let RelayControlMessage::Ready(ready) = runtime
            .handle_bridge_message(
                RelayBridgeMessage {
                    correlation_id: CorrelationId::new(),
                    room_id: settings.room_id.clone(),
                    message: RelayControlMessage::Hello(hello),
                },
                &mut sessions,
            )
            .await
            .message
        else {
            panic!("expected Ready");
        };
        let session = sessions.get_mut(&ready.session_id).unwrap();
        assert!(session.crypto.compress_outbound());
        let answer = RemoteJsonMessageV2::RpcResponse(RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: Some(serde_json::json!({
                "secret": "provider-api-key",
                "items": vec!["the same answer text again"; 128],
            })),
            error: None,
            metadata: RemoteRpcResultMetadata::default(),
            completed_at_ms: 0,
        });
        let recipient = session.crypto.remote_peer_id().clone();
        let mut sealed_len = |message: RelayRemoteOutbound| {
            let sealed =
                seal_peer_outbound(&settings, &recipient, &settings.room_id, session, message)
                    .unwrap();
            serde_json::to_string(&sealed).unwrap().len()
        };
        let compressed = sealed_len(RelayRemoteOutbound::compressible(answer.clone()));
        let plain = sealed_len(RelayRemoteOutbound::json(answer));
        assert!(
            compressed * 4 < plain,
            "compressible={compressed} not compressible={plain}"
        );
    }

    /// A frame that carries raw bytes is never read as a JSON message too:
    /// one whose envelope holds a Remote v2 message instead of the binary
    /// encoding is refused rather than handled with its bytes dropped.
    #[test]
    fn a_frame_with_both_a_json_message_and_raw_bytes_is_refused() {
        let envelope = |payload: serde_json::Value| RelayPlaintextEnvelope {
            room_id: RelayRoomId::new(),
            session_id: RelaySessionId::new(),
            sender_peer_id: RelayPeerId::new(),
            recipient_peer_id: RelayPeerId::new(),
            kind: RelayFrameKind::Command,
            counter: 1,
            correlation_id: None,
            issued_at_ms: 0,
            business_payload_json: payload,
        };
        let message = serde_json::to_value(RemoteJsonMessageV2::Control(
            vibex_core::RemoteControlMessageV2::Ping(vibex_core::RemotePing {
                nonce: 1,
                sent_at_ms: 0,
            }),
        ))
        .unwrap();
        let bytes = b"VBX2 raw".to_vec();

        // A JSON frame, and a well-formed binary one.
        assert!(opened_json_message(None, &envelope(message.clone())).is_some());
        let binary = envelope(serde_json::json!({
            "encoding": vibex_relay::RELAY_BINARY_PLAINTEXT_ENCODING,
        }));
        assert!(opened_json_message(Some(&bytes), &binary).is_none());
        assert_eq!(
            opened_binary_payload(Some(bytes.clone()), &binary.business_payload_json),
            Ok(bytes.clone())
        );

        // Both: no JSON message is taken from it, and the bytes are refused.
        let both = envelope(message);
        assert!(opened_json_message(Some(&bytes), &both).is_none());
        assert!(opened_binary_payload(Some(bytes), &both.business_payload_json).is_err());
    }

    #[tokio::test]
    async fn ws_handshake_traffic_limit_exceeded_stops_with_error_code() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::to_string(&RelayError::new(
                RelayErrorCode::TrafficLimitExceeded,
                "Relay traffic limit has been reached",
            ))
            .unwrap();
            let response = format!(
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        });

        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr}"))),
                reconnect_initial_ms: Some(50),
                reconnect_max_ms: Some(100),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();

        let status = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let status = runtime.get_status().await;
                if status.state == RelayClientConnectionState::Error {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(status.state, RelayClientConnectionState::Error);
        assert_eq!(
            status.last_error_code.as_deref(),
            Some(RelayErrorCode::TrafficLimitExceeded.as_str())
        );
        let _ = server.await;
        let _ = runtime.stop().await;
    }

    fn quick_refusal_backoff() -> RelayRefusalBackoff {
        RelayRefusalBackoff {
            ban_initial: Duration::from_millis(400),
            ban_max: Duration::from_secs(2),
            limit_floor: Duration::from_millis(400),
        }
    }

    async fn start_test_relay_client(addr: std::net::SocketAddr) -> RelayClientRuntime {
        let runtime = RelayClientRuntime::with_refusal_backoff(
            RemoteDispatcher::new(RemoteServiceConfig::loopback_disabled()),
            quick_refusal_backoff(),
        );
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr}"))),
                reconnect_initial_ms: Some(20),
                reconnect_max_ms: Some(40),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();
        runtime
    }

    async fn wait_for_relay_status(
        runtime: &RelayClientRuntime,
        matches: impl Fn(&RelayClientStatus) -> bool,
    ) -> RelayClientStatus {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = runtime.get_status().await;
                if matches(&status) {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the Relay client must reach the expected status")
    }

    /// A banned address must not be retried every few seconds for the whole
    /// ban, and once the ban lifts the loop must come back on its own.
    #[tokio::test]
    async fn relay_ban_backs_off_for_the_ban_window_then_reconnects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (hello_tx, hello_rx) = oneshot::channel::<std::time::Instant>();
        let server = tokio::spawn(async move {
            // First attempt: the address is banned.
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::to_string(&RelayError::new(
                RelayErrorCode::RateLimit,
                vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
            ))
            .unwrap();
            let response = format!(
                "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            drop(stream);
            let refused_at = std::time::Instant::now();
            // Next attempt: the ban has lifted.
            let (stream, _) = listener.accept().await.unwrap();
            let waited = refused_at.elapsed();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let hello = socket.next().await.unwrap().unwrap();
            assert!(matches!(hello, Message::Text(_)), "PC hello expected");
            let _ = hello_tx.send(std::time::Instant::now());
            while let Some(Ok(_)) = socket.next().await {}
            waited
        });

        let runtime = start_test_relay_client(addr).await;
        let blocked = wait_for_relay_status(&runtime, |status| {
            status.last_error_code.as_deref() == Some(vibex_core::RELAY_NETWORK_BLOCKED_CODE)
        })
        .await;
        assert_eq!(blocked.state, RelayClientConnectionState::Retrying);
        assert!(
            blocked
                .last_error
                .as_deref()
                .is_some_and(|message| message.contains("temporarily blocked this network")),
            "status must say the Relay blocked this network: {:?}",
            blocked.last_error
        );
        let retry_in = blocked.next_retry_at_ms.unwrap() - unix_timestamp_ms();
        assert!(
            retry_in >= 300,
            "a ban must wait for the ban window, not the 20 ms reconnect delay (got {retry_in} ms)"
        );

        tokio::time::timeout(Duration::from_secs(5), hello_rx)
            .await
            .expect("the client must reconnect once the ban has lifted")
            .unwrap();
        wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Connected
        })
        .await;
        let _ = runtime.stop().await;
        let waited = server.await.unwrap();
        assert!(
            waited >= Duration::from_millis(380),
            "the reconnect came after {waited:?}, inside the ban window"
        );
    }

    /// A room over its daily allowance is refused at hello, after a
    /// successful upgrade. Each refusal is a violation charged to this
    /// network, so the client must wait for the 00:00 UTC reset instead of
    /// reconnecting and talking itself into an address ban.
    #[tokio::test]
    async fn relay_daily_allowance_refusal_waits_for_the_reset() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _hello = socket.next().await;
            let refusal = RelayControlMessage::Error(RelayError::new(
                RelayErrorCode::BandwidthLimit,
                vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
            ));
            socket
                .send(Message::Text(
                    serde_json::to_string(&refusal).unwrap().into(),
                ))
                .await
                .unwrap();
            let _ = socket.close(None).await;
            // No second attempt may follow soon.
            tokio::time::timeout(Duration::from_millis(800), listener.accept())
                .await
                .is_err()
        });

        let runtime = start_test_relay_client(addr).await;
        let refused = wait_for_relay_status(&runtime, |status| {
            status.last_error_code.as_deref()
                == Some(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE)
        })
        .await;
        assert_eq!(refused.state, RelayClientConnectionState::Retrying);
        assert!(
            refused
                .last_error
                .as_deref()
                .is_some_and(|message| message.contains("00:00 UTC"))
        );
        assert!(
            server.await.unwrap(),
            "a refused room must not be retried right away"
        );
        let _ = runtime.stop().await;
    }

    #[test]
    fn refusal_backoff_escalates_like_the_relay_but_stays_bounded() {
        let backoff = RelayRefusalBackoff::default();
        assert_eq!(backoff.ban_delay(1), Duration::from_secs(10 * 60));
        assert_eq!(backoff.ban_delay(2), Duration::from_secs(60 * 60));
        assert_eq!(backoff.ban_delay(9), Duration::from_secs(60 * 60));

        let day_ms = 24 * 60 * 60 * 1000_i64;
        assert_eq!(
            until_next_utc_day(3 * day_ms + 1_000),
            Duration::from_millis((day_ms - 1_000) as u64)
        );
        assert_eq!(
            until_next_utc_day(3 * day_ms),
            Duration::from_millis(day_ms as u64)
        );

        for _ in 0..32 {
            let jittered = with_jitter(Duration::from_secs(600));
            assert!(jittered >= Duration::from_secs(600));
            assert!(jittered < Duration::from_secs(720));
        }
        assert_eq!(describe_delay(Duration::from_secs(30)), "30 s");
        assert_eq!(describe_delay(Duration::from_secs(600)), "10 min");
        assert_eq!(
            describe_delay(Duration::from_secs(3 * 3600 + 60)),
            "3 h 1 min"
        );
    }

    /// Ban escalation counts bans in a row: a ban that ends a healthy
    /// connection starts again from the first strike.
    #[test]
    fn refusal_after_a_healthy_connection_resets_ban_strikes() {
        let settings = RelayClientSettings::default();
        let backoff = RelayRefusalBackoff::default();
        let banned = |reset_backoff| RefusedExit {
            error: RelayError::new(
                RelayErrorCode::RateLimit,
                vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
            ),
            refusal: RelayRefusal::NetworkBlocked,
            retry_after: None,
            reset_backoff,
        };
        let (mut attempt, mut strikes) = (0, 0);
        let first = plan_refusal_retry(
            &settings,
            backoff,
            &mut attempt,
            &mut strikes,
            banned(false),
        );
        assert_eq!(strikes, 1);
        assert!(first.delay >= backoff.ban_delay(1));
        plan_refusal_retry(
            &settings,
            backoff,
            &mut attempt,
            &mut strikes,
            banned(false),
        );
        assert_eq!(strikes, 2, "bans in a row escalate");

        attempt = 3;
        let after_healthy =
            plan_refusal_retry(&settings, backoff, &mut attempt, &mut strikes, banned(true));
        assert_eq!(strikes, 1, "a healthy connection clears earlier strikes");
        assert_eq!(attempt, 0);
        assert!(after_healthy.delay < backoff.ban_delay(2));
    }

    /// The wait the status message names is the jittered wait, the same one
    /// `next_retry_at_ms` is computed from.
    #[test]
    fn refusal_message_names_the_jittered_delay() {
        let settings = RelayClientSettings::default();
        let backoff = RelayRefusalBackoff::default();
        for (code, message, refusal) in [
            (
                RelayErrorCode::RateLimit,
                vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
                RelayRefusal::NetworkBlocked,
            ),
            (
                RelayErrorCode::BandwidthLimit,
                vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
                RelayRefusal::DailyAllowanceExhausted,
            ),
            (
                RelayErrorCode::RateLimit,
                "too many requests",
                RelayRefusal::Limited,
            ),
        ] {
            for _ in 0..16 {
                let (mut attempt, mut strikes) = (0, 0);
                let retry = plan_refusal_retry(
                    &settings,
                    backoff,
                    &mut attempt,
                    &mut strikes,
                    RefusedExit {
                        error: RelayError::new(code, message),
                        refusal,
                        retry_after: Some(Duration::from_secs(3_000)),
                        reset_backoff: false,
                    },
                );
                assert!(retry.delay >= Duration::from_secs(3_000));
                assert!(
                    retry.message.contains(&describe_delay(retry.delay)),
                    "{:?} must name {}: {}",
                    refusal,
                    describe_delay(retry.delay),
                    retry.message
                );
            }
        }
    }

    #[test]
    fn refusal_body_hints_are_read_and_bounded() {
        let legacy = RelayError::new(
            RelayErrorCode::RateLimit,
            vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
        );
        assert_eq!(relay_error_retry_after(&legacy), None);
        let hinted = legacy.clone().with_retry_after_ms(Some(90_000));
        assert_eq!(
            relay_error_retry_after(&hinted),
            Some(Duration::from_secs(90))
        );
        let until_only = legacy
            .clone()
            .with_banned_until_ms(Some(unix_timestamp_ms() + 120_000));
        let wait = relay_error_retry_after(&until_only).unwrap();
        assert!(wait > Duration::from_secs(110) && wait <= Duration::from_secs(120));
        let absurd = legacy.clone().with_retry_after_ms(Some(u64::MAX));
        assert_eq!(
            relay_error_retry_after(&absurd),
            Some(RELAY_MAX_RETRY_AFTER)
        );
        // Zero waits are no hint, so the `Retry-After` fallback still runs.
        let zero = legacy.clone().with_retry_after_ms(Some(0));
        assert_eq!(relay_error_retry_after(&zero), None);
        let skewed = legacy.with_banned_until_ms(Some(unix_timestamp_ms() - 5_000));
        assert_eq!(relay_error_retry_after(&skewed), None);
    }

    /// Regression: with this desktop's clock ahead of the Relay's, the body's
    /// `bannedUntilMs` is already past here. That must not count as "retry
    /// now" and hide the clock-free `Retry-After` header.
    #[tokio::test]
    async fn relay_ban_past_body_hint_falls_back_to_retry_after() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::to_string(
                &RelayError::new(
                    RelayErrorCode::RateLimit,
                    vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
                )
                .with_retry_after_ms(Some(0))
                .with_banned_until_ms(Some(unix_timestamp_ms() - 5_000)),
            )
            .unwrap();
            let response = format!(
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 2\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            drop(stream);
            let refused_at = std::time::Instant::now();
            let (stream, _) = listener.accept().await.unwrap();
            let waited = refused_at.elapsed();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _hello = socket.next().await;
            waited
        });

        let runtime = start_test_relay_client(addr).await;
        let waited = tokio::time::timeout(Duration::from_secs(6), server)
            .await
            .expect("the client must reconnect after the Retry-After wait")
            .unwrap();
        let _ = runtime.stop().await;
        // A zero hint would have retried after the ~400 ms test floor.
        assert!(
            waited >= Duration::from_millis(1_900),
            "the reconnect came after {waited:?}, before Retry-After"
        );
    }

    /// A Relay that names when a ban lifts in the 429 body (and sends no
    /// `Retry-After`) is believed: the desktop waits that long rather than
    /// its own first-strike guess.
    #[tokio::test]
    async fn relay_ban_body_hint_sets_the_wait() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::to_string(
                &RelayError::new(
                    RelayErrorCode::RateLimit,
                    vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
                )
                .with_retry_after_ms(Some(1_200))
                .with_banned_until_ms(Some(unix_timestamp_ms() + 1_200)),
            )
            .unwrap();
            let response = format!(
                "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            drop(stream);
            let refused_at = std::time::Instant::now();
            let (stream, _) = listener.accept().await.unwrap();
            let waited = refused_at.elapsed();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _hello = socket.next().await;
            waited
        });

        let runtime = start_test_relay_client(addr).await;
        let waited = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("the client must reconnect once the hinted ban has lifted")
            .unwrap();
        let _ = runtime.stop().await;
        // Without the hint the quick test backoff would retry after ~400 ms.
        assert!(
            waited >= Duration::from_millis(1_150),
            "the reconnect came after {waited:?}, inside the hinted ban"
        );
    }

    /// A daily-allowance refusal at hello that names its reset is believed
    /// instead of the local 00:00 UTC computation, and the desktop's hello
    /// asks for the Relay's refused-frame notices.
    #[tokio::test]
    async fn relay_hello_refusal_hint_sets_the_wait_and_hello_asks_for_feedback() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let Some(Ok(Message::Text(hello))) = socket.next().await else {
                panic!("PC hello expected");
            };
            let RelayControlMessage::Hello(hello) = serde_json::from_str(&hello).unwrap() else {
                panic!("PC hello expected");
            };
            assert!(
                hello
                    .capabilities
                    .iter()
                    .any(|cap| cap == vibex_core::RELAY_CAPABILITY_SENDER_FEEDBACK_V1)
            );
            let refusal = RelayControlMessage::Error(
                RelayError::new(
                    RelayErrorCode::BandwidthLimit,
                    vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
                )
                .with_retry_after_ms(Some(900)),
            );
            socket
                .send(Message::Text(
                    serde_json::to_string(&refusal).unwrap().into(),
                ))
                .await
                .unwrap();
            let _ = socket.close(None).await;
            let refused_at = std::time::Instant::now();
            let (stream, _) = listener.accept().await.unwrap();
            let waited = refused_at.elapsed();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _hello = socket.next().await;
            waited
        });

        let runtime = start_test_relay_client(addr).await;
        let waited = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("the client must come back when the Relay said the allowance resets")
            .unwrap();
        let _ = runtime.stop().await;
        assert!(
            waited >= Duration::from_millis(850),
            "the reconnect came after {waited:?}, before the hinted reset"
        );
    }

    #[tokio::test]
    async fn authenticated_reconnect_with_new_peer_id_evicts_superseded_device_session() {
        let pc_key = RelayKeypair::generate();
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();

        let make_session =
            |auth: Option<vibex_core::RemoteAuthProof>,
             forwarder: Option<tokio::task::JoinHandle<()>>| {
                let device_key = RelayKeypair::generate();
                let session_id = RelaySessionId::new();
                let crypto = RelaySession::establish_with_suite(
                    &pc_key,
                    &device_key.public_key_base64(),
                    RelaySessionConfig {
                        room_id: room_id.clone(),
                        session_id: session_id.clone(),
                        local_peer_id: pc_peer_id.clone(),
                        remote_peer_id: RelayPeerId::new(),
                    },
                    RelayCryptoSuite::DirectionalV2,
                    Some("https://relay.example.com"),
                )
                .unwrap();
                (
                    session_id,
                    ActiveRelaySession {
                        crypto,
                        remote_context: None,
                        remote_auth: auth,
                        subscriptions: Arc::new(std::sync::Mutex::new(
                            vibex_remote::GatewaySubscriptions::default(),
                        )),
                        binary_sequences: HashMap::new(),
                        attachment_tasks: RelayAttachmentTasks::default(),
                        outbound_sender: None,
                        outbound: None,
                        bulk_outbound: None,
                        event_tasks: None,
                        forwarder,
                        pacing: PeerPacing::new(false, &RelayPacing::default(), Instant::now()),
                    },
                )
            };

        let device_a = vibex_core::DeviceId::new();
        let device_b = vibex_core::DeviceId::new();
        let (drop_tx, drop_rx) = tokio::sync::oneshot::channel::<()>();
        let stale_forwarder = tokio::spawn(async move {
            let _guard = drop_tx;
            std::future::pending::<()>().await;
        });

        let (old_a_id, old_a_session) = make_session(
            Some(vibex_core::RemoteAuthProof {
                device_id: device_a.clone(),
                auth_token: "token-a".to_string(),
            }),
            Some(stale_forwarder),
        );
        let (new_a_id, new_a_session) = make_session(
            Some(vibex_core::RemoteAuthProof {
                device_id: device_a.clone(),
                auth_token: "token-a".to_string(),
            }),
            None,
        );
        let (other_b_id, other_b_session) = make_session(
            Some(vibex_core::RemoteAuthProof {
                device_id: device_b,
                auth_token: "token-b".to_string(),
            }),
            None,
        );
        let (unauth_id, unauth_session) = make_session(None, None);

        let mut sessions = HashMap::new();
        sessions.insert(old_a_id.clone(), old_a_session);
        sessions.insert(new_a_id.clone(), new_a_session);
        sessions.insert(other_b_id.clone(), other_b_session);
        sessions.insert(unauth_id.clone(), unauth_session);

        evict_superseded_device_sessions(&mut sessions, &new_a_id, &device_a);

        assert!(!sessions.contains_key(&old_a_id));
        assert!(sessions.contains_key(&new_a_id));
        assert!(sessions.contains_key(&other_b_id));
        assert!(sessions.contains_key(&unauth_id));
        // ActiveRelaySession::drop aborts the superseded forwarder task.
        tokio::time::timeout(Duration::from_secs(2), drop_rx)
            .await
            .expect("superseded forwarder should be aborted promptly")
            .expect_err("aborted forwarder drops its oneshot sender");
    }

    #[tokio::test]
    async fn non_fatal_relay_error_triggers_disconnect_and_reconnect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (reconnected_tx, reconnected_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            // Connection 1: send InvalidRoom without closing the TCP socket;
            // the client must still disconnect and reconnect on its own.
            let (stream1, _) = listener.accept().await.unwrap();
            let mut ws1 = tokio_tungstenite::accept_async(stream1).await.unwrap();
            let _hello1 = ws1.next().await.unwrap().unwrap();
            let err_frame = serde_json::to_string(&RelayControlMessage::Error(RelayError::new(
                RelayErrorCode::InvalidRoom,
                "relay room expired",
            )))
            .unwrap();
            ws1.send(Message::Text(err_frame.into())).await.unwrap();

            // Connection 2: accept reconnect and acknowledge a heartbeat.
            let (stream2, _) = listener.accept().await.unwrap();
            let mut ws2 = tokio_tungstenite::accept_async(stream2).await.unwrap();
            let _hello2 = ws2.next().await.unwrap().unwrap();
            let _ = reconnected_tx.send(());
            while let Some(Ok(Message::Text(text))) = ws2.next().await {
                if let Ok(RelayControlMessage::Heartbeat(hb)) =
                    serde_json::from_str::<RelayControlMessage>(text.as_ref())
                {
                    let ack = serde_json::to_string(&RelayControlMessage::HeartbeatAck(
                        vibex_core::RelayHeartbeatAck {
                            room_id: hb.room_id,
                            peer_id: hb.peer_id,
                            connection_id: hb.connection_id,
                            sequence: hb.sequence,
                            acknowledged_at_ms: unix_timestamp_ms(),
                        },
                    ))
                    .unwrap();
                    let _ = ws2.send(Message::Text(ack.into())).await;
                }
            }
            drop(ws1);
        });

        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr}"))),
                heartbeat_interval_ms: Some(30),
                reconnect_initial_ms: Some(25),
                reconnect_max_ms: Some(50),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();

        tokio::time::timeout(Duration::from_secs(3), reconnected_rx)
            .await
            .expect("client should reconnect after InvalidRoom error")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if runtime.get_status().await.last_heartbeat_ack_ms.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("reconnected client should receive HeartbeatAck");

        let _ = runtime.stop().await;
        let _ = server.await;
    }

    #[tokio::test]
    async fn missed_heartbeat_acks_trigger_reconnect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (reconnected_tx, reconnected_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            // Connection 1: blackhole all heartbeats without closing TCP.
            let (stream1, _) = listener.accept().await.unwrap();
            let mut ws1 = tokio_tungstenite::accept_async(stream1).await.unwrap();
            let _hello1 = ws1.next().await.unwrap().unwrap();
            let drain_ws1 =
                tokio::spawn(async move { while let Some(Ok(_)) = ws1.next().await {} });

            // Connection 2: must arrive once unacked heartbeats reach the threshold.
            let (stream2, _) = listener.accept().await.unwrap();
            let mut ws2 = tokio_tungstenite::accept_async(stream2).await.unwrap();
            let _hello2 = ws2.next().await.unwrap().unwrap();
            let _ = reconnected_tx.send(());
            while let Some(Ok(Message::Text(text))) = ws2.next().await {
                if let Ok(RelayControlMessage::Heartbeat(hb)) =
                    serde_json::from_str::<RelayControlMessage>(text.as_ref())
                {
                    let ack = serde_json::to_string(&RelayControlMessage::HeartbeatAck(
                        vibex_core::RelayHeartbeatAck {
                            room_id: hb.room_id,
                            peer_id: hb.peer_id,
                            connection_id: hb.connection_id,
                            sequence: hb.sequence,
                            acknowledged_at_ms: unix_timestamp_ms(),
                        },
                    ))
                    .unwrap();
                    let _ = ws2.send(Message::Text(ack.into())).await;
                }
            }
            drain_ws1.abort();
        });

        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr}"))),
                heartbeat_interval_ms: Some(30),
                reconnect_initial_ms: Some(25),
                reconnect_max_ms: Some(50),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();

        tokio::time::timeout(Duration::from_secs(3), reconnected_rx)
            .await
            .expect("client should reconnect after missing heartbeat ACKs")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if runtime.get_status().await.last_heartbeat_ack_ms.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("reconnected client should receive HeartbeatAck");

        let _ = runtime.stop().await;
        let _ = server.await;
    }

    #[tokio::test]
    async fn peer_not_found_evicts_only_offline_peer_session_and_returns_no_reply() {
        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let pc_key = RelayKeypair::generate();
        let offline_peer_id = RelayPeerId::new();
        let live_peer_id = RelayPeerId::new();

        let make_session =
            |remote_peer_id: RelayPeerId, forwarder: Option<tokio::task::JoinHandle<()>>| {
                let device_key = RelayKeypair::generate();
                let session_id = RelaySessionId::new();
                let crypto = RelaySession::establish_with_suite(
                    &pc_key,
                    &device_key.public_key_base64(),
                    RelaySessionConfig {
                        room_id: room_id.clone(),
                        session_id: session_id.clone(),
                        local_peer_id: pc_peer_id.clone(),
                        remote_peer_id,
                    },
                    RelayCryptoSuite::DirectionalV2,
                    Some("https://relay.example.com"),
                )
                .unwrap();
                (
                    session_id,
                    ActiveRelaySession {
                        crypto,
                        remote_context: None,
                        remote_auth: None,
                        subscriptions: Arc::new(std::sync::Mutex::new(
                            vibex_remote::GatewaySubscriptions::default(),
                        )),
                        binary_sequences: HashMap::new(),
                        attachment_tasks: RelayAttachmentTasks::default(),
                        outbound_sender: None,
                        outbound: None,
                        bulk_outbound: None,
                        event_tasks: None,
                        forwarder,
                        pacing: PeerPacing::new(false, &RelayPacing::default(), Instant::now()),
                    },
                )
            };

        let (drop_tx, drop_rx) = tokio::sync::oneshot::channel::<()>();
        let offline_forwarder = tokio::spawn(async move {
            let _guard = drop_tx;
            std::future::pending::<()>().await;
        });

        let (offline_session_id, offline_session) =
            make_session(offline_peer_id.clone(), Some(offline_forwarder));
        let (live_session_id, live_session) = make_session(live_peer_id.clone(), None);

        let mut sessions = HashMap::new();
        sessions.insert(offline_session_id.clone(), offline_session);
        sessions.insert(live_session_id.clone(), live_session);

        // Other peer errors (here one the device itself sent) neither evict
        // a session nor get a reply.
        let non_evict_responses = runtime
            .handle_peer_message(
                RelayPeerMessage {
                    room_id: room_id.clone(),
                    sender_peer_id: offline_peer_id.clone(),
                    recipient_peer_id: pc_peer_id.clone(),
                    message: RelayControlMessage::Error(RelayError::new(
                        RelayErrorCode::InvalidFrame,
                        "relay frame was invalid",
                    )),
                },
                &mut sessions,
            )
            .await;
        assert!(non_evict_responses.is_empty());
        assert!(sessions.contains_key(&offline_session_id));
        assert!(sessions.contains_key(&live_session_id));

        // PeerNotFound must immediately evict only the offline peer's session,
        // abort its forwarder (and drop event_tasks), and emit no reply.
        let responses = runtime
            .handle_peer_message(
                RelayPeerMessage {
                    room_id: room_id.clone(),
                    sender_peer_id: offline_peer_id,
                    recipient_peer_id: pc_peer_id,
                    message: RelayControlMessage::Error(
                        RelayError::new(
                            RelayErrorCode::PeerNotFound,
                            "relay device disconnected (idle_timeout)",
                        )
                        .retryable(true),
                    ),
                },
                &mut sessions,
            )
            .await;
        assert!(responses.is_empty());
        assert!(!sessions.contains_key(&offline_session_id));
        assert!(sessions.contains_key(&live_session_id));
        tokio::time::timeout(Duration::from_secs(2), drop_rx)
            .await
            .expect("evicted peer forwarder should be aborted promptly")
            .expect_err("aborted forwarder drops its oneshot sender");
    }

    /// The Relay's notice that it dropped a frame to a peer
    /// (`sender_feedback_v1`) ends that peer's sessions, since its device can
    /// open no further frame and will never acknowledge the lost one, and
    /// tells the device with a plaintext `Error` so it reconnects at once.
    /// Other peers keep their sessions.
    #[tokio::test]
    async fn sender_feedback_resets_only_the_refused_peers_session() {
        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        let settings = runtime.get_settings().await;
        let room_id = settings.room_id.clone();
        let pc_peer_id = settings.pc_peer_id.clone();
        let pc_key = RelayKeypair::generate();
        let make_session = |remote_peer_id: RelayPeerId| {
            let device_key = RelayKeypair::generate();
            let session_id = RelaySessionId::new();
            let crypto = RelaySession::establish_with_suite(
                &pc_key,
                &device_key.public_key_base64(),
                RelaySessionConfig {
                    room_id: room_id.clone(),
                    session_id: session_id.clone(),
                    local_peer_id: pc_peer_id.clone(),
                    remote_peer_id,
                },
                RelayCryptoSuite::DirectionalV2,
                Some("https://relay.example.com"),
            )
            .unwrap();
            let mut pacing = PeerPacing::new(true, &RelayPacing::default(), Instant::now());
            pacing.enqueue(RelayRemoteOutbound::Binary(vec![0; 16]));
            (
                session_id,
                ActiveRelaySession {
                    crypto,
                    remote_context: None,
                    remote_auth: None,
                    subscriptions: Arc::new(std::sync::Mutex::new(
                        vibex_remote::GatewaySubscriptions::default(),
                    )),
                    binary_sequences: HashMap::new(),
                    attachment_tasks: RelayAttachmentTasks::default(),
                    outbound_sender: None,
                    outbound: None,
                    bulk_outbound: None,
                    event_tasks: None,
                    forwarder: None,
                    pacing,
                },
            )
        };
        let refused_peer_id = RelayPeerId::new();
        let other_peer_id = RelayPeerId::new();
        let (refused_session_id, refused_session) = make_session(refused_peer_id.clone());
        let (other_session_id, other_session) = make_session(other_peer_id.clone());
        let mut sessions = HashMap::new();
        sessions.insert(refused_session_id.clone(), refused_session);
        sessions.insert(other_session_id.clone(), other_session);

        for code in [
            RelayErrorCode::QueueLimit,
            RelayErrorCode::BandwidthLimit,
            RelayErrorCode::RateLimit,
        ] {
            let (session_id, session) = make_session(refused_peer_id.clone());
            sessions.insert(session_id, session);
            let responses = runtime
                .handle_peer_inbound(
                    RelayPeerMessage {
                        room_id: room_id.clone(),
                        sender_peer_id: refused_peer_id.clone(),
                        recipient_peer_id: pc_peer_id.clone(),
                        message: RelayControlMessage::Error(
                            RelayError::new(code, "relay device queue is full")
                                .retryable(true)
                                .with_retry_after_ms(Some(1_000)),
                        ),
                    },
                    &mut sessions,
                )
                .await;
            assert!(!sessions.contains_key(&refused_session_id));
            assert!(
                sessions
                    .values()
                    .all(|session| session.crypto.remote_peer_id() != &refused_peer_id),
                "every session of the refused peer ends ({code:?})"
            );
            assert!(sessions.contains_key(&other_session_id));
            assert_eq!(responses.len(), 1, "{code:?}");
            assert_eq!(responses[0].recipient_peer_id, refused_peer_id);
            assert_eq!(responses[0].sender_peer_id, pc_peer_id);
            let RelayControlMessage::Error(error) = &responses[0].message else {
                panic!("the device is told with a plaintext Error");
            };
            assert_eq!(error.code, RelayErrorCode::FrameOutOfOrder);
        }

        // A notice for a peer with no session left changes nothing.
        let responses = runtime
            .handle_peer_inbound(
                RelayPeerMessage {
                    room_id: room_id.clone(),
                    sender_peer_id: refused_peer_id.clone(),
                    recipient_peer_id: pc_peer_id.clone(),
                    message: RelayControlMessage::Error(RelayError::new(
                        RelayErrorCode::QueueLimit,
                        "relay device queue is full",
                    )),
                },
                &mut sessions,
            )
            .await;
        assert!(responses.is_empty());
        assert_eq!(sessions.len(), 1);
    }

    /// The bulk outbound stops being read while the peer's bulk frames back
    /// up, and its producers wait; the session outbound is read regardless,
    /// so a pong (or an interactive response, or `Close`) never waits behind
    /// them. A bulk frame is counted in the intake before it is handed on.
    #[tokio::test]
    async fn bulk_backlog_never_holds_back_the_session_outbound() {
        let (priority_tx, priority_rx) = mpsc::channel(8);
        let (bulk_tx, bulk_rx) = mpsc::channel(2);
        let (sender, mut received) = mpsc::channel(8);
        let mut pacing = PeerPacing::new(true, &RelayPacing::default(), Instant::now());
        let intake = pacing.intake();
        // The lanes already hold the limit's worth of bulk frames.
        let backlog = RelayRemoteOutbound::Binary(vec![0; relay_pacer::PEER_INTAKE_LIMIT_BYTES]);
        let backlog_bytes = relay_pacer::estimate_sealed_bytes(&backlog, false);
        intake.reserve(backlog_bytes);
        pacing.enqueue_bulk(backlog, backlog_bytes);
        let forwarder = tokio::spawn(forward_session_outbound(
            RelaySessionId::new(),
            Some(priority_rx),
            Some(bulk_rx),
            intake.clone(),
            false,
            sender,
        ));
        for _ in 0..2 {
            bulk_tx
                .send(RelayRemoteOutbound::Binary(vec![1; 1024]))
                .await
                .unwrap();
        }
        assert!(
            tokio::time::timeout(
                Duration::from_millis(50),
                bulk_tx.send(RelayRemoteOutbound::Binary(vec![1; 1024]))
            )
            .await
            .is_err(),
            "the bulk producer waits while the backlog stands"
        );
        priority_tx
            .send(RelayRemoteOutbound::reply(RemoteJsonMessageV2::Control(
                vibex_core::RemoteControlMessageV2::Pong(vibex_core::RemotePing {
                    nonce: 1,
                    sent_at_ms: 0,
                }),
            )))
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(1), received.recv())
            .await
            .expect("the pong is forwarded past the bulk backlog")
            .unwrap();
        assert!(first.bulk_bytes.is_none());
        assert!(matches!(
            first.message.json_message(),
            Some(RemoteJsonMessageV2::Control(
                vibex_core::RemoteControlMessageV2::Pong(_)
            ))
        ));
        assert!(
            received.try_recv().is_err(),
            "no bulk frame went past the limit"
        );

        // The backlog leaves: bulk frames flow again, each counted first.
        pacing.pop_next();
        let bulk = tokio::time::timeout(Duration::from_secs(1), received.recv())
            .await
            .expect("bulk frames resume once the backlog drains")
            .unwrap();
        let bytes = bulk
            .bulk_bytes
            .expect("a bulk frame carries its intake count");
        assert_eq!(
            bytes,
            relay_pacer::estimate_sealed_bytes(&RelayRemoteOutbound::Binary(vec![1; 1024]), false)
        );
        assert!(intake.buffered() >= bytes);
        forwarder.abort();
    }

    struct SlowDeviceRun {
        refused: usize,
        delivered: usize,
        max_queued_bytes: usize,
        elapsed: Duration,
    }

    /// Drives the real writer loop against a stand-in Relay that enforces a
    /// per-device queue like the Relay server does (refusing, and in the
    /// real Relay charging the desktop, any frame that would overflow it),
    /// in front of a device that reads `read_bytes_per_sec` and, when it
    /// `acknowledges`, sends `flow_ack_v1` with the shipped receiver policy.
    async fn run_slow_device(acknowledges: bool) -> SlowDeviceRun {
        use vibex_core::{RemoteControlMessageV2, RemoteFlowAckTracker};

        const QUEUE_BYTES: usize = 512 * 1024;
        const QUEUE_FRAMES: usize = 128;
        const READ_BYTES_PER_SEC: f64 = 1024.0 * 1024.0;
        const FRAMES: usize = 200;
        const FRAME_BYTES: usize = 8 * 1024;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        // A fast Relay budget, so the device's reading is what limits.
        runtime.set_pacing_for_test(RelayPacing {
            rate_bytes_per_sec: 8 * 1024 * 1024,
            burst_bytes: 1024 * 1024,
            window_bytes: (QUEUE_BYTES / 2) as u64,
            window_frames: 64,
        });
        let (outbound_tx, outbound_rx) = mpsc::channel(FRAMES);
        runtime.set_test_outbound(outbound_rx);
        let (paired_tx, paired_rx) = oneshot::channel::<()>();

        let relay = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let Some(Ok(Message::Text(hello))) = socket.next().await else {
                panic!("PC hello expected");
            };
            let RelayControlMessage::Hello(pc_hello) = serde_json::from_str(&hello).unwrap() else {
                panic!("PC hello expected");
            };
            let room_id = pc_hello.room_id.clone();
            let pc_peer_id = pc_hello.peer_id.clone();
            let device_key = RelayKeypair::generate();
            let device_peer_id = RelayPeerId::new();
            let mut device_hello = RelayHandshakeHello::new(
                room_id.clone(),
                device_peer_id.clone(),
                device_key.public_key_base64(),
            );
            device_hello.role = RelayPeerRole::Device;
            if acknowledges {
                device_hello.capabilities =
                    vec![vibex_core::REMOTE_CAPABILITY_FLOW_ACK_V1.to_string()];
            }
            let peer_hello = RelayPeerMessage {
                room_id: room_id.clone(),
                sender_peer_id: device_peer_id.clone(),
                recipient_peer_id: pc_peer_id.clone(),
                message: RelayControlMessage::Hello(device_hello),
            };
            socket
                .send(Message::Text(
                    serde_json::to_string(&peer_hello).unwrap().into(),
                ))
                .await
                .unwrap();
            let ready = loop {
                let Some(Ok(Message::Text(text))) = socket.next().await else {
                    panic!("PC Ready expected");
                };
                if let Ok(RelayPeerMessage {
                    message: RelayControlMessage::Ready(ready),
                    ..
                }) = serde_json::from_str::<RelayPeerMessage>(&text)
                {
                    break ready;
                }
            };
            let mut device = RelaySession::establish(
                &device_key,
                &ready.public_key,
                RelaySessionConfig {
                    room_id: room_id.clone(),
                    session_id: ready.session_id,
                    local_peer_id: device_peer_id.clone(),
                    remote_peer_id: pc_peer_id.clone(),
                },
            )
            .unwrap();
            let _ = paired_tx.send(());

            let started = std::time::Instant::now();
            let mut queue: std::collections::VecDeque<(String, usize)> = Default::default();
            let mut queued_bytes = 0_usize;
            let mut max_queued_bytes = 0_usize;
            let mut refused = 0_usize;
            let mut delivered = 0_usize;
            let mut read_credit = 0.0_f64;
            let mut tracker = RemoteFlowAckTracker::default();
            let mut read_tick = tokio::time::interval(Duration::from_millis(10));
            let deadline = tokio::time::sleep(Duration::from_secs(15));
            tokio::pin!(deadline);
            while delivered < FRAMES && refused == 0 {
                let mut acks = Vec::new();
                tokio::select! {
                    () = &mut deadline => break,
                    message = socket.next() => {
                        let Some(Ok(Message::Text(text))) = message else {
                            break;
                        };
                        let Ok(peer) = serde_json::from_str::<RelayPeerMessage>(&text) else {
                            continue;
                        };
                        if peer.recipient_peer_id != device_peer_id
                            || !matches!(peer.message, RelayControlMessage::Encrypted(_))
                        {
                            continue;
                        }
                        // The Relay server's check: the frame must fit the
                        // device's queue, in bytes and in frames.
                        let size = text.len();
                        if queued_bytes + size > QUEUE_BYTES || queue.len() >= QUEUE_FRAMES {
                            refused += 1;
                            continue;
                        }
                        queued_bytes += size;
                        max_queued_bytes = max_queued_bytes.max(queued_bytes);
                        queue.push_back((text.to_string(), size));
                    }
                    _ = read_tick.tick() => {
                        read_credit += READ_BYTES_PER_SEC / 100.0;
                        while let Some((_, size)) = queue.front() {
                            if read_credit < *size as f64 {
                                break;
                            }
                            let (text, size) = queue.pop_front().unwrap();
                            read_credit -= size as f64;
                            queued_bytes -= size;
                            let peer: RelayPeerMessage = serde_json::from_str(&text).unwrap();
                            let RelayControlMessage::Encrypted(frame) = peer.message else {
                                unreachable!();
                            };
                            // Opens strictly in order, or the session is over.
                            let opened = device.open_json(&frame).unwrap();
                            let bytes = decode_remote_binary_payload(&opened.business_payload_json)
                                .unwrap();
                            assert_eq!(bytes.len(), FRAME_BYTES);
                            delivered += 1;
                            if acknowledges
                                && let Some(ack) = tracker.on_frame(
                                    frame.counter,
                                    size as u64,
                                    unix_timestamp_ms(),
                                )
                            {
                                acks.push(ack);
                            }
                        }
                        if queue.is_empty() {
                            read_credit = read_credit.min(64.0 * 1024.0);
                        }
                        if acknowledges && let Some(ack) = tracker.due(unix_timestamp_ms()) {
                            acks.push(ack);
                        }
                    }
                }
                for ack in acks {
                    let frame = device
                        .seal_json(
                            RelayFrameKind::Command,
                            None,
                            serde_json::to_value(RemoteJsonMessageV2::Control(
                                RemoteControlMessageV2::FlowAck(ack),
                            ))
                            .unwrap(),
                        )
                        .unwrap();
                    let peer = RelayPeerMessage {
                        room_id: room_id.clone(),
                        sender_peer_id: device_peer_id.clone(),
                        recipient_peer_id: pc_peer_id.clone(),
                        message: RelayControlMessage::Encrypted(frame),
                    };
                    socket
                        .send(Message::Text(serde_json::to_string(&peer).unwrap().into()))
                        .await
                        .unwrap();
                }
            }
            SlowDeviceRun {
                refused,
                delivered,
                max_queued_bytes,
                elapsed: started.elapsed(),
            }
        });

        let runtime_handle = start_runtime_against(&runtime, addr).await;
        tokio::time::timeout(Duration::from_secs(5), paired_rx)
            .await
            .expect("the device pairs through the stand-in Relay")
            .unwrap();
        // The gateway's worth of traffic, produced far faster than it reads.
        for index in 0..FRAMES {
            outbound_tx
                .send(RelayRemoteOutbound::Binary(vec![index as u8; FRAME_BYTES]))
                .await
                .unwrap();
        }
        let run = tokio::time::timeout(Duration::from_secs(20), relay)
            .await
            .expect("the stand-in Relay finishes")
            .unwrap();
        let _ = runtime_handle.stop().await;
        run
    }

    async fn start_runtime_against(
        runtime: &RelayClientRuntime,
        addr: std::net::SocketAddr,
    ) -> RelayClientRuntime {
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr}"))),
                heartbeat_interval_ms: Some(60_000),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();
        runtime.clone()
    }

    /// The key property of the pacer: a device that reads slower than the
    /// desktop produces never has a frame refused at the Relay's queue (the
    /// refusal the Relay charges to the desktop's address), every frame
    /// reaches it in order, and the desktop goes exactly as fast as it reads.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn paced_writer_never_overflows_a_slow_devices_relay_queue() {
        let run = run_slow_device(true).await;
        assert_eq!(run.refused, 0, "the Relay refused a frame to the device");
        assert_eq!(run.delivered, 200);
        assert!(
            run.max_queued_bytes <= 256 * 1024 + 32 * 1024,
            "{} bytes waited at the Relay, past the window",
            run.max_queued_bytes
        );
        // About 3 MB sealed at 1 MiB/s: the reader set the pace.
        assert!(
            run.elapsed >= Duration::from_millis(2_000),
            "{:?}",
            run.elapsed
        );
    }

    /// Without acknowledgements the same device is paced at half the
    /// desktop's rate, which this device cannot keep up with: the window is
    /// what keeps the queue bounded, so the run above is not vacuous.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn without_acknowledgements_a_slower_device_can_still_overflow() {
        let run = run_slow_device(false).await;
        assert!(run.refused > 0, "half rate still outran a 1 MiB/s reader");
    }

    struct RelayTestProxyGuard {
        original: vibex_desktop_model::NetworkProxyUiState,
    }

    impl RelayTestProxyGuard {
        fn capture() -> Self {
            Self {
                original: crate::network_proxy::current_settings(),
            }
        }
    }

    impl Drop for RelayTestProxyGuard {
        fn drop(&mut self) {
            let _ = crate::network_proxy::configure(&self.original);
        }
    }

    /// Minimal HTTP/1.1 forward proxy for tests that rewrites an absolute-form
    /// WebSocket upgrade request targeting `expected_host` and tunnels it to
    /// `upstream_addr` once upgraded.
    async fn spawn_test_http_ws_proxy(
        expected_host: &'static str,
        upstream_addr: std::net::SocketAddr,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(1024);
                    let mut chunk = [0_u8; 1024];
                    let header_end = loop {
                        let Ok(n) = client.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]);
                    let mut lines = head.split("\r\n");
                    let Some(request_line) = lines.next() else {
                        return;
                    };
                    let expected_prefix = format!("GET http://{expected_host}");
                    if !request_line.starts_with(&expected_prefix) {
                        let _ = client
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        return;
                    }
                    let rest = &request_line[expected_prefix.len()..];
                    let rest = if let Some(after_port) = rest.strip_prefix(':') {
                        after_port
                            .find(' ')
                            .and_then(|_| after_port.find('/'))
                            .map(|idx| &after_port[idx..])
                            .unwrap_or(rest)
                    } else {
                        rest
                    };
                    let rewritten_line = format!("GET {rest}");
                    let mut rewritten = Vec::with_capacity(buf.len());
                    rewritten.extend_from_slice(rewritten_line.as_bytes());
                    rewritten.extend_from_slice(b"\r\n");
                    let first_crlf = buf
                        .windows(2)
                        .position(|w| w == b"\r\n")
                        .unwrap_or(header_end);
                    rewritten.extend_from_slice(&buf[first_crlf + 2..]);

                    let Ok(mut upstream) = tokio::net::TcpStream::connect(upstream_addr).await
                    else {
                        return;
                    };
                    if upstream.write_all(&rewritten).await.is_err() {
                        return;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
            }
        });
        (proxy_addr, handle)
    }

    async fn spawn_test_socks5h_proxy(
        expected_host: &'static str,
        upstream_addr: std::net::SocketAddr,
    ) -> (
        std::net::SocketAddr,
        oneshot::Receiver<String>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let (domain_tx, domain_rx) = oneshot::channel();
        let handle = tokio::spawn(async move {
            let Ok((mut client, _)) = listener.accept().await else {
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
            let domain_str = String::from_utf8_lossy(&domain).into_owned();
            if domain_str != expected_host {
                return;
            }
            let _ = domain_tx.send(domain_str);

            let Ok(mut upstream) = tokio::net::TcpStream::connect(upstream_addr).await else {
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
        (proxy_addr, domain_rx, handle)
    }

    #[test]
    fn scrub_url_credentials_redacts_proxy_userinfo() {
        assert_eq!(
            scrub_url_credentials("proxy connect failed for http://alice:s3cr3t@127.0.0.1:7890"),
            "proxy connect failed for http://127.0.0.1:7890"
        );
        assert_eq!(
            scrub_url_credentials("socks5h://a@b:pw@proxy.local:1080/ws"),
            "socks5h://proxy.local:1080/ws"
        );
        assert_eq!(
            scrub_url_credentials("https://relay.vibex-ai.dev/ws"),
            "https://relay.vibex-ai.dev/ws"
        );
    }

    #[tokio::test]
    async fn relay_websocket_connects_through_socks5h_proxy_for_unresolvable_host() {
        let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = ws_listener.local_addr().unwrap();
        let ws_server = tokio::spawn(async move {
            let (stream, _) = ws_listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let frame = socket.next().await.unwrap().unwrap();
            assert_eq!(frame.into_text().unwrap(), "ping-via-socks5h");
            socket
                .send(Message::Text("pong-via-socks5h".into()))
                .await
                .unwrap();
        });

        let (proxy_addr, domain_rx, proxy_task) =
            spawn_test_socks5h_proxy("relay.socks.invalid", ws_addr).await;

        let builder = reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("socks5h://{proxy_addr}")).unwrap());
        let mut ws = connect_relay_websocket_with_builder("ws://relay.socks.invalid/ws", builder)
            .await
            .expect("WebSocket must dial through SOCKS5h proxy without local DNS");
        assert_eq!(domain_rx.await.unwrap(), "relay.socks.invalid");
        ws.send(Message::Text("ping-via-socks5h".into()))
            .await
            .unwrap();
        let reply = ws.next().await.unwrap().unwrap();
        assert_eq!(reply.into_text().unwrap(), "pong-via-socks5h");
        let _ = ws.close(None).await;
        drop(ws);
        ws_server.await.unwrap();
        proxy_task.abort();
    }

    #[tokio::test]
    async fn relay_client_uses_network_proxy_and_wakes_immediately_when_proxy_changes() {
        let _lock = crate::network_proxy::test_lock().lock().await;
        let _restore = RelayTestProxyGuard::capture();

        crate::network_proxy::configure(&vibex_desktop_model::NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Direct,
            proxy_url: None,
            bypass: "localhost,127.0.0.1,::1".to_string(),
        })
        .unwrap();

        let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = ws_listener.local_addr().unwrap();
        let (hello_tx, hello_rx) = oneshot::channel::<()>();
        let ws_server = tokio::spawn(async move {
            let (stream, _) = ws_listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let hello = socket.next().await.unwrap().unwrap();
            assert!(matches!(hello, Message::Text(_)), "PC hello expected");
            let _ = hello_tx.send(());
            while let Some(Ok(_)) = socket.next().await {}
        });

        let (proxy_addr, proxy_task) =
            spawn_test_http_ws_proxy("relay.proxy-wake.invalid", ws_addr).await;

        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some("http://relay.proxy-wake.invalid".to_string())),
                reconnect_initial_ms: Some(30_000),
                reconnect_max_ms: Some(30_000),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();

        // Direct mode cannot resolve `.invalid`, so the loop enters a 30 s backoff.
        let retrying = wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Retrying
        })
        .await;
        assert!(
            retrying.next_retry_at_ms.unwrap() - unix_timestamp_ms() >= 10_000,
            "expected long disconnect backoff before proxy change"
        );

        let started_at = std::time::Instant::now();
        crate::network_proxy::configure(&vibex_desktop_model::NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Custom,
            proxy_url: Some(format!("http://{proxy_addr}")),
            bypass: "localhost,127.0.0.1,::1".to_string(),
        })
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), hello_rx)
            .await
            .expect("proxy revision change must wake the 30 s backoff immediately")
            .unwrap();
        wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Connected
        })
        .await;
        assert!(
            started_at.elapsed() < Duration::from_secs(3),
            "reconnected too slowly after proxy change: {:?}",
            started_at.elapsed()
        );

        let _ = runtime.stop().await;
        proxy_task.abort();
        let _ = ws_server.await;
    }

    #[tokio::test]
    async fn reconnect_now_wakes_long_retry_backoff_immediately() {
        let _proxy_lock = crate::network_proxy::test_lock().lock().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (hello_tx, hello_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            // Attempt 1 fails immediately so the client enters its 30 s sleep.
            let (stream, _) = listener.accept().await.unwrap();
            drop(stream);
            // Attempt 2 succeeds as soon as `reconnect_now()` wakes the loop.
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let hello = socket.next().await.unwrap().unwrap();
            assert!(matches!(hello, Message::Text(_)), "PC hello expected");
            let _ = hello_tx.send(());
            while let Some(Ok(_)) = socket.next().await {}
        });

        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr}"))),
                reconnect_initial_ms: Some(30_000),
                reconnect_max_ms: Some(30_000),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();

        let retrying = wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Retrying
        })
        .await;
        assert!(
            retrying.next_retry_at_ms.unwrap() - unix_timestamp_ms() >= 10_000,
            "client must be sleeping in a long backoff"
        );

        let nudged_at = std::time::Instant::now();
        runtime.reconnect_now().await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), hello_rx)
            .await
            .expect("reconnect_now() must wake the backoff sleep immediately")
            .unwrap();
        wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Connected
        })
        .await;
        assert!(
            nudged_at.elapsed() < Duration::from_secs(3),
            "reconnect_now took too long: {:?}",
            nudged_at.elapsed()
        );

        let _ = runtime.stop().await;
        let _ = server.await;
    }

    #[tokio::test]
    async fn reconnect_now_restarts_when_relay_url_changes() {
        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_a = listener_a.local_addr().unwrap();
        let server_a = tokio::spawn(async move {
            let (stream, _) = listener_a.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(_)) = socket.next().await {}
        });

        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_b = listener_b.local_addr().unwrap();
        let (hello_b_tx, hello_b_rx) = oneshot::channel::<()>();
        let server_b = tokio::spawn(async move {
            let (stream, _) = listener_b.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let hello = socket.next().await.unwrap().unwrap();
            assert!(matches!(hello, Message::Text(_)), "PC hello expected on B");
            let _ = hello_b_tx.send(());
            while let Some(Ok(_)) = socket.next().await {}
        });

        let runtime = RelayClientRuntime::new(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        runtime
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(format!("http://{addr_a}"))),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.start().await.unwrap();
        wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Connected
        })
        .await;

        runtime
            .update_settings(RelayClientSettingsUpdate {
                relay_url: Some(Some(format!("http://{addr_b}"))),
                ..RelayClientSettingsUpdate::default()
            })
            .await
            .unwrap();
        runtime.reconnect_now().await.unwrap();

        tokio::time::timeout(Duration::from_secs(3), hello_b_rx)
            .await
            .expect("changing relay_url must reconnect to the new Relay")
            .unwrap();
        let status = wait_for_relay_status(&runtime, |status| {
            status.state == RelayClientConnectionState::Connected
                && status.relay_url.as_deref() == Some(&format!("http://{addr_b}"))
        })
        .await;
        assert_eq!(
            status.relay_url.as_deref(),
            Some(&*format!("http://{addr_b}"))
        );

        let _ = runtime.stop().await;
        server_a.abort();
        let _ = server_b.await;
    }

    fn cleanup_db(path: std::path::PathBuf) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
