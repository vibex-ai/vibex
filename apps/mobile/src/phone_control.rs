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
    REMOTE_CAPABILITY_ANDROID_VSCREEN_V1, RemoteBinaryFrame, RemoteBinaryFrameHeader,
    RemoteBinaryFrameKind, RemoteDeviceEventV2, RemoteDeviceRpcErrorV2, RemoteDeviceRpcRequestV2,
    RemoteDeviceRpcResponseV2, RemoteProtocolVersion, RequestId, unix_timestamp_ms,
};
use vibex_mobile_ui::screens::settings::{PhoneAppPolicyEntry, PhoneControlUiState};
use vibex_remote_client::RemoteTransport;

static ACTIVE_TRANSPORT: OnceLock<Mutex<Option<Arc<dyn RemoteTransport>>>> = OnceLock::new();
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
    state_slot()
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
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
