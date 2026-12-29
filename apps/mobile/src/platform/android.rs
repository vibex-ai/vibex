//! The Kotlin host's entry point.
//!
//! The host adds a `com.longbridge.nsh.NshView` (a `FrameLayout`) to its own
//! layout and passes that view's native handle here; the Rust root mounts into
//! it. The handle is the package-private `NshView.handle` field the nsh AAR
//! documents for custom Rust hosts, read by the Kotlin shell and handed over
//! as a `jlong`.
//!
//! The export keeps the JNI ABI with plain C types (a `JNIEnv*`, a `jclass`
//! and a `jlong`) so this crate does not have to match the Kotlin side's `jni`
//! crate version.

use std::ffi::c_void;

use nsh_android::run_root;

/// Mounts the app into the `NshView` whose native handle is `handle`.
///
/// # Safety
///
/// `handle` must be the live handle of an `NshView` on the main thread, and
/// the view must stay alive until the app stops.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeRunRoot(
    _env: *mut c_void,
    _class: *mut c_void,
    handle: i64,
) {
    run_root(handle, crate::android_root());
}

/// Records that the host runs local-network discovery itself.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetDiscoveryAvailable(
    _env: *mut c_void,
    _class: *mut c_void,
    available: jni::sys::jboolean,
) {
    crate::host::set_discovery_available(available);
}

/// Records that the host can scan QR codes with its camera.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetScannerAvailable(
    _env: *mut c_void,
    _class: *mut c_void,
    available: jni::sys::jboolean,
) {
    crate::host::set_scanner_available(available);
}

use jni::{
    EnvUnowned,
    objects::{JClass, JString},
};

use crate::host::{self, HostEvent};

/// Reports the pairing link the host's camera read.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeScanResult(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::send(HostEvent::ScanResult(value.to_string()));
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Records that the host can open a camera for attachments.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetCameraAvailable(
    _env: *mut c_void,
    _class: *mut c_void,
    available: jni::sys::jboolean,
) {
    crate::host::set_camera_available(available);
}

/// Reports the path of a photo the host's camera wrote.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeCameraPhoto(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        crate::host::set_camera_photo(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Reports that the host could not take a photo, and why.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeCameraFailed(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        crate::host::set_camera_failure(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// The pending update APK URL, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeTakeUpdateUrl(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jni::sys::jstring {
    let Some(url) = crate::host::take_update_url() else {
        return std::ptr::null_mut();
    };
    let mut out = std::ptr::null_mut();
    env.with_env(|env| -> jni::errors::Result<()> {
        out = env.new_string(url)?.into_raw();
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
    out
}

/// Records a launcher shortcut asking for a new session.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeNewSession(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    host::request_new_session();
}

/// Records that the phone's default network changed (Wi-Fi <-> cellular, VPN,
/// or validated internet recovery).
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeNetworkChanged(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    host::note_network_changed();
}

/// Reports text another app shared into Vibex.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeShareText(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::share_text(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Reports staged files (JSON array of `{path, label, mimeType}`) shared into Vibex.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeShareFiles(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::share_attachments_json(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Tells the app whether on-device speech recognition is available.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetVoiceAvailable(
    _env: *mut c_void,
    _class: *mut c_void,
    available: jni::sys::jboolean,
) {
    host::set_voice_available(available);
}

/// Tells the app whether system speech recognition and microphone capture are available.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetVoiceCapabilities(
    _env: *mut c_void,
    _class: *mut c_void,
    system_speech_available: jni::sys::jboolean,
    microphone_available: jni::sys::jboolean,
) {
    host::set_voice_capabilities(system_speech_available, microphone_available);
}

/// Reports that system speech recognition fell back to local WAV recording for desktop STT.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoiceFallbackRecording(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    host::push_voice_fallback_recording();
}

/// Reports an interim speech transcript while listening.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoicePartial(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::push_voice_partial(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Reports the finalized speech transcript.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoiceFinal(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::push_voice_final(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Reports a speech recognition error message.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoiceError(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::push_voice_error(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Reports that speech recognition stopped cleanly with no further results.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoiceEnded(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    host::push_voice_ended();
}

