#![cfg_attr(not(target_os = "android"), allow(dead_code))]

//! Event-driven Rust bridge between `vibex-remote-client` (Remote v2 reverse
//! device RPC + `PhoneScreenFrame`) and the Android virtual-screen Kotlin stack
//! (`ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher`).
//!
//! On non-Android builds this module compiles as a clean no-op stub so desktop
//! host tests and iOS builds stay completely unaffected.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use serde_json::Value;
use vibex_core::{
    REMOTE_CAPABILITY_ANDROID_VSCREEN_STREAM_V1, REMOTE_CAPABILITY_ANDROID_VSCREEN_V1,
    REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1, REMOTE_PHONE_STREAM_ID_PREFIX, RemoteBinaryFrame,
    RemoteBinaryFrameHeader, RemoteBinaryFrameKind, RemoteDeviceEventV2, RemoteDeviceRpcErrorV2,
    RemoteDeviceRpcRequestV2, RemoteDeviceRpcResponseV2, RemotePhoneFrameAckV2,
    RemoteProtocolVersion, RequestId, unix_timestamp_ms,
};
use vibex_mobile_ui::screens::settings::{PhoneAppPolicyEntry, PhoneControlUiState};
use vibex_remote_client::{RemoteConnectionState, RemoteTransport};

static ACTIVE_TRANSPORT: OnceLock<Mutex<Option<Arc<dyn RemoteTransport>>>> = OnceLock::new();
/// Whether the Kotlin side currently has a live stream open.
static STREAMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CACHED_STATE: OnceLock<Mutex<PhoneControlUiState>> = OnceLock::new();
static STATE_REVISION: AtomicU64 = AtomicU64::new(1);

fn transport_slot() -> &'static Mutex<Option<Arc<dyn RemoteTransport>>> {
    ACTIVE_TRANSPORT.get_or_init(|| Mutex::new(None))
}

fn state_slot() -> &'static Mutex<PhoneControlUiState> {
    CACHED_STATE.get_or_init(|| Mutex::new(PhoneControlUiState::default()))
}

fn bump_revision() {
    STATE_REVISION.fetch_add(1, Ordering::Relaxed);
}

/// Monotonic revision bumped whenever Android readiness or control state changes.
pub fn revision() -> u64 {
    STATE_REVISION.load(Ordering::Relaxed)
}

