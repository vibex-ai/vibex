//! The Swift host's entry point.
//!
//! The Swift shell (`ios/`) creates a container `UIView` in its own view
//! hierarchy and hands it here; the app mounts into it, sized to the
//! container, and the returned pointer stops it when the shell goes away.
//!
//! The rest of the surface mirrors the Android host's (`android/`): the shell
//! owns the camera and Bonjour, so it reports what it saw into
//! [`crate::host`] and polls a small request queue for what the app asks it to
//! do. The C ABI is declared for Swift in `ios/Headers/VibexMobile.h`, which
//! is the app's only contract with the shell.

use std::ffi::{CStr, c_char, c_void};

use nsh_platform_ios::{AppView, SurfaceOptions};
use objc2::MainThreadMarker;
use objc2_ui_kit::UIView;

use crate::host::{self, HostEvent};

/// Mounts the app into `host`, returning the view that owns it.
///
/// The pointer must be passed back to [`vibex_mobile_detach`] once, when
/// the shell is done with it.
///
/// # Safety
///
/// `host` must be a live `UIView` on the main thread that stays alive while
/// the app runs.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_attach(host: *mut c_void) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return std::ptr::null_mut();
    };
    // `log` lines from Rust and nsh go to the unified log, where Console and
    // `log stream` show them under the host app's bundle identifier.
    let mut logging = nsh_platform_apple::unified_log::Options::default();
    // Lines on a terminal's stderr share it with the host app's own.
    logging.stderr_prefix = "[vibex] ";
    nsh_platform_apple::unified_log::install(logging);
    // SAFETY: the caller passes a live UIView on the main thread.
    let container = unsafe { &*(host as *const UIView) };
    let app = AppView::new(mtm, container.bounds(), SurfaceOptions::default());
    app.on_app_error(|err| {
        if let Some(stack) = err.stack.as_deref() {
            log::error!(
                "nsh app error ({:?}, fatal={}): {}\n{}",
                err.kind,
                err.is_fatal(),
                err.message,
                stack
            );
        } else {
            log::error!(
                "nsh app error ({:?}, fatal={}): {}",
                err.kind,
                err.is_fatal(),
                err.message
            );
        }
    });
    // A standalone app runs without a sandbox's VM limits, as the Android host
    // asks NshView to do. Set before `run`, which loads the app.
    app.set_limits(nsh_core::js::Limits::standalone());
    container.addSubview(app.view());
    app.run(crate::phone_root());
    Box::into_raw(Box::new(app)) as *mut c_void
}

/// Stops the app mounted by [`vibex_mobile_attach`] and drops its view.
///
/// # Safety
///
/// `app` must be a pointer returned by [`vibex_mobile_attach`], passed once.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_detach(app: *mut c_void) {
    if app.is_null() {
        return;
    }
    // SAFETY: `app` came from `Box::into_raw` in `vibex_mobile_attach`.
    let app = unsafe { Box::from_raw(app as *mut AppView) };
    app.view().removeFromSuperview();
    drop(app);
}

/// Makes NSH's notification center the app's delegate.
///
/// The shell calls this before the app finishes launching, so a notification
/// press that started the process is kept until the app listens for it. Left
/// to `AppView::run`, a press from a cold start would be dropped.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_install_notifications() {
    nsh_platform_apple::notifications::install();
}

/// Names the phone the way iOS reports it ("Ada's iPhone"), so the runtime's
/// paired-device list is readable.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_set_device_name(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::set_device_name(&value);
}

/// Tells the app that Scan can use the shell's camera.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_set_scanner_available(available: i32) {
    host::set_scanner_available(available != 0);
}

/// Tells the app that Find can use the shell's Bonjour browser.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_set_discovery_available(available: i32) {
    host::set_discovery_available(available != 0);
}

/// Tells the app that the composer can open the shell's camera.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_set_camera_available(available: i32) {
    host::set_camera_available(available != 0);
}

/// Reports the pairing link the shell's camera read.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_scan_result(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::send(HostEvent::ScanResult(value));
}

/// Reports one local-network discovery event as the bridge's JSON contract.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_discovery_event(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::send_discovery_json(&value);
}

/// Reports the path of a photo the shell's camera wrote.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_camera_photo(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::set_camera_photo(&value);
}

/// Reports that the shell could not take a photo, and why.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_camera_failed(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::set_camera_failure(&value);
}

/// Reports text another app shared into Vibex (the share extension or a URL
/// scheme open).
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_share_text(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::share_text(&value);
}

/// Reports staged files (JSON array of `{path, label, mimeType}`) shared into
/// Vibex.
///
/// # Safety
///
/// `json` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_share_files(json: *const c_char) {
    let Some(json) = c_string(json) else {
        return;
    };
    host::share_attachments_json(&json);
}

/// Tells the app whether on-device speech recognition is available.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_set_voice_available(available: i32) {
    host::set_voice_available(available != 0);
}

/// Tells the app whether system speech recognition and microphone capture are available.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_set_voice_capabilities(
    system_speech_available: i32,
    microphone_available: i32,
) {
    host::set_voice_capabilities(system_speech_available != 0, microphone_available != 0);
}