/// Reports live voice recording elapsed time (ms) and normalized level (0..=100).
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoiceRecording(
    _env: *mut c_void,
    _class: *mut c_void,
    elapsed_ms: jni::sys::jlong,
    level: jni::sys::jint,
) {
    host::push_voice_recording(elapsed_ms.max(0) as u64, level.clamp(0, 100) as u8);
}

/// Reports a staged audio clip recorded when system speech recognition is unavailable.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeVoiceAudioClip(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    path: JString<'_>,
    label: JString<'_>,
    mime_type: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::push_voice_audio_clip(
            &path.to_string(),
            &label.to_string(),
            &mime_type.to_string(),
        );
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Reports one local-network discovery event as the bridge's JSON contract.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeDiscoveryEvent(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::send_discovery_json(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// The next thing the app asks the host to do: 0 none, 1 scan, 2 start
/// discovery, 3 stop discovery, 4 camera, 5 app settings. Poll it from the
/// host's UI loop.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeTakeHostRequest(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    crate::host::take_request_code()
}

/// Names the phone the way Android reports it (`android.os.Build.MODEL`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetDeviceName(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    value: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        crate::host::set_device_name(&value.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// The pending screen-awake change: -1 none, 0 off, 1 on. The host applies it
/// to its window flag on its own UI loop.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeTakeKeepScreenOn(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    crate::host::take_keep_screen_on()
}

/// The pending connection-service change: -1 none, 0 stop, 1 start.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeTakeConnectionService(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    crate::host::take_connection_service()
}

/// Returns whether the runtime currently wants the foreground connection
/// service running.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeConnectionServiceDesired(
    _env: *mut c_void,
    _class: *mut c_void,
) -> jni::sys::jboolean {
    jni::sys::jboolean::from(crate::host::is_connection_service_active())
}

/// Signals that the device woke from lockscreen / sleep and should check
/// connection liveness immediately.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeConnectionWake(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    crate::host::note_connection_wake();
}

fn jstring_from_str(mut env: EnvUnowned<'_>, value: &str) -> jni::sys::jstring {
    let mut out = std::ptr::null_mut();
    env.with_env(|env| -> jni::errors::Result<()> {
        out = env.new_string(value)?.into_raw();
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
    out
}

/// The localized notification body for the foreground connection service.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeConnectionServiceText(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jni::sys::jstring {
    jstring_from_str(env, crate::host::connection_service_copy().content_text)
}

/// The localized channel name for the foreground connection service.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeConnectionServiceChannelName(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jni::sys::jstring {
    jstring_from_str(env, crate::host::connection_service_copy().channel_name)
}

/// The localized channel description for the foreground connection service.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeConnectionServiceChannelDescription(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jni::sys::jstring {
    jstring_from_str(
        env,
        crate::host::connection_service_copy().channel_description,
    )
}

/// Captures the JVM and `NativeHost` class reference for event-driven phone RPCs
/// and background Live Updates pushes.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeAttachPhoneBridge(
    mut env: EnvUnowned<'_>,
    class: JClass<'_>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let vm = env.get_java_vm()?;
        let live_class = env.new_global_ref(&class)?;
        crate::live_activity::android_jni::attach(vm.clone(), live_class);
        let global_class = env.new_global_ref(class)?;
        crate::phone_control::android_jni::attach(vm, global_class);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Advertises or withdraws `android_vscreen.v1` capability in Remote v2 Hello.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeSetPhoneVScreenCapable(
    _env: *mut c_void,
    _class: *mut c_void,
    capable: jni::sys::jboolean,
) {
    crate::phone_control::set_vscreen_capable(capable);
}