/// Whether this platform supports Android virtual-screen phone control (API >= 30).
pub fn is_supported() -> bool {
    #[cfg(target_os = "android")]
    {
        let snap = snapshot();
        snap.api_supported || snap.api_level == 0
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Returns the most recent Android virtual-screen status snapshot.
pub fn snapshot() -> PhoneControlUiState {
    #[cfg(target_os = "android")]
    {
        if let Some(json) = android_jni::get_status_json() {
            update_cached_from_json(&json);
        }
    }
    let mut snapshot = state_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    // The Kotlin side owns the stream lifecycle, so the flag it reports is the
    // authority for both fields; the cached state can lag a stop that happened
    // while no one was looking.
    snapshot.streaming = is_streaming();
    snapshot.stream_capable = vscreen_stream_supported();
    snapshot
}

/// Invokes a local Android settings / overlay / emergency-stop action immediately
/// through JNI and returns the updated state snapshot.
pub fn perform_action(action: &str, arg: &str) -> PhoneControlUiState {
    #[cfg(target_os = "android")]
    {
        if let Some(json) = android_jni::handle_local_action(action, arg) {
            update_cached_from_json(&json);
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (action, arg);
    }
    snapshot()
}

/// Pushes the latest Agent/session status into the Android floating capsule
/// and Quick Settings tile. No-op on non-Android platforms.
pub fn update_capsule_status(state: &str, summary: &str, session_id: &str) {
    let bot = crate::live_activity::set_capsule_session_binding(session_id);
    match bot {
        Some(bot) => update_capsule_bot_identity(
            &bot.bot_id,
            &bot.bot_name,
            &bot.expression,
            bot.avatar_revision,
        ),
        None => update_capsule_bot_identity("", "", "", 0),
    }
    #[cfg(target_os = "android")]
    {
        android_jni::update_capsule_status(state, summary, session_id);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (state, summary, session_id);
    }
}

/// Pushes the Bot 3D avatar identity associated with the current floating
/// capsule session (empty `bot_id` clears the Bot avatar and restores the
/// minimal status dot). No-op on non-Android platforms.
pub fn update_capsule_bot_identity(
    bot_id: &str,
    bot_name: &str,
    expression: &str,
    avatar_revision: u64,
) {
    #[cfg(target_os = "android")]
    {
        android_jni::update_capsule_bot_identity(bot_id, bot_name, expression, avatar_revision);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (bot_id, bot_name, expression, avatar_revision);
    }
}

/// Whether this build can push a live screen stream.
///
/// The stream rides the same `ImageReader` drain the virtual screen already
/// runs, so every build that has a virtual screen has it; the flag exists so a
/// future platform without that drain can say so instead of advertising a
/// capability it cannot honour.
pub fn vscreen_stream_supported() -> bool {
    cfg!(target_os = "android")
}

/// Updates the `android_vscreen.v1` and `phone_frame_ack.v1` capability
/// advertisements in Remote v2 `Hello`.
pub fn set_vscreen_capable(capable: bool) {
    vibex_remote_client::set_extra_client_capability(REMOTE_CAPABILITY_ANDROID_VSCREEN_V1, capable);
    vibex_remote_client::set_extra_client_capability(REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1, capable);
}

/// Registers the reverse device-RPC and live frame-ack handlers on the active
/// `RemoteTransport`.
pub fn attach_transport(transport: Arc<dyn RemoteTransport>) {
    if vscreen_stream_supported() {
        vibex_remote_client::set_extra_client_capability(
            REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1,
            true,
        );
    }
    *transport_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(Arc::clone(&transport));
    let handler_transport = Arc::clone(&transport);
    transport.set_device_rpc_handler(Some(Arc::new(move |request: RemoteDeviceRpcRequestV2| {
        handle_incoming_rpc(Arc::clone(&handler_transport), request);
    })));
    transport.set_phone_frame_ack_handler(Some(Arc::new(on_frame_ack)));
}

/// Clears the active `RemoteTransport` binding when a session detaches.
pub fn detach_transport() {
    live_stream_sender().clear();
    let existing = transport_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(existing) = existing {
        existing.set_device_rpc_handler(None);
        existing.set_phone_frame_ack_handler(None);
    }
    stop_stream_locally();
    let should_end_remote = {
        let mut guard = state_slot()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if guard.self_test_active {
            false
        } else {
            let had_active = guard.display_active
                || guard.active_session_id.is_some()
                || guard.control_state != "idle"
                || guard.foreground_app.is_some();
            guard.display_active = false;
            guard.control_state = "idle".to_owned();
            guard.foreground_app = None;
            guard.active_session_id = None;
            had_active
        }
    };
    if should_end_remote {
        bump_revision();
        #[cfg(target_os = "android")]
        {
            let _ = android_jni::handle_local_action("end_remote_session", "");
        }
    }
}

/// Stops any active live-preview stream when the mobile transport drops or
/// begins reconnecting so the encoder pump does not keep feeding stale frames
/// into a broken or freshly re-established Relay socket.
pub fn on_transport_disconnected() {
    live_stream_sender().clear();
    stop_stream_locally();
}

fn stop_stream_locally() {
    if !STREAMING.swap(false, Ordering::AcqRel) {
        return;
    }
    state_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .streaming = false;
    bump_revision();
    #[cfg(target_os = "android")]
    {
        let _ = android_jni::handle_local_action("stop_stream", "");
    }
}

fn on_frame_ack(ack: RemotePhoneFrameAckV2) {
    live_stream_sender().flow.on_ack(ack);
}

fn record_incoming_rpc_session(method: &str, session_id: Option<&str>, params: Option<&Value>) {
    let resolved_session = session_id
        .or_else(|| {
            params
                .and_then(|value| value.get("session_id"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let mut changed = false;
    {
        let mut guard = state_slot()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if method == "device.phone.session_end" {
            if guard.display_active
                || guard.active_session_id.is_some()
                || guard.control_state != "idle"
                || guard.foreground_app.is_some()
                || guard.self_test_active
            {
                guard.display_active = false;
                guard.control_state = "idle".to_owned();
                guard.foreground_app = None;
                guard.active_session_id = None;
                guard.self_test_active = false;
                changed = true;
            }
        } else if matches!(
            method,
            "device.phone.launch_app"
                | "device.phone.take_user_app"
                | "device.phone.observe"
                | "device.phone.act"
                | "device.phone.handoff"
                | "device.phone.stream_start"
        ) && let Some(sid) = resolved_session
            && guard.active_session_id.as_deref() != Some(sid)
        {
            guard.active_session_id = Some(sid.to_owned());
            changed = true;
        }
    }
    if changed {
        bump_revision();
    }
}

fn handle_incoming_rpc(transport: Arc<dyn RemoteTransport>, request: RemoteDeviceRpcRequestV2) {
    record_incoming_rpc_session(
        &request.method,
        request.session_id.as_ref().map(|id| id.as_str()),
        request.params.as_ref(),
    );
    #[cfg(target_os = "android")]
    {
        let req_id = request.request_id.as_str().to_owned();
        let method = request.method.clone();
        let params_json = request
            .params
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok())
            .unwrap_or_else(|| "{}".to_owned());
        let timeout_ms = i32::try_from(request.timeout_ms)
            .unwrap_or(20_000)
            .max(1_000);
        if android_jni::dispatch_rpc(&req_id, &method, &params_json, timeout_ms) {
            return;
        }
    }

    // Fallback when running on non-Android or before JNI bridge attaches.
    let response = RemoteDeviceRpcResponseV2 {
        request_id: request.request_id,
        ok: false,
        result: None,
        error: Some(RemoteDeviceRpcErrorV2 {
            code: "PHONE_BRIDGE_UNAVAILABLE".to_owned(),
            message: "Android virtual-screen bridge is not attached on this device".to_owned(),
            retryable: true,
        }),
        frame_attached: false,
        completed_at_ms: unix_timestamp_ms(),
    };
    crate::runtime::handle().spawn(async move {
        let _ = transport.send_device_rpc_response(response).await;
    });
}

/// Called from Android JNI when Kotlin completes an incoming PC Agent RPC.
pub fn on_rpc_response(request_id: String, envelope_json: String, jpeg_bytes: Option<Vec<u8>>) {
    let transport = transport_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let Some(transport) = transport else {
        return;
    };

    let parsed_id = RequestId::parse(&request_id).unwrap_or_else(|_| RequestId::new());
    let envelope: Value = serde_json::from_str(&envelope_json).unwrap_or_else(|_| {
        serde_json::json!({
            "ok": false,
            "error_code": "INVALID_HOST_ENVELOPE",
            "error_message": "Malformed JSON envelope from Android host"
        })
    });
    let has_frame = jpeg_bytes.as_ref().is_some_and(|b| !b.is_empty());
    let ok = envelope.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let response = if ok {
        RemoteDeviceRpcResponseV2 {
            request_id: parsed_id.clone(),
            ok: true,
            result: Some(envelope.get("payload").cloned().unwrap_or(Value::Null)),
            error: None,
            frame_attached: has_frame,
            completed_at_ms: unix_timestamp_ms(),
        }
    } else {
        RemoteDeviceRpcResponseV2 {
            request_id: parsed_id.clone(),
            ok: false,
            result: None,
            error: Some(RemoteDeviceRpcErrorV2 {
                code: envelope
                    .get("error_code")
                    .and_then(Value::as_str)
                    .unwrap_or("PHONE_ERROR")
                    .to_owned(),
                message: envelope
                    .get("error_message")
                    .and_then(Value::as_str)
                    .unwrap_or("Phone RPC failed")
                    .to_owned(),
                retryable: envelope
                    .get("retryable")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            frame_attached: false,
            completed_at_ms: unix_timestamp_ms(),
        }
    };

    crate::runtime::handle().spawn(async move {
        // Send the binary JPEG frame BEFORE the RPC JSON response so the PC
        // gateway attaches the frame to the pending request before completing it.
        if let Some(bytes) = jpeg_bytes
            && !bytes.is_empty()
        {
            let total = bytes.len() as u64;
            let payload_length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            let frame = RemoteBinaryFrame {
                header: RemoteBinaryFrameHeader {
                    protocol_version: RemoteProtocolVersion {
                        major: vibex_core::REMOTE_PROTOCOL_V2_MAJOR,
                        minor: vibex_core::REMOTE_PROTOCOL_V2_MINOR,
                    },
                    kind: RemoteBinaryFrameKind::PhoneScreenFrame,
                    stream_id: format!("phone-frame-{}", parsed_id.as_str()),
                    request_id: Some(parsed_id.clone()),
                    generation: 1,
                    sequence: 1,
                    offset: 0,
                    total_size: Some(total),
                    snapshot: true,
                    end_of_stream: true,
                    checksum_sha256: None,
                    payload_length,
                },
                payload: bytes,
            };
            if let Err(err) = transport.send_binary(frame).await {
                log::warn!("failed to send PhoneScreenFrame: {err}");
            }
        }
        if let Err(err) = transport.send_device_rpc_response(response).await {
            log::warn!("failed to send device RPC response: {err}");
        }
    });
}

/// Announces a stream-state change to the paired PC.
///
/// The PC decides whether a live panel is possible from the advertised
/// capability, so a change has to arrive as an event rather than wait for the
/// next status poll.
fn emit_readiness_with_stream(streaming: bool) {
    vibex_remote_client::set_extra_client_capability(
        REMOTE_CAPABILITY_ANDROID_VSCREEN_STREAM_V1,
        vscreen_stream_supported(),
    );
    let Some(transport) = transport_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
    else {
        return;
    };
    if transport.state().state != RemoteConnectionState::Online {
        return;
    }
    let payload = {
        let guard = state_slot()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        serde_json::json!({
            "ready": guard.ready,
            "controlState": guard.control_state,
            "streaming": streaming,
            "streamCapable": guard.stream_capable,
        })
    };
    let event = RemoteDeviceEventV2::new("phone.readiness_changed", Some(payload));
    crate::runtime::handle().spawn(async move {
        if let Err(err) = transport.send_device_event(event).await {
            log::debug!("stream readiness event skipped: {err}");
        }
    });
}

/// Records whether the device is pushing a live stream.
///
/// The stream capability is advertised from this flag rather than from the
/// build alone: a panel that was closed must stop claiming the device can
/// stream, or the PC would open a stream the phone is not going to feed.
///
/// The UI state carries both facts so the phone-side settings page can show
/// whether a stream is open right now, and [is_streaming] answers the same
/// question without taking the state lock.
pub fn set_streaming(streaming: bool) {
    STREAMING.store(streaming, Ordering::Relaxed);
    if !streaming {
        live_stream_sender().clear();
    }
    let stream_capable = vscreen_stream_supported();
    {
        let mut guard = state_slot()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.stream_capable = stream_capable;
        guard.streaming = streaming;
    }
    bump_revision();
    // The PC decides whether to open a live panel from the advertised
    // capability, so the change has to reach it as an event rather than wait
    // for the next status poll.
    emit_readiness_with_stream(streaming);
}

/// Whether a live stream is currently open on the device.
pub fn is_streaming() -> bool {
    STREAMING.load(Ordering::Relaxed)
}

const RELAY_MAX_IN_FLIGHT_FRAMES: u64 = 1;
const DIRECT_MAX_IN_FLIGHT_FRAMES: u64 = 2;
const RELAY_FRAME_ACK_TIMEOUT: Duration = Duration::from_secs(12);
const DIRECT_FRAME_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const LEGACY_RELAY_MIN_FRAME_INTERVAL: Duration = Duration::from_millis(1_000);

struct PendingLiveFrame<T> {
    target: T,
    stream_id: String,
    jpeg: Vec<u8>,
}

/// Single-slot latest-only queue for live screen frames.
///
/// Replacing the pending slot guarantees bounded memory and zero task pileup on
/// slow links; a single consumer sends frames strictly in order with monotonic
/// wire sequence numbers per `stream_id`.
struct LatestLiveFrameQueue<T> {
    pending: Mutex<Option<PendingLiveFrame<T>>>,
    notify: tokio::sync::Notify,
    sequence_state: Mutex<(Option<String>, u64)>,
}

impl<T> LatestLiveFrameQueue<T> {
    fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            notify: tokio::sync::Notify::new(),
            sequence_state: Mutex::new((None, 0)),
        }
    }

    fn enqueue(&self, target: T, stream_id: String, jpeg: Vec<u8>) {
        if jpeg.is_empty() {
            return;
        }
        let normalized_id = normalize_stream_id(stream_id);
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(PendingLiveFrame {
            target,
            stream_id: normalized_id,
            jpeg,
        });
        self.notify.notify_one();
    }

    fn take_pending(&self) -> Option<(T, RemoteBinaryFrame)> {
        let item = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()?;
        let sequence = {
            let mut seq = self
                .sequence_state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if seq.0.as_deref() != Some(item.stream_id.as_str()) {
                seq.0 = Some(item.stream_id.clone());
                seq.1 = 0;
            }
            seq.1 = seq.1.saturating_add(1);
            seq.1
        };
        let frame = build_live_phone_frame(item.stream_id, sequence, item.jpeg);
        Some((item.target, frame))
    }

    fn clear(&self) {
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }
}

impl<T: Clone> LatestLiveFrameQueue<T> {
    fn peek_meta(&self) -> Option<(T, String)> {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map(|item| (item.target.clone(), item.stream_id.clone()))
    }

    async fn wait_for_pending_meta(&self) -> (T, String) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(meta) = self.peek_meta() {
                return meta;
            }
            notified.await;
        }
    }
}

#[derive(Default)]
struct FlowControlState {
    stream_id: Option<String>,
    sent_sequence: u64,
    acked_sequence: u64,
    last_sent_at: Option<Instant>,
    generation: u64,
}

/// End-to-end live-preview flow controller.
///
/// Over Relay, a mobile client can push encrypted JPEGs faster than the Relay
/// room or PC socket drains them, starving heartbeats and reverse device RPCs.
/// When the paired desktop advertises `phone_frame_ack.v1`, this controller
/// bounds in-flight live frames (`1` over Relay, `2` over Direct) so the next
/// frame is sent only after the PC actually receives the previous one. Against
/// older desktops that do not emit `FrameAck`, Relay traffic falls back to
/// conservative pacing so it still avoids saturating the Relay queue.
struct LiveFrameFlowControl {
    state: Mutex<FlowControlState>,
    notify: tokio::sync::Notify,
}

impl LiveFrameFlowControl {
    fn new() -> Self {
        Self {
            state: Mutex::new(FlowControlState::default()),
            notify: tokio::sync::Notify::new(),
        }
    }

    fn on_ack(&self, ack: RemotePhoneFrameAckV2) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.stream_id.as_deref() == Some(ack.stream_id.as_str()) {
                state.acked_sequence = state.acked_sequence.max(ack.sequence);
            } else {
                // Ack arrived just before `record_sent` updated the new stream_id.
                state.stream_id = Some(ack.stream_id);
                state.sent_sequence = 0;
                state.acked_sequence = ack.sequence;
            }
        }
        self.notify.notify_waiters();
    }

    fn record_sent(&self, stream_id: &str, sequence: u64) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.last_sent_at = Some(Instant::now());
        if state.stream_id.as_deref() != Some(stream_id) {
            state.stream_id = Some(stream_id.to_string());
            state.acked_sequence = 0;
        }
        state.sent_sequence = state.sent_sequence.max(sequence);
    }

    fn reset(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.stream_id = None;
            state.sent_sequence = 0;
            state.acked_sequence = 0;
            state.last_sent_at = None;
            state.generation = state.generation.wrapping_add(1);
        }
        self.notify.notify_waiters();
    }

    /// Waits until the next frame for `stream_id` is permitted to enter the
    /// transport. Returns `false` if `reset()` fired while waiting (meaning the
    /// stream was stopped or the transport disconnected).
    async fn wait_for_send_window(
        &self,
        stream_id: &str,
        ack_enabled: bool,
        is_relay: bool,
        ack_timeout: Duration,
        legacy_relay_interval: Duration,
    ) -> bool {
        let start_generation = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .generation;

        if ack_enabled {
            let max_in_flight = if is_relay {
                RELAY_MAX_IN_FLIGHT_FRAMES
            } else {
                DIRECT_MAX_IN_FLIGHT_FRAMES
            };
            let deadline = tokio::time::Instant::now() + ack_timeout;
            loop {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if state.generation != start_generation {
                        return false;
                    }
                    let same_stream = state.stream_id.as_deref() == Some(stream_id);
                    let in_flight = if same_stream {
                        state.sent_sequence.saturating_sub(state.acked_sequence)
                    } else {
                        0
                    };
                    if in_flight < max_in_flight {
                        return true;
                    }
                }
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    // Soft fallback so a lost ack never wedges live preview permanently.
                    return self
                        .state
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .generation
                        == start_generation;
                }
            }
        }

        if is_relay {
            let remaining = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.generation != start_generation {
                    return false;
                }
                state
                    .last_sent_at
                    .and_then(|last| legacy_relay_interval.checked_sub(last.elapsed()))
            };
            if let Some(wait) = remaining
                && !wait.is_zero()
            {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = notified => {}
                }
                return self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .generation
                    == start_generation;
            }
        }

        true
    }
}

