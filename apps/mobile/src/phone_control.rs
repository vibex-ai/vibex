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

use serde_json::Value;
use vibex_core::{
    REMOTE_CAPABILITY_ANDROID_VSCREEN_STREAM_V1, REMOTE_CAPABILITY_ANDROID_VSCREEN_V1,
    REMOTE_PHONE_STREAM_ID_PREFIX, RemoteBinaryFrame, RemoteBinaryFrameHeader,
    RemoteBinaryFrameKind, RemoteDeviceEventV2, RemoteDeviceRpcErrorV2, RemoteDeviceRpcRequestV2,
    RemoteDeviceRpcResponseV2, RemoteProtocolVersion, RequestId, unix_timestamp_ms,
};
use vibex_mobile_ui::screens::settings::{PhoneAppPolicyEntry, PhoneControlUiState};
use vibex_remote_client::RemoteTransport;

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
        .map(|guard| guard.clone())
        .unwrap_or_default();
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

/// Whether this build can push a live screen stream.
///
/// The stream rides the same `ImageReader` drain the virtual screen already
/// runs, so every build that has a virtual screen has it; the flag exists so a
/// future platform without that drain can say so instead of advertising a
/// capability it cannot honour.
pub fn vscreen_stream_supported() -> bool {
    cfg!(target_os = "android")
}

/// Updates the `android_vscreen.v1` capability advertisement in Remote v2 `Hello`.
pub fn set_vscreen_capable(capable: bool) {
    vibex_remote_client::set_extra_client_capability(REMOTE_CAPABILITY_ANDROID_VSCREEN_V1, capable);
}

/// Registers the reverse device-RPC handler on the active `RemoteTransport`.
pub fn attach_transport(transport: Arc<dyn RemoteTransport>) {
    if let Ok(mut guard) = transport_slot().lock() {
        *guard = Some(Arc::clone(&transport));
    }
    let handler_transport = Arc::clone(&transport);
    transport.set_device_rpc_handler(Some(Arc::new(move |request: RemoteDeviceRpcRequestV2| {
        handle_incoming_rpc(Arc::clone(&handler_transport), request);
    })));
}

/// Clears the active `RemoteTransport` binding when a session disconnects.
pub fn detach_transport() {
    live_stream_sender().clear();
    if let Ok(mut guard) = transport_slot().lock()
        && let Some(existing) = guard.take()
    {
        existing.set_device_rpc_handler(None);
    }
}

fn handle_incoming_rpc(transport: Arc<dyn RemoteTransport>, request: RemoteDeviceRpcRequestV2) {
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
    let transport = transport_slot().lock().ok().and_then(|guard| guard.clone());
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
    let Some(transport) = transport_slot().lock().ok().and_then(|guard| guard.clone()) else {
        return;
    };
    let payload = {
        let guard = match state_slot().lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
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
    if let Ok(mut guard) = state_slot().lock() {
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
        if let Ok(mut guard) = self.pending.lock() {
            *guard = Some(PendingLiveFrame {
                target,
                stream_id: normalized_id,
                jpeg,
            });
        }
        self.notify.notify_one();
    }

    fn take_pending(&self) -> Option<(T, RemoteBinaryFrame)> {
        let item = self.pending.lock().ok().and_then(|mut g| g.take())?;
        let sequence = {
            let mut seq = self.sequence_state.lock().ok()?;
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
        if let Ok(mut guard) = self.pending.lock() {
            *guard = None;
        }
    }

    async fn next_frame(&self) -> (T, RemoteBinaryFrame) {
        loop {
            let notified = self.notify.notified();
            if let Some(item) = self.take_pending() {
                return item;
            }
            notified.await;
        }
    }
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
    worker_started: std::sync::atomic::AtomicBool,
}

impl LiveStreamSender {
    fn new() -> Self {
        Self {
            queue: LatestLiveFrameQueue::new(),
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
                    let (transport, frame) = sender.queue.next_frame().await;
                    if let Err(err) = transport.send_binary(frame).await {
                        log::debug!("dropped a live phone frame: {err}");
                    }
                }
            });
        }
    }

    fn clear(&self) {
        self.queue.clear();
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
    let Some(transport) = transport_slot().lock().ok().and_then(|guard| guard.clone()) else {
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
        if let Ok(mut guard) = state_slot().lock() {
            if let Some(cs) = payload.get("control_state").and_then(Value::as_str) {
                guard.control_state = cs.to_owned();
            }
            if let Some(fg) = payload.get("foreground_app").and_then(Value::as_str) {
                guard.foreground_app = Some(fg.to_owned());
            }
            if let Some(did) = payload.get("display_id").and_then(Value::as_i64) {
                guard.display_active = did > 0;
            }
        }
        bump_revision();
    } else if kind == "phone.display_closed" {
        if let Ok(mut guard) = state_slot().lock() {
            guard.display_active = false;
            guard.control_state = "idle".to_owned();
            guard.foreground_app = None;
            guard.self_test_active = false;
        }
        bump_revision();
    }

    let transport = transport_slot().lock().ok().and_then(|guard| guard.clone());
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
    if let Ok(mut guard) = state_slot().lock() {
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
            battery_unrestricted: v
                .get("battery_unrestricted")
                .and_then(Value::as_bool)
                .unwrap_or(guard.battery_unrestricted),
            ready: v
                .get("ready")
                .and_then(Value::as_bool)
                .unwrap_or(guard.ready),
            control_state: v
                .get("control_state")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| guard.control_state.clone()),
            display_active: v
                .get("display_active")
                .and_then(Value::as_bool)
                .unwrap_or(guard.display_active),
            foreground_app: v
                .get("foreground_app")
                .or_else(|| v.get("foreground_package"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            self_test_active: v
                .get("self_test_active")
                .and_then(Value::as_bool)
                .unwrap_or(guard.self_test_active),
            blocked_app_count: v
                .get("blocked_app_count")
                .and_then(Value::as_u64)
                .unwrap_or(guard.blocked_app_count as u64) as u32,
            read_only_app_count: v
                .get("read_only_app_count")
                .and_then(Value::as_u64)
                .unwrap_or(guard.read_only_app_count as u64)
                as u32,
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
        };
        if *guard != next {
            *guard = next;
            bump_revision();
        }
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
        if let Ok(mut guard) = slot().lock() {
            *guard = Some(BridgeHandle {
                vm,
                native_host_class,
            });
        }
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
        let guard = match slot().lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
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
        let guard = slot().lock().ok()?;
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
        let guard = slot().lock().ok()?;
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
}