/// Reports an interim speech transcript while listening.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_partial(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::push_voice_partial(&value);
}

/// Reports the finalized speech transcript.
///
/// # Safety
///
/// `value` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_final(value: *const c_char) {
    let Some(value) = c_string(value) else {
        return;
    };
    host::push_voice_final(&value);
}

/// Reports live voice recording elapsed time (ms) and normalized level (0..=100).
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_recording(elapsed_ms: u64, level: u8) {
    host::push_voice_recording(elapsed_ms, level.min(100));
}

/// Signals that system speech recognition fell back to local WAV recording for desktop STT.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_fallback_recording() {
    host::push_voice_fallback_recording();
}

/// Reports a staged 16 kHz mono WAV clip recorded for desktop STT transcription.
///
/// # Safety
///
/// `path`, `label`, and `mime_type` must be valid NUL-terminated C strings, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_audio_clip(
    path: *const c_char,
    label: *const c_char,
    mime_type: *const c_char,
) {
    let Some(path) = c_string(path) else {
        host::push_voice_ended();
        return;
    };
    let label = c_string(label).unwrap_or_default();
    let mime_type = c_string(mime_type).unwrap_or_default();
    host::push_voice_audio_clip(&path, &label, &mime_type);
}

/// Reports a speech recognition error message.
///
/// # Safety
///
/// `reason` must be a valid NUL-terminated C string, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_error(reason: *const c_char) {
    let Some(reason) = c_string(reason) else {
        return;
    };
    host::push_voice_error(&reason);
}

/// Reports that speech recognition stopped cleanly with no further results.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_voice_ended() {
    host::push_voice_ended();
}

/// Reports the Home Screen's "New session" quick action.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_new_session() {
    host::request_new_session();
}

/// Reports that the phone's default network path changed (Wi-Fi <-> cellular, VPN, or recovery).
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_network_changed() {
    host::note_network_changed();
}

/// Reports that the app returned to the foreground and should probe transport liveness promptly.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_connection_wake() {
    host::note_connection_wake();
}

/// The next thing the app asks the shell to do: 0 none, 1 scan, 2 start
/// discovery, 3 stop discovery, 4 camera, 5 app settings, 6 voice start (with
/// desktop STT WAV fallback), 7 voice stop, 8 voice cancel, 9 voice start
/// (system recognizer only). Poll it from the shell's own timer.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_take_host_request() -> i32 {
    host::take_request_code()
}

/// The pending screen-awake change: -1 none, 0 off, 1 on.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_take_keep_screen_on() -> i32 {
    host::take_keep_screen_on()
}

/// The pending "stay connected in the background" change: -1 none, 0 stop,
/// 1 start. iOS has no foreground service, so the shell answers it with a
/// background task (and keeps the connection while the system allows).
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_take_connection_service() -> i32 {
    host::take_connection_service()
}

/// Returns the pending sandboxed HTML sheet payload JSON (`{surfaceId, revision, title, html}`),
/// or null if none is queued. The caller must pass any non-null pointer to
/// [`vibex_mobile_free_string`].
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_take_html_sheet_json() -> *mut c_char {
    let Some(json) = host::take_html_sheet_json() else {
        return std::ptr::null_mut();
    };
    match std::ffi::CString::new(json) {
        Ok(cstr) => cstr.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Returns pending asynchronous MCP App bridge replies JSON array for the active HTML sheet,
/// or null if none are queued. Free any non-null pointer with [`vibex_mobile_free_string`].
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_take_html_sheet_bridge_replies_json() -> *mut c_char {
    let Some(json) = host::take_html_sheet_bridge_replies_json() else {
        return std::ptr::null_mut();
    };
    match std::ffi::CString::new(json) {
        Ok(cstr) => cstr.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Frees a C string previously returned by this library (e.g. [`vibex_mobile_take_html_sheet_json`]).
///
/// # Safety
///
/// `ptr` must be null or a pointer returned by a `vibex_mobile_take_*` function that transfers ownership.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_free_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` came from `CString::into_raw`.
    unsafe {
        drop(std::ffi::CString::from_raw(ptr));
    }
}

/// Receives a `vibex:action` payload forwarded from the iOS sandboxed HTML sheet.
///
/// # Safety
///
/// `surface_id`, `action_id`, and `values_json` must be valid NUL-terminated UTF-8 strings, or null.
#[unsafe(no_mangle)]
pub extern "C" fn vibex_mobile_html_sheet_action(
    surface_id: *const c_char,
    revision: u32,
    action_id: *const c_char,
    values_json: *const c_char,
) {
    let Some(surface_id) = c_string(surface_id) else {
        return;
    };
    let action_id = c_string(action_id).unwrap_or_default();
    let values_json = c_string(values_json).unwrap_or_else(|| "{}".to_owned());
    host::push_html_sheet_action(&surface_id, revision, &action_id, &values_json);
}

/// Reads a NUL-terminated UTF-8 string, if the pointer is valid.
fn c_string(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: the caller passes a NUL-terminated string.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .ok()
        .map(str::to_owned)
}