fn server_supports_frame_ack(transport: &dyn RemoteTransport) -> bool {
    transport.server_info().is_some_and(|info| {
        info.capabilities
            .iter()
            .any(|cap| cap == REMOTE_CAPABILITY_PHONE_FRAME_ACK_V1)
    })
}

fn normalize_stream_id(stream_id: String) -> String {
    if stream_id.starts_with(REMOTE_PHONE_STREAM_ID_PREFIX) {
        stream_id
    } else {
        format!("{REMOTE_PHONE_STREAM_ID_PREFIX}{stream_id}")
    }
}

fn build_live_phone_frame(stream_id: String, sequence: u64, jpeg: Vec<u8>) -> RemoteBinaryFrame {
    let payload_length = u32::try_from(jpeg.len()).unwrap_or(u32::MAX);
    RemoteBinaryFrame {
        header: RemoteBinaryFrameHeader {
            protocol_version: RemoteProtocolVersion {
                major: vibex_core::REMOTE_PROTOCOL_V2_MAJOR,
                minor: vibex_core::REMOTE_PROTOCOL_V2_MINOR,
            },
            kind: RemoteBinaryFrameKind::PhoneScreenFrame,
            stream_id,
            // No request id: this frame belongs to a stream, not to one call.
            request_id: None,
            generation: 1,
            sequence,
            offset: 0,
            total_size: Some(jpeg.len() as u64),
            snapshot: false,
            end_of_stream: false,
            checksum_sha256: None,
            payload_length,
        },
        payload: jpeg,
    }
}