/// Delivers an Android Kotlin RPC response (JSON envelope + optional JPEG frame) back to Rust.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeOnPhoneRpcResponse(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    request_id: JString<'_>,
    envelope_json: JString<'_>,
    jpeg_bytes: jni::objects::JByteArray<'_>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let req_id = request_id.to_string();
        let envelope = envelope_json.to_string();
        let bytes = if jpeg_bytes.is_null() {
            None
        } else {
            Some(env.convert_byte_array(jpeg_bytes)?)
        };
        crate::phone_control::on_rpc_response(req_id, envelope, bytes);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Records whether a live phone screen stream is open on the device.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeOnPhoneStreamState(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    streaming: jni::sys::jboolean,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        crate::phone_control::set_streaming(streaming);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Delivers one encoded live phone frame to Rust for the binary channel.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeOnPhoneStreamFrame(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    stream_id: JString<'_>,
    sequence: jni::sys::jlong,
    jpeg_bytes: jni::objects::JByteArray<'_>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        if jpeg_bytes.is_null() {
            return Ok(());
        }
        let id = stream_id.to_string();
        let bytes = env.convert_byte_array(jpeg_bytes)?;
        crate::phone_control::on_stream_frame(id, sequence as u64, bytes);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Delivers an asynchronous Android virtual-screen device event to Rust.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeOnPhoneDeviceEvent(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    kind: JString<'_>,
    payload_json: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        crate::phone_control::on_device_event(kind.to_string(), payload_json.to_string());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Receives a prompt submitted from the Android floating capsule quick-ask overlay.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeCapsuleQuickAsk(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    text: JString<'_>,
    new_session: jni::sys::jboolean,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        host::push_capsule_quick_ask(&text.to_string(), new_session);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Signals that the user triggered voice input from the Android floating capsule.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeCapsuleRequestVoice(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    host::request_capsule_voice();
}

/// Signals that the user requested opening the target session from the Android floating capsule.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeCapsuleOpenSession(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    session_id: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        let id = if session_id.is_null() {
            None
        } else {
            Some(session_id.to_string())
        };
        host::request_capsule_open_session(id.as_deref());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Returns the pending sandboxed HTML sheet payload JSON, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeTakeHtmlSheetJson(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jni::sys::jstring {
    let Some(json) = host::take_html_sheet_json() else {
        return std::ptr::null_mut();
    };
    jstring_from_str(env, &json)
}

/// Returns pending asynchronous MCP App bridge replies JSON array for the active HTML sheet, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeTakeHtmlSheetBridgeRepliesJson(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jni::sys::jstring {
    let Some(json) = host::take_html_sheet_bridge_replies_json() else {
        return std::ptr::null_mut();
    };
    jstring_from_str(env, &json)
}

/// Receives a `vibex:action` payload forwarded from the Android sandboxed WebView sheet.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeHtmlSheetAction(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    surface_id: JString<'_>,
    revision: jni::sys::jint,
    action_id: JString<'_>,
    values_json: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        let rev = revision.max(0) as u32;
        host::push_html_sheet_action(
            &surface_id.to_string(),
            rev,
            &action_id.to_string(),
            &values_json.to_string(),
        );
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

// -----------------------------------------------------------------------------
// Android Live Updates / Promoted Ongoing Notifications bridge
// -----------------------------------------------------------------------------

/// Signals that the user tapped a Live Update card or "Open" action to open a session.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeLiveActivityOpenSession(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    session_id: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        let id = if session_id.is_null() {
            None
        } else {
            Some(session_id.to_string())
        };
        crate::live_activity::push_open_session(id.as_deref());
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Delivers an Approve / Deny quick action tapped on a Live Update or lock-screen card.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeLiveActivityPermissionAction(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    session_id: JString<'_>,
    request_id: JString<'_>,
    provider_option_id: JString<'_>,
    approve: jni::sys::jboolean,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        let sid = if session_id.is_null() {
            String::new()
        } else {
            session_id.to_string()
        };
        let rid = if request_id.is_null() {
            String::new()
        } else {
            request_id.to_string()
        };
        let opt = if provider_option_id.is_null() {
            None
        } else {
            Some(provider_option_id.to_string())
        };
        crate::live_activity::push_permission_action(&sid, &rid, opt.as_deref(), approve);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Records that the user dismissed a transient Live Update card.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeLiveActivityDismissed(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    lead_key: JString<'_>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        if !lead_key.is_null() {
            crate::live_activity::push_dismissed(&lead_key.to_string());
        }
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Receives Android Live Updates capability & permission JSON and ensures the JNI push handle is attached.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeLiveActivitySystemStatus(
    mut env: EnvUnowned<'_>,
    class: JClass<'_>,
    status_json: JString<'_>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        if let (Ok(vm), Ok(global_class)) = (env.get_java_vm(), env.new_global_ref(class)) {
            crate::live_activity::android_jni::attach(vm, global_class);
        }
        if !status_json.is_null() {
            crate::live_activity::update_system_status_json(&status_json.to_string());
        }
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// Rasterizes a bundled Agent brand SVG into PNG bytes for Android Live Update icons, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeRenderAgentIconPng(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    agent_id: JString<'_>,
    agent_name: JString<'_>,
    size_px: jni::sys::jint,
    mono_white: jni::sys::jboolean,
    dark_mode: jni::sys::jboolean,
) -> jni::sys::jbyteArray {
    let mut out = std::ptr::null_mut();
    env.with_env(|env| -> jni::errors::Result<()> {
        let id = if agent_id.is_null() {
            String::new()
        } else {
            agent_id.to_string()
        };
        let name = if agent_name.is_null() {
            String::new()
        } else {
            agent_name.to_string()
        };
        if let Some(png) = crate::live_activity::render_agent_icon_png(
            &id,
            &name,
            size_px.max(16) as u32,
            mono_white,
            dark_mode,
        ) {
            out = env.byte_array_from_slice(&png)?.into_raw();
        }
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
    out
}

/// Rasterizes a Bot's dynamic 3D volumetric avatar frame into PNG bytes for
/// Android Live Updates and native notifications, or null when unavailable.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeRenderBotAvatarPng(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    bot_id: JString<'_>,
    expression: JString<'_>,
    frame_index: jni::sys::jint,
    size_px: jni::sys::jint,
    mono_white: jni::sys::jboolean,
    dark_mode: jni::sys::jboolean,
) -> jni::sys::jbyteArray {
    let mut out = std::ptr::null_mut();
    env.with_env(|env| -> jni::errors::Result<()> {
        let id = if bot_id.is_null() {
            String::new()
        } else {
            bot_id.to_string()
        };
        let expr = if expression.is_null() {
            String::new()
        } else {
            expression.to_string()
        };
        if let Some(png) = crate::live_activity::render_bot_avatar_png(
            &id,
            &expr,
            frame_index.max(0) as u32,
            size_px.max(16) as u32,
            mono_white,
            dark_mode,
        ) {
            out = env.byte_array_from_slice(&png)?.into_raw();
        }
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
    out
}

/// Projects one live 3D Bot frame into a compact binary vector command buffer
/// for direct Android Canvas rendering in the floating status capsule.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_ai_vibex_mobile_NativeHost_nativeProjectBotAvatarFrame(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    bot_id: JString<'_>,
    expression: JString<'_>,
    time_secs: jni::sys::jfloat,
    happy_boost: jni::sys::jboolean,
    gaze_x: jni::sys::jfloat,
    gaze_y: jni::sys::jfloat,
    has_gaze: jni::sys::jboolean,
    dark_mode: jni::sys::jboolean,
    reduced_motion: jni::sys::jboolean,
) -> jni::sys::jbyteArray {
    let mut out = std::ptr::null_mut();
    env.with_env(|env| -> jni::errors::Result<()> {
        let id = if bot_id.is_null() {
            String::new()
        } else {
            bot_id.to_string()
        };
        let expr = if expression.is_null() {
            String::new()
        } else {
            expression.to_string()
        };
        if let Some(bytes) = crate::live_activity::project_bot_avatar_frame_bytes(
            &id,
            &expr,
            time_secs,
            happy_boost,
            gaze_x,
            gaze_y,
            has_gaze,
            dark_mode,
            reduced_motion,
        ) {
            out = env.byte_array_from_slice(&bytes)?.into_raw();
        }
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
    out
}