struct LiveStreamSender {
    queue: LatestLiveFrameQueue<Arc<dyn RemoteTransport>>,
    flow: LiveFrameFlowControl,
    worker_started: std::sync::atomic::AtomicBool,
}

impl LiveStreamSender {
    fn new() -> Self {
        Self {
            queue: LatestLiveFrameQueue::new(),
            flow: LiveFrameFlowControl::new(),
            worker_started: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn ensure_worker(&self) {
        if self
            .worker_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            crate::runtime::handle().spawn(async move {
                let sender = live_stream_sender();
                loop {
                    let (transport, stream_id) = sender.queue.wait_for_pending_meta().await;
                    let is_relay = transport.is_relay_route();
                    let ack_enabled = server_supports_frame_ack(transport.as_ref());
                    let ack_timeout = if is_relay {
                        RELAY_FRAME_ACK_TIMEOUT
                    } else {
                        DIRECT_FRAME_ACK_TIMEOUT
                    };
                    if !sender
                        .flow
                        .wait_for_send_window(
                            &stream_id,
                            ack_enabled,
                            is_relay,
                            ack_timeout,
                            LEGACY_RELAY_MIN_FRAME_INTERVAL,
                        )
                        .await
                    {
                        continue;
                    }
                    let Some((transport, frame)) = sender.queue.take_pending() else {
                        continue;
                    };
                    if transport.state().state != RemoteConnectionState::Online {
                        sender.clear();
                        continue;
                    }
                    let frame_stream_id = frame.header.stream_id.clone();
                    let sequence = frame.header.sequence;
                    match transport.send_binary(frame).await {
                        Ok(()) => {
                            sender.flow.record_sent(&frame_stream_id, sequence);
                        }
                        Err(err) => {
                            log::debug!("dropped a live phone frame: {err}");
                            sender.clear();
                        }
                    }
                }
            });
        }
    }

    fn clear(&self) {
        self.queue.clear();
        self.flow.reset();
    }
}

static LIVE_STREAM_SENDER: OnceLock<LiveStreamSender> = OnceLock::new();

fn live_stream_sender() -> &'static LiveStreamSender {
    LIVE_STREAM_SENDER.get_or_init(LiveStreamSender::new)
}

/// Puts one encoded live frame on the binary channel.
///
/// Runs on the Kotlin frame drain thread, so it overwrites the single latest-only
/// slot and returns immediately: awaiting a socket write here would stall the
/// drain that every other frame depends on, and spawning a task per frame would
/// allow out-of-order sends or unbounded backlog on slow links.
pub fn on_stream_frame(stream_id: String, _sequence: u64, jpeg: Vec<u8>) {
    if jpeg.is_empty() {
        return;
    }
    let Some(transport) = transport_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
    else {
        return;
    };
    let sender = live_stream_sender();
    sender.ensure_worker();
    sender.queue.enqueue(transport, stream_id, jpeg);
}

/// Called from Android JNI when readiness, control state, or virtual display changes.
pub fn on_device_event(kind: String, payload_json: String) {
    let payload: Value = serde_json::from_str(&payload_json).unwrap_or(Value::Null);
    if kind == "phone.readiness_changed" {
        update_cached_from_value(&payload);
    } else if kind == "phone.control_state_changed" {
        {
            let mut guard = state_slot()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(cs) = payload.get("control_state").and_then(Value::as_str) {
                guard.control_state = cs.to_owned();
            }
            if let Some(fg) = payload.get("foreground_app").and_then(Value::as_str) {
                guard.foreground_app = Some(fg.to_owned());
            } else if guard.control_state == "idle" {
                guard.foreground_app = None;
            }
            if let Some(active) = payload.get("display_active").and_then(Value::as_bool) {
                guard.display_active = active;
            } else if guard.control_state == "idle" {
                guard.display_active = false;
            } else if let Some(did) = payload.get("display_id").and_then(Value::as_i64) {
                guard.display_active = did > 0;
            }
            if !guard.display_active || guard.control_state == "idle" {
                guard.display_active = false;
                guard.foreground_app = None;
                guard.active_session_id = None;
                guard.self_test_active = false;
            }
        }
        bump_revision();
    } else if kind == "phone.display_closed" {
        {
            let mut guard = state_slot()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.display_active = false;
            guard.control_state = "idle".to_owned();
            guard.foreground_app = None;
            guard.active_session_id = None;
            guard.self_test_active = false;
        }
        bump_revision();
    }

    let transport = transport_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    if let Some(transport) = transport {
        let event = RemoteDeviceEventV2 {
            event_id: vibex_core::EventId::new(),
            kind,
            payload: Some(payload),
            emitted_at_ms: unix_timestamp_ms(),
        };
        crate::runtime::handle().spawn(async move {
            if let Err(err) = transport.send_device_event(event).await {
                log::debug!("device event send skipped: {err}");
            }
        });
    }
}

fn update_cached_from_json(json: &str) {
    if let Ok(value) = serde_json::from_str::<Value>(json) {
        update_cached_from_value(&value);
    }
}

fn update_cached_from_value(v: &Value) {
    let mut guard = state_slot()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let control_state = v
        .get("control_state")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| guard.control_state.clone());
    let self_test_active = v
        .get("self_test_active")
        .and_then(Value::as_bool)
        .unwrap_or(guard.self_test_active);
    let raw_display_active = v
        .get("display_active")
        .and_then(Value::as_bool)
        .unwrap_or(guard.display_active);
    let display_active = raw_display_active && (control_state != "idle" || self_test_active);
    let foreground_app = if display_active && control_state != "idle" {
        v.get("foreground_app")
            .or_else(|| v.get("foreground_package"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| guard.foreground_app.clone())
    } else {
        None
    };
    let became_inactive = (!display_active || control_state == "idle")
        && (guard.display_active || guard.control_state != "idle");
    let active_session_id = if became_inactive {
        None
    } else {
        guard.active_session_id.clone()
    };

    let next = PhoneControlUiState {
        api_level: v
            .get("api_level")
            .or_else(|| v.get("android_api_level"))
            .and_then(Value::as_u64)
            .unwrap_or(guard.api_level as u64) as u32,
        api_supported: v
            .get("api_supported")
            .and_then(Value::as_bool)
            .unwrap_or(guard.api_supported),
        enabled_by_user: v
            .get("enabled_by_user")
            .and_then(Value::as_bool)
            .unwrap_or(guard.enabled_by_user),
        auto_mute: v
            .get("auto_mute")
            .and_then(Value::as_bool)
            .unwrap_or(guard.auto_mute),
        privilege_mode: v
            .get("privilege_mode")
            .or_else(|| v.get("privilege"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| guard.privilege_mode.clone()),
        privilege_ready: v
            .get("privilege_ready")
            .and_then(Value::as_bool)
            .unwrap_or(guard.privilege_ready),
        shizuku_alive: v
            .get("shizuku_alive")
            .and_then(Value::as_bool)
            .unwrap_or(guard.shizuku_alive),
        shizuku_granted: v
            .get("shizuku_granted")
            .and_then(Value::as_bool)
            .unwrap_or(guard.shizuku_granted),
        root_available: v
            .get("root_available")
            .and_then(Value::as_bool)
            .unwrap_or(guard.root_available),
        adb_paired: v
            .get("adb_paired")
            .and_then(Value::as_bool)
            .unwrap_or(guard.adb_paired),
        adb_pairing_active: v
            .get("adb_pairing_active")
            .and_then(Value::as_bool)
            .unwrap_or(guard.adb_pairing_active),
        adb_status_message: v
            .get("adb_status_message")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        usb_debugging_enabled: v
            .get("usb_debugging_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(guard.usb_debugging_enabled),
        local_adb_port_open: v
            .get("local_adb_port_open")
            .and_then(Value::as_bool)
            .unwrap_or(guard.local_adb_port_open),
        local_adb_authorized: v
            .get("local_adb_authorized")
            .and_then(Value::as_bool)
            .unwrap_or(guard.local_adb_authorized),
        local_adb_port: v
            .get("local_adb_port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok())
            .unwrap_or(if guard.local_adb_port > 0 {
                guard.local_adb_port
            } else {
                5555
            }),
        write_secure_settings_granted: v
            .get("write_secure_settings_granted")
            .and_then(Value::as_bool)
            .unwrap_or(guard.write_secure_settings_granted),
        overlay_ready: v
            .get("overlay_ready")
            .or_else(|| v.get("overlay_granted"))
            .and_then(Value::as_bool)
            .unwrap_or(guard.overlay_ready),
        accessibility_ready: v
            .get("accessibility_ready")
            .or_else(|| v.get("a11y_enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(guard.accessibility_ready),
        accessibility_malfunctioning: v
            .get("accessibility_malfunctioning")
            .or_else(|| v.get("a11y_malfunctioning"))
            .and_then(Value::as_bool)
            .unwrap_or(guard.accessibility_malfunctioning),
        battery_unrestricted: v
            .get("battery_unrestricted")
            .and_then(Value::as_bool)
            .unwrap_or(guard.battery_unrestricted),
        ready: v
            .get("ready")
            .and_then(Value::as_bool)
            .unwrap_or(guard.ready),
        control_state,
        display_active,
        foreground_app,
        active_session_id,
        self_test_active,
        blocked_app_count: v
            .get("blocked_app_count")
            .and_then(Value::as_u64)
            .unwrap_or(guard.blocked_app_count as u64) as u32,
        read_only_app_count: v
            .get("read_only_app_count")
            .and_then(Value::as_u64)
            .unwrap_or(guard.read_only_app_count as u64) as u32,
        app_policies: v
            .get("app_policies")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        Some(PhoneAppPolicyEntry {
                            package_name: row.get("package_name")?.as_str()?.to_owned(),
                            label: row
                                .get("label")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            access_mode: row
                                .get("access_mode")
                                .and_then(Value::as_str)
                                .unwrap_or("allowed")
                                .to_owned(),
                            is_default_blocked: row
                                .get("is_default_blocked")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            is_overridden: row
                                .get("is_overridden")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            locked: row.get("locked").and_then(Value::as_bool).unwrap_or(false),
                            reason: row
                                .get("reason")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned),
                        })
                    })
                    .collect()
            })
            .unwrap_or_else(|| guard.app_policies.clone()),
        stream_capable: v
            .get("stream_capable")
            .and_then(Value::as_bool)
            .unwrap_or(guard.stream_capable),
        streaming: v
            .get("streaming")
            .and_then(Value::as_bool)
            .unwrap_or(guard.streaming),
        capsule_enabled: v
            .get("capsule_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(guard.capsule_enabled),
        capsule_auto_dock: v
            .get("capsule_auto_dock")
            .and_then(Value::as_bool)
            .unwrap_or(guard.capsule_auto_dock),
        capsule_hide_fullscreen: v
            .get("capsule_hide_fullscreen")
            .and_then(Value::as_bool)
            .unwrap_or(guard.capsule_hide_fullscreen),
        capsule_tile_enabled: v
            .get("capsule_tile_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(guard.capsule_tile_enabled),
    };
    if *guard != next {
        *guard = next;
        bump_revision();
    }
}

#[cfg(target_os = "android")]
pub(crate) mod android_jni {
    use std::sync::{Mutex, OnceLock};

    use jni::{
        JavaVM, jni_sig, jni_str,
        objects::{JClass, JString, JValue},
        refs::Global,
    };

    struct BridgeHandle {
        vm: JavaVM,
        native_host_class: Global<JClass<'static>>,
    }

    static BRIDGE: OnceLock<Mutex<Option<BridgeHandle>>> = OnceLock::new();

    fn slot() -> &'static Mutex<Option<BridgeHandle>> {
        BRIDGE.get_or_init(|| Mutex::new(None))
    }

    pub fn attach(vm: JavaVM, native_host_class: Global<JClass<'static>>) {
        *slot().lock().unwrap_or_else(|error| error.into_inner()) = Some(BridgeHandle {
            vm,
            native_host_class,
        });
        if let Some(json) = get_status_json() {
            super::update_cached_from_json(&json);
        }
    }

    pub fn dispatch_rpc(
        request_id: &str,
        method: &str,
        params_json: &str,
        timeout_ms: i32,
    ) -> bool {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let Some(handle) = guard.as_ref() else {
            return false;
        };
        let result: jni::errors::Result<()> = handle.vm.attach_current_thread(|env| {
            let j_req = env.new_string(request_id)?;
            let j_method = env.new_string(method)?;
            let j_params = env.new_string(params_json)?;
            env.call_static_method(
                &handle.native_host_class,
                jni_str!("dispatchPhoneRpc"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;I)V"),
                &[
                    JValue::Object(&j_req),
                    JValue::Object(&j_method),
                    JValue::Object(&j_params),
                    JValue::Int(timeout_ms),
                ],
            )?;
            Ok(())
        });
        if let Err(err) = result {
            log::warn!("JNI dispatchPhoneRpc failed: {err}");
            return false;
        }
        true
    }

    pub fn get_status_json() -> Option<String> {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let handle = guard.as_ref()?;
        let result: jni::errors::Result<Option<String>> = handle.vm.attach_current_thread(|env| {
            let ret = env.call_static_method(
                &handle.native_host_class,
                jni_str!("getPhoneStatusJson"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?;
            let obj = ret.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let jstr = env.cast_local::<JString>(obj)?;
            Ok(Some(jstr.to_string()))
        });
        result.ok().flatten()
    }

    pub fn handle_local_action(action: &str, arg: &str) -> Option<String> {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let handle = guard.as_ref()?;
        let result: jni::errors::Result<Option<String>> = handle.vm.attach_current_thread(|env| {
            let j_action = env.new_string(action)?;
            let j_arg = env.new_string(arg)?;
            let ret = env.call_static_method(
                &handle.native_host_class,
                jni_str!("handlePhoneLocalAction"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&j_action), JValue::Object(&j_arg)],
            )?;
            let obj = ret.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let jstr = env.cast_local::<JString>(obj)?;
            Ok(Some(jstr.to_string()))
        });
        result.ok().flatten()
    }

    pub fn update_capsule_status(state: &str, summary: &str, session_id: &str) {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let Some(handle) = guard.as_ref() else {
            return;
        };
        let result: jni::errors::Result<()> = handle.vm.attach_current_thread(|env| {
            let j_state = env.new_string(state)?;
            let j_summary = env.new_string(summary)?;
            let j_session_id = env.new_string(session_id)?;
            env.call_static_method(
                &handle.native_host_class,
                jni_str!("updateCapsuleStatus"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                &[
                    JValue::Object(&j_state),
                    JValue::Object(&j_summary),
                    JValue::Object(&j_session_id),
                ],
            )?;
            Ok(())
        });
        if let Err(err) = result {
            log::debug!("JNI updateCapsuleStatus skipped: {err}");
        }
    }

    pub fn update_capsule_bot_identity(
        bot_id: &str,
        bot_name: &str,
        expression: &str,
        avatar_revision: u64,
    ) {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let Some(handle) = guard.as_ref() else {
            return;
        };
        let result: jni::errors::Result<()> = handle.vm.attach_current_thread(|env| {
            let j_bot_id = env.new_string(bot_id)?;
            let j_bot_name = env.new_string(bot_name)?;
            let j_expression = env.new_string(expression)?;
            env.call_static_method(
                &handle.native_host_class,
                jni_str!("updateCapsuleBotIdentity"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V"),
                &[
                    JValue::Object(&j_bot_id),
                    JValue::Object(&j_bot_name),
                    JValue::Object(&j_expression),
                    JValue::Long(avatar_revision as i64),
                ],
            )?;
            Ok(())
        });
        if let Err(err) = result {
            log::debug!("JNI updateCapsuleBotIdentity skipped: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_live_frame_queue_coalesces_and_orders_sequences() {
        let queue = LatestLiveFrameQueue::<u32>::new();
        queue.enqueue(1, "42".to_string(), vec![1, 2, 3]);
        queue.enqueue(1, "42".to_string(), vec![4, 5, 6]);
        queue.enqueue(1, "42".to_string(), vec![7, 8, 9]);

        // Only the latest frame survives; wire sequence starts at 1 with normalized prefix.
        let (target, frame1) = queue.take_pending().expect("frame 1");
        assert_eq!(target, 1);
        assert_eq!(
            frame1.header.stream_id,
            format!("{REMOTE_PHONE_STREAM_ID_PREFIX}42")
        );
        assert_eq!(frame1.header.sequence, 1);
        assert_eq!(frame1.payload, vec![7, 8, 9]);
        assert!(queue.take_pending().is_none());

        // Next frame on the same stream advances sequence monotonically.
        queue.enqueue(
            1,
            format!("{REMOTE_PHONE_STREAM_ID_PREFIX}42"),
            vec![10, 11],
        );
        let (_, frame2) = queue.take_pending().expect("frame 2");
        assert_eq!(frame2.header.sequence, 2);
        assert_eq!(frame2.payload, vec![10, 11]);

        // Switching to a new stream_id resets sequence back to 1.
        queue.enqueue(2, "99".to_string(), vec![99]);
        let (target2, frame3) = queue.take_pending().expect("frame 3");
        assert_eq!(target2, 2);
        assert_eq!(
            frame3.header.stream_id,
            format!("{REMOTE_PHONE_STREAM_ID_PREFIX}99")
        );
        assert_eq!(frame3.header.sequence, 1);

        // Clearing drops any pending unsent frame.
        queue.enqueue(2, "99".to_string(), vec![100]);
        queue.clear();
        assert!(queue.take_pending().is_none());
    }

    #[tokio::test]
    async fn live_frame_flow_control_enforces_relay_window_and_unblocks_on_ack() {
        let flow = Arc::new(LiveFrameFlowControl::new());
        let stream_id = format!("{REMOTE_PHONE_STREAM_ID_PREFIX}1");

        // First frame enters immediately.
        assert!(
            flow.wait_for_send_window(
                &stream_id,
                true,
                true,
                Duration::from_secs(2),
                Duration::from_millis(500),
            )
            .await
        );
        flow.record_sent(&stream_id, 1);

        // Second frame over Relay blocks because window is 1.
        let flow_waiter = Arc::clone(&flow);
        let waiter_stream_id = stream_id.clone();
        let waiter = tokio::spawn(async move {
            flow_waiter
                .wait_for_send_window(
                    &waiter_stream_id,
                    true,
                    true,
                    Duration::from_secs(2),
                    Duration::from_millis(500),
                )
                .await
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            !waiter.is_finished(),
            "Relay flow control must hold the second frame until FrameAck arrives"
        );

        // Matching FrameAck unblocks immediately.
        flow.on_ack(RemotePhoneFrameAckV2 {
            stream_id: stream_id.clone(),
            sequence: 1,
        });
        let allowed = tokio::time::timeout(Duration::from_millis(200), waiter)
            .await
            .expect("waiter should wake immediately after FrameAck")
            .unwrap();
        assert!(allowed);

        // Switching to a different stream_id opens window immediately even if old stream unacked.
        flow.record_sent(&stream_id, 2);
        let new_stream = format!("{REMOTE_PHONE_STREAM_ID_PREFIX}2");
        assert!(
            flow.wait_for_send_window(
                &new_stream,
                true,
                true,
                Duration::from_millis(100),
                Duration::from_millis(500),
            )
            .await
        );
    }

    #[tokio::test]
    async fn live_frame_flow_control_direct_window_and_reset_cancellation() {
        let flow = Arc::new(LiveFrameFlowControl::new());
        let stream_id = format!("{REMOTE_PHONE_STREAM_ID_PREFIX}7");

        // Direct allows 2 frames in flight.
        flow.record_sent(&stream_id, 1);
        assert!(
            flow.wait_for_send_window(
                &stream_id,
                true,
                false,
                Duration::from_secs(2),
                Duration::from_millis(500),
            )
            .await
        );
        flow.record_sent(&stream_id, 2);

        // 3rd frame blocks until reset() cancels it.
        let flow_waiter = Arc::clone(&flow);
        let waiter_stream_id = stream_id.clone();
        let waiter = tokio::spawn(async move {
            flow_waiter
                .wait_for_send_window(
                    &waiter_stream_id,
                    true,
                    false,
                    Duration::from_secs(2),
                    Duration::from_millis(500),
                )
                .await
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished());

        flow.reset();
        let allowed = tokio::time::timeout(Duration::from_millis(200), waiter)
            .await
            .expect("reset() must wake blocked sender immediately")
            .unwrap();
        assert!(!allowed);
    }

    #[tokio::test]
    async fn live_frame_flow_control_legacy_relay_paces_without_ack() {
        let flow = LiveFrameFlowControl::new();
        let stream_id = format!("{REMOTE_PHONE_STREAM_ID_PREFIX}9");
        flow.record_sent(&stream_id, 1);

        let started = Instant::now();
        let allowed = flow
            .wait_for_send_window(
                &stream_id,
                false,
                true,
                Duration::from_secs(2),
                Duration::from_millis(60),
            )
            .await;
        assert!(allowed);
        assert!(
            started.elapsed() >= Duration::from_millis(45),
            "legacy Relay mode without FrameAck must enforce conservative frame pacing"
        );
    }

    #[test]
    fn parses_accessibility_malfunctioning_status_from_android_json() {
        update_cached_from_json(
            r#"{
                "accessibility_ready": false,
                "accessibility_malfunctioning": true,
                "write_secure_settings_granted": true
            }"#,
        );
        let snap = state_slot().lock().unwrap().clone();
        assert!(!snap.accessibility_ready);
        assert!(snap.accessibility_malfunctioning);
        assert!(snap.write_secure_settings_granted);

        update_cached_from_json(
            r#"{
                "accessibility_ready": true,
                "a11y_malfunctioning": false
            }"#,
        );
        let recovered = state_slot().lock().unwrap().clone();
        assert!(recovered.accessibility_ready);
        assert!(!recovered.accessibility_malfunctioning);
    }

    #[test]
    fn tracks_controlling_session_and_clears_state_on_session_end_and_idle() {
        // Start from a clean idle state.
        on_device_event(
            "phone.display_closed".to_string(),
            r#"{"reason":"test_reset"}"#.to_string(),
        );

        // Incoming launch_app records the controlling session even before the
        // display finishes transitioning to ai_active.
        record_incoming_rpc_session("device.phone.launch_app", Some("sess-phone-1"), None);
        // A concurrent idle readiness refresh during launch must not drop the
        // recorded session ID.
        update_cached_from_json(r#"{"control_state":"idle","display_active":false}"#);
        assert_eq!(
            state_slot().lock().unwrap().active_session_id.as_deref(),
            Some("sess-phone-1")
        );

        // Engine enters ai_active on display 7.
        on_device_event(
            "phone.control_state_changed".to_string(),
            r#"{"control_state":"ai_active","foreground_app":"Muse","display_id":7,"display_active":true}"#
                .to_string(),
        );
        let active = state_slot().lock().unwrap().clone();
        assert!(active.display_active);
        assert_eq!(active.control_state, "ai_active");
        assert_eq!(active.foreground_app.as_deref(), Some("Muse"));
        assert_eq!(active.active_session_id.as_deref(), Some("sess-phone-1"));

        // A parked idle display (display_active=true, control_state=idle, self_test_active=false)
        // must normalize to inactive and clear session/foreground metadata.
        update_cached_from_json(
            r#"{"control_state":"idle","display_active":true,"self_test_active":false,"foreground_app":"Muse"}"#,
        );
        let parked = state_slot().lock().unwrap().clone();
        assert!(!parked.display_active);
        assert_eq!(parked.control_state, "idle");
        assert_eq!(parked.foreground_app, None);
        assert_eq!(parked.active_session_id, None);

        // Re-activate under a second session and verify device.phone.session_end clears it.
        record_incoming_rpc_session(
            "device.phone.take_user_app",
            None,
            Some(&serde_json::json!({"session_id": "sess-phone-2"})),
        );
        on_device_event(
            "phone.control_state_changed".to_string(),
            r#"{"control_state":"ai_active","foreground_app":"Notes","display_id":8,"display_active":true}"#
                .to_string(),
        );
        assert_eq!(
            state_slot().lock().unwrap().active_session_id.as_deref(),
            Some("sess-phone-2")
        );

        record_incoming_rpc_session("device.phone.session_end", Some("sess-phone-2"), None);
        let ended = state_slot().lock().unwrap().clone();
        assert!(!ended.display_active);
        assert_eq!(ended.control_state, "idle");
        assert_eq!(ended.foreground_app, None);
        assert_eq!(ended.active_session_id, None);
    }

    fn poison_mutex<T>(mutex: &Mutex<T>) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = mutex.lock().unwrap_or_else(|error| error.into_inner());
            panic!("intentional poison for recovery test");
        }));
        assert!(mutex.is_poisoned());
    }

    #[tokio::test]
    async fn live_frame_queue_and_flow_control_recover_from_poisoned_mutexes() {
        let queue = LatestLiveFrameQueue::<u32>::new();
        poison_mutex(&queue.pending);
        poison_mutex(&queue.sequence_state);

        queue.enqueue(7, "stream_recover".to_string(), vec![1, 2, 3]);
        assert_eq!(
            queue.peek_meta(),
            Some((7, format!("{REMOTE_PHONE_STREAM_ID_PREFIX}stream_recover")))
        );
        let (target, frame) = queue
            .take_pending()
            .expect("queue must recover from poisoned pending and sequence_state locks");
        assert_eq!(target, 7);
        assert_eq!(frame.header.sequence, 1);
        assert_eq!(frame.payload, vec![1, 2, 3]);

        let flow = LiveFrameFlowControl::new();
        poison_mutex(&flow.state);
        let stream_id = format!("{REMOTE_PHONE_STREAM_ID_PREFIX}stream_recover");
        assert!(
            flow.wait_for_send_window(
                &stream_id,
                true,
                true,
                Duration::from_millis(200),
                Duration::from_millis(50),
            )
            .await
        );
        flow.record_sent(&stream_id, 1);
        flow.on_ack(RemotePhoneFrameAckV2 {
            stream_id: stream_id.clone(),
            sequence: 1,
        });
        assert!(
            flow.wait_for_send_window(
                &stream_id,
                true,
                true,
                Duration::from_millis(200),
                Duration::from_millis(50),
            )
            .await
        );
    }
}
