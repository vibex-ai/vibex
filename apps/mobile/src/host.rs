//! Events the platform hosts send into the running app.
//!
//! The Kotlin and Swift shells own the camera and the local-network browser,
//! so their results arrive here: a scanned pairing link, a discovered runtime
//! or a permission answer. The channel is process-wide because one phone runs
//! one surface; the app starts the reader once, on the engine thread, so the
//! pairing service's signals are written where they are owned.
//!
//! Discovery payloads are a small JSON contract until the host bridge is
//! aligned with the desktop's advertisements:
//!
//! - `{"kind":"candidate","key":"…","name":"…"}`
//! - `{"kind":"removed","key":"…"}`
//! - `{"kind":"permission_denied"}`
//! - `{"kind":"failed","message":"…"}`

use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
};

use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use crate::pairing::PairingService;

/// Something the host observed and the app should act on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "built by the platform entry points only")
)]
pub enum HostEvent {
    /// The camera read a pairing link or a server connection string.
    ScanResult(String),
    /// Discovery found a runtime. A zero-config runtime also carries the
    /// origins and identity a pairing session needs; the simplified marker
    /// (old hosts, tests) leaves them empty.
    DiscoveryCandidate {
        key: String,
        name: String,
        /// Every address the runtime advertised, best first. A host that only
        /// reports one address sends a single entry.
        origins: Vec<String>,
        server_id: Option<String>,
        server_key: Option<String>,
    },
    /// A runtime left the network.
    DiscoveryRemoved { key: String },
    /// The user refused local-network access.
    DiscoveryPermissionDenied,
    /// Discovery failed.
    DiscoveryFailed(String),
}

static SENDER: OnceLock<Mutex<Option<UnboundedSender<HostEvent>>>> = OnceLock::new();

/// Whether the host carries a live camera scanner (set by a custom host).
static SCANNER_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the host browses the local network itself (a custom host).
static DISCOVERY_AVAILABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Records that the host can scan a QR code with its camera. Called by the
/// host before it mounts the app.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_scanner_available(available: bool) {
    SCANNER_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
}

/// Whether Scan should ask the host for the camera instead of the photo
/// picker.
pub fn scanner_available() -> bool {
    SCANNER_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Records that the host runs discovery (NSD) itself.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_discovery_available(available: bool) {
    DISCOVERY_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
}

/// Whether Find should ask the host instead of browsing mDNS in Rust.
pub fn discovery_available() -> bool {
    DISCOVERY_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the host can open a camera for attachments.
static CAMERA_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The photo the camera host wrote, waiting for the engine to read it.
static CAMERA_PHOTO: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// Why the host could not take a photo, waiting for the engine to say so.
///
/// A camera that opens and closes without a picture is indistinguishable from
/// one that never opened, so the host reports its own failure: a missing
/// camera app, a permission the user refused, a capture it could not start.
/// Without this the button did nothing and said nothing.
static CAMERA_FAILURE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// A launcher shortcut asked for a new session.
static NEW_SESSION_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The host reported a default-network change (Wi-Fi <-> cellular, VPN toggle,
/// or validated internet recovery).
static NETWORK_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The APK URL waiting for the Android host to download and install.
static UPDATE_URL: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// Text another app shared into Vibex, waiting for the engine to take it.
static SHARED_TEXT: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// Maximum number of files accepted from a single system share batch.
pub const MAX_SHARED_ATTACHMENTS: usize = 9;

/// Maximum byte size accepted per shared attachment file (20 MiB).
pub const MAX_SHARED_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// A file staged by the platform host from a system share or screen capture,
/// ready for the session service to attach to the active draft.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SharedAttachment {
    pub path: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, alias = "mimeType")]
    pub mime_type: String,
}

/// Files another app shared (or the capture tool staged) into Vibex.
static SHARED_ATTACHMENTS: OnceLock<Mutex<Vec<SharedAttachment>>> = OnceLock::new();

/// Whether the host has a usable system speech recognizer available.
static VOICE_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the host has a microphone available for local audio capture (desktop STT fallback).
static VOICE_MICROPHONE_AVAILABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Speech recognition and voice recording updates reported by the platform host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    Partial(String),
    Final(String),
    FallbackRecording,
    Recording { elapsed_ms: u64, level: u8 },
    AudioClip(SharedAttachment),
    Error(String),
    Ended,
}

/// Maximum queued voice events retained if the UI engine is backgrounded.
pub const MAX_VOICE_EVENTS: usize = 256;

static VOICE_EVENTS: OnceLock<Mutex<VecDeque<VoiceEvent>>> = OnceLock::new();

/// A prompt submitted from the Android global floating quick-ask overlay.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapsuleQuickAsk {
    pub text: String,
    pub new_session: bool,
}

/// Maximum queued floating-capsule quick-ask prompts retained before dropping oldest.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
pub const MAX_CAPSULE_QUICK_ASKS: usize = 32;

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
static CAPSULE_QUICK_ASKS: OnceLock<Mutex<VecDeque<CapsuleQuickAsk>>> = OnceLock::new();
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
static CAPSULE_VOICE_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
static CAPSULE_OPEN_SESSION_REQUEST: OnceLock<Mutex<Option<Option<String>>>> = OnceLock::new();

/// The name the platform reports for this phone, once the host sets it.
static DEVICE_NAME: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// The screen-awake state the app wants, and the change the host has not
/// taken yet: -1 none, 0 off, 1 on.
static KEEP_SCREEN_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static KEEP_SCREEN_ON_REQUEST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// Localized strings for Android's foreground connection service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionServiceCopy {
    pub content_text: &'static str,
    pub channel_name: &'static str,
    pub channel_description: &'static str,
}

impl ConnectionServiceCopy {
    /// Returns the foreground-service notification copy in `language`.
    pub fn for_language(language: vibex_mobile_ui::copy::Language) -> Self {
        use vibex_mobile_ui::copy::Language;
        match language {
            Language::English => Self {
                content_text: "Connected to your desktop",
                channel_name: "Vibex connection",
                channel_description: "Keeps the desktop connection alive in the background",
            },
            Language::SimplifiedChinese => Self {
                content_text: "已连接桌面端",
                channel_name: "Vibex 连接",
                channel_description: "在后台保持与桌面端的连接",
            },
            Language::TraditionalChinese => Self {
                content_text: "已連線桌面版",
                channel_name: "Vibex 連線",
                channel_description: "在背景保持與桌面版的連線",
            },
            Language::Japanese => Self {
                content_text: "デスクトップに接続中",
                channel_name: "Vibex 接続",
                channel_description: "バックグラウンドでデスクトップとの接続を維持します",
            },
            Language::Korean => Self {
                content_text: "데스크톱에 연결됨",
                channel_name: "Vibex 연결",
                channel_description: "백그라운드에서 데스크톱 연결을 유지합니다",
            },
            Language::German => Self {
                content_text: "Mit dem Desktop verbunden",
                channel_name: "Vibex-Verbindung",
                channel_description: "Hält die Desktop-Verbindung im Hintergrund aufrecht",
            },
            Language::French => Self {
                content_text: "Connecté à votre ordinateur",
                channel_name: "Connexion Vibex",
                channel_description: "Maintient la connexion au bureau active en arrière-plan",
            },
            Language::Spanish => Self {
                content_text: "Conectado a tu escritorio",
                channel_name: "Conexión de Vibex",
                channel_description: "Mantiene activa la conexión con el escritorio en segundo plano",
            },
            Language::BrazilianPortuguese => Self {
                content_text: "Conectado ao seu desktop",
                channel_name: "Conexão do Vibex",
                channel_description: "Mantém a conexão com o desktop ativa em segundo plano",
            },
            Language::Russian => Self {
                content_text: "Подключено к компьютеру",
                channel_name: "Подключение Vibex",
                channel_description: "Поддерживает подключение к компьютеру в фоновом режиме",
            },
        }
    }
}

impl Default for ConnectionServiceCopy {
    fn default() -> Self {
        Self::for_language(vibex_mobile_ui::copy::Language::English)
    }
}

/// Whether the connection service is currently desired to be running.
static CONNECTION_SERVICE_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The connection-service change the host has not taken yet: -1 none, 0 stop,
/// 1 start. The service keeps the process runnable while the app is away.
static CONNECTION_SERVICE_REQUEST: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(-1);

/// Set when the platform wakes from sleep / lockscreen and wants the session
/// service to verify transport liveness without tearing down a healthy socket.
static CONNECTION_WAKE_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The localized notification strings last resolved on the engine thread.
///
/// `vibex_mobile_ui::copy` keeps the app's language preference in thread-local
/// storage on the engine thread, while the Android host polls JNI on the UI
/// thread; caching the resolved copy here bridges the two threads safely.
static CONNECTION_SERVICE_COPY: OnceLock<Mutex<ConnectionServiceCopy>> = OnceLock::new();

fn store_connection_service_copy(copy: ConnectionServiceCopy) -> bool {
    let slot = CONNECTION_SERVICE_COPY.get_or_init(|| Mutex::new(ConnectionServiceCopy::default()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    if *guard == copy {
        return false;
    }
    *guard = copy;
    true
}

/// Asks the host to hold the display awake (a running turn, an open terminal).
pub fn set_keep_screen_on(on: bool) {
    KEEP_SCREEN_ON.store(on, std::sync::atomic::Ordering::Relaxed);
    KEEP_SCREEN_ON_REQUEST.store(if on { 1 } else { 0 }, std::sync::atomic::Ordering::Relaxed);
}

/// The pending screen-awake change: -1 none, 0 off, 1 on.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts own windows")
)]
pub fn take_keep_screen_on() -> i32 {
    KEEP_SCREEN_ON_REQUEST.swap(-1, std::sync::atomic::Ordering::Relaxed)
}

/// Asks the host to keep the process runnable while the app is in the
/// background.
pub fn set_connection_service(on: bool) {
    if on {
        store_connection_service_copy(ConnectionServiceCopy::for_language(
            vibex_mobile_ui::copy::language(),
        ));
    }
    CONNECTION_SERVICE_ACTIVE.store(on, std::sync::atomic::Ordering::Relaxed);
    CONNECTION_SERVICE_REQUEST.store(if on { 1 } else { 0 }, std::sync::atomic::Ordering::Relaxed);
}

/// Returns whether the mobile runtime currently wants the background
/// connection service to be running.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts query desired keep-alive state")
)]
pub fn is_connection_service_active() -> bool {
    CONNECTION_SERVICE_ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Re-emits a start request if the connection service is currently desired,
/// allowing the platform host to restart it if the OS stopped it while idle.
pub fn ensure_connection_service() {
    if CONNECTION_SERVICE_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
        store_connection_service_copy(ConnectionServiceCopy::for_language(
            vibex_mobile_ui::copy::language(),
        ));
        CONNECTION_SERVICE_REQUEST.store(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Refreshes the cached notification copy for the current app language, and
/// asks the host to update the live banner if the service is already active.
pub fn sync_connection_service_language() {
    let changed = store_connection_service_copy(ConnectionServiceCopy::for_language(
        vibex_mobile_ui::copy::language(),
    ));
    if changed && CONNECTION_SERVICE_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
        CONNECTION_SERVICE_REQUEST.store(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Returns the cached foreground-service copy for the Android host.
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "the Android foreground service displays this copy"
    )
)]
pub fn connection_service_copy() -> ConnectionServiceCopy {
    CONNECTION_SERVICE_COPY
        .get()
        .map(|slot| *slot.lock().unwrap_or_else(|error| error.into_inner()))
        .unwrap_or_default()
}

/// The pending connection-service change: -1 none, 0 stop, 1 start.
///
/// Android starts a foreground service for it; iOS has none, so the shell
/// holds a background task instead. The request is the same either way.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts keep the connection alive")
)]
pub fn take_connection_service() -> i32 {
    CONNECTION_SERVICE_REQUEST.swap(-1, std::sync::atomic::Ordering::Relaxed)
}

/// Signals that the device woke from lockscreen / sleep and should check
/// connection liveness immediately.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the phone hosts on screen wake")
)]
pub fn note_connection_wake() {
    CONNECTION_WAKE_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Returns true once after the host reported a device wake event.
pub fn take_connection_wake() -> bool {
    CONNECTION_WAKE_PENDING.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Names the phone the way the platform does ("Pixel 8").
///
/// The runtime keeps this name in its paired-device list; the phone's own
/// credential identity is unchanged by it. A name the runtime would reject is
/// ignored rather than truncated.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform entry points only")
)]
pub fn set_device_name(name: &str) {
    let Some(name) = vibex_core::normalize_remote_display_name(name) else {
        return;
    };
    *DEVICE_NAME
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(name);
}

/// Records text a system share sent into the app.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts receive system shares")
)]
pub fn share_text(text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    *SHARED_TEXT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(text.to_owned());
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_camera_available(available: bool) {
    CAMERA_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
}

pub fn camera_available() -> bool {
    CAMERA_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Asks the host to open its camera.
pub fn request_camera() -> bool {
    if !camera_available() {
        return false;
    }
    push_request(HostRequest::Camera);
    true
}

/// Records the path of the photo the camera host wrote.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_camera_photo(path: &str) {
    if path.is_empty() {
        return;
    }
    *CAMERA_PHOTO
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(path.to_owned());
}

/// Takes the camera photo path, if one is waiting.
pub fn take_camera_photo() -> Option<String> {
    CAMERA_PHOTO.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    })
}

/// Records that the host could not take a photo, and why.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_camera_failure(reason: &str) {
    *CAMERA_FAILURE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(reason.to_owned());
}

/// Takes the reason the camera host failed, if it did.
pub fn take_camera_failure() -> Option<String> {
    CAMERA_FAILURE.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    })
}

/// Queues the install of the update at `url`.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "the Android host installs updates")
)]
pub fn request_update_install(url: &str) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    *UPDATE_URL
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(url.to_owned());
}

/// Takes the pending update URL.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "the Android host takes it")
)]
pub fn take_update_url() -> Option<String> {
    UPDATE_URL.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    })
}

/// Sentinel `action_id` used by native WebView bridges to forward `vibex:mcp_request` messages.
pub const HTML_SHEET_MCP_REQUEST_ACTION: &str = "__vibex_mcp_request__";

/// Maximum byte size accepted for a single WebView Sheet action or bridge reply payload (4 MiB).
pub const MAX_HTML_SHEET_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

/// Payload handed to the native iOS/Android host to open a Tier-2/3 sandboxed HTML or MCP App WebView Sheet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlSheetRequest {
    pub surface_id: String,
    pub revision: u32,
    pub title: String,
    pub origin_label: String,
    pub html: String,
}

/// Action or MCP bridge message posted back from a sandboxed mobile WebView Sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "consumed when native WebView posts bridge actions"
)]
pub struct HtmlSheetAction {
    pub surface_id: String,
    pub revision: u32,
    pub action_id: String,
    pub values_json: String,
}

/// Asynchronous reply pushed from Rust back into an open mobile WebView Sheet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlSheetBridgeReply {
    pub surface_id: String,
    pub request_id: String,
    pub response_json: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_url: Option<String>,
}

static HTML_SHEET_JSON: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static HTML_SHEET_ACTIONS: OnceLock<Mutex<VecDeque<HtmlSheetAction>>> = OnceLock::new();
static HTML_SHEET_REPLIES: OnceLock<Mutex<VecDeque<HtmlSheetBridgeReply>>> = OnceLock::new();

/// Queues a sandboxed HTML WebView Sheet to be presented by the native iOS/Android shell.
pub fn request_html_sheet(request: HtmlSheetRequest) {
    let Ok(json) = serde_json::to_string(&request) else {
        return;
    };
    *HTML_SHEET_JSON
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(json);
}

/// Takes the pending sandboxed HTML WebView Sheet payload JSON, if one is queued.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "polled by the iOS and Android shells")
)]
pub fn take_html_sheet_json() -> Option<String> {
    HTML_SHEET_JSON.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    })
}

/// Records an interactive action or MCP bridge request sent from the native sandboxed WebView Sheet.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "invoked by iOS/Android WebView bridge callbacks")
)]
pub fn push_html_sheet_action(surface_id: &str, revision: u32, action_id: &str, values_json: &str) {
    if surface_id.trim().is_empty() || values_json.len() > MAX_HTML_SHEET_PAYLOAD_BYTES {
        return;
    }
    let queue = HTML_SHEET_ACTIONS.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
    if guard.len() >= 32 {
        guard.pop_front();
    }
    guard.push_back(HtmlSheetAction {
        surface_id: surface_id.to_owned(),
        revision,
        action_id: action_id.to_owned(),
        values_json: values_json.to_owned(),
    });
}

/// Drains queued WebView Sheet actions posted by the native host.
#[allow(dead_code, reason = "available to session pollers and tests")]
pub fn take_html_sheet_actions() -> Vec<HtmlSheetAction> {
    HTML_SHEET_ACTIONS
        .get()
        .map(|slot| {
            slot.lock()
                .unwrap_or_else(|error| error.into_inner())
                .drain(..)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// Queues a bridge response to be delivered back into the open native WebView Sheet.
pub fn push_html_sheet_bridge_reply(reply: HtmlSheetBridgeReply) {
    if reply.request_id.trim().is_empty()
        || reply.response_json.len() > MAX_HTML_SHEET_PAYLOAD_BYTES
    {
        return;
    }
    let queue = HTML_SHEET_REPLIES.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
    if guard.len() >= 64 {
        guard.pop_front();
    }
    guard.push_back(reply);
}

/// Drains pending bridge replies as a JSON array, or returns `None` when empty.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "polled by the iOS and Android shells")
)]
pub fn take_html_sheet_bridge_replies_json() -> Option<String> {
    let replies = HTML_SHEET_REPLIES
        .get()
        .map(|slot| {
            slot.lock()
                .unwrap_or_else(|error| error.into_inner())
                .drain(..)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if replies.is_empty() {
        return None;
    }
    serde_json::to_string(&replies).ok()
}

/// Records a launcher shortcut asking for a new session.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts own the shortcuts")
)]
pub fn request_new_session() {
    NEW_SESSION_REQUESTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Takes the shortcut's request, if one is waiting.
pub fn take_new_session_request() -> bool {
    NEW_SESSION_REQUESTED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Records that the platform's default network changed (e.g. Wi-Fi <-> cellular,
/// VPN toggle, or validated internet recovery).
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts observe network changes")
)]
pub fn note_network_changed() {
    NETWORK_CHANGED.store(true, std::sync::atomic::Ordering::Release);
}

/// Takes a pending network-change notice, if the host reported one.
pub fn take_network_changed() -> bool {
    NETWORK_CHANGED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Records files a system share or capture flow staged for Vibex.
///
/// Expects a JSON array of objects with `path`, optional `label`, and optional
/// `mime_type` (or `mimeType`). Entries with empty paths or parent-directory
/// traversal components (`..`) are dropped, and each batch is capped at
/// [`MAX_SHARED_ATTACHMENTS`].
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts receive system shares")
)]
pub fn share_attachments_json(json: &str) {
    let Ok(raw) = serde_json::from_str::<Vec<SharedAttachment>>(json) else {
        return;
    };
    let mut accepted = Vec::new();
    for item in raw {
        if accepted.len() >= MAX_SHARED_ATTACHMENTS {
            break;
        }
        let path = item.path.trim();
        if path.is_empty() {
            continue;
        }
        let parsed = std::path::Path::new(path);
        if parsed
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        let label = item.label.trim();
        let label = if label.is_empty() {
            parsed
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment")
                .to_owned()
        } else {
            label.to_owned()
        };
        let mime_type = item.mime_type.trim();
        let mime_type = if mime_type.is_empty() {
            infer_mime_from_path(path).to_owned()
        } else {
            mime_type.to_owned()
        };
        accepted.push(SharedAttachment {
            path: path.to_owned(),
            label,
            mime_type,
        });
    }
    if accepted.is_empty() {
        return;
    }
    let slot = SHARED_ATTACHMENTS.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    let remaining = MAX_SHARED_ATTACHMENTS.saturating_sub(guard.len());
    guard.extend(accepted.into_iter().take(remaining));
}

fn infer_mime_from_path(path: &str) -> &'static str {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("heic" | "heif") => "image/heic",
        Some("pdf") => "application/pdf",
        Some("txt" | "log") => "text/plain",
        Some("md" | "markdown") => "text/markdown",
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

/// Takes any staged shared attachments waiting for the session composer.
pub fn take_shared_attachments() -> Vec<SharedAttachment> {
    SHARED_ATTACHMENTS
        .get()
        .map(|slot| {
            let mut items = slot.lock().unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut *items)
        })
        .unwrap_or_default()
}

/// Takes the shared text, if one is waiting.
pub fn take_shared_text() -> Option<String> {
    SHARED_TEXT.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    })
}

/// The platform's name for this phone, if the host reported one.
pub fn device_name() -> Option<String> {
    DEVICE_NAME.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    })
}

/// Something the app asks the platform host to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "an embedding host may still poll this queue; the standalone app scans and discovers in Rust"
)]
pub enum HostRequest {
    /// Open the camera and scan a pairing link.
    Scan,
    /// Start looking for runtimes on the local network.
    DiscoveryStart,
    /// Stop looking.
    DiscoveryStop,
    /// Open the camera for an attachment.
    Camera,
    /// Open this app's system settings page (a denied local-network grant).
    AppSettings,
    /// Begin listening with the platform speech recognizer (allowing local WAV fallback for desktop STT).
    VoiceStart,
    /// Finish listening and deliver the final transcript.
    VoiceStop,
    /// Abort listening and discard partial results.
    VoiceCancel,
    /// Begin listening with the platform speech recognizer only (no WAV fallback).
    VoiceStartSystemOnly,
    /// Open Android Live Updates / Fluid Cloud promotion settings.
    LiveUpdatesSettings,
    /// Open Android battery-optimization / background keepalive settings.
    BackgroundKeepaliveSettings,
    /// Request Android 13+ runtime POST_NOTIFICATIONS permission (or fall back to settings).
    RequestNotificationPermission,
}

impl HostRequest {
    /// The number the platform entry points hand out.
    fn code(self) -> i32 {
        match self {
            HostRequest::Scan => 1,
            HostRequest::DiscoveryStart => 2,
            HostRequest::DiscoveryStop => 3,
            HostRequest::Camera => 4,
            HostRequest::AppSettings => 5,
            HostRequest::VoiceStart => 6,
            HostRequest::VoiceStop => 7,
            HostRequest::VoiceCancel => 8,
            HostRequest::VoiceStartSystemOnly => 9,
            HostRequest::LiveUpdatesSettings => 10,
            HostRequest::BackgroundKeepaliveSettings => 11,
            HostRequest::RequestNotificationPermission => 12,
        }
    }
}

/// Records whether the host can run system speech recognition.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_voice_available(available: bool) {
    VOICE_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
    VOICE_MICROPHONE_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
}

/// Records whether the host has a usable system speech recognizer and/or a microphone
/// capable of recording audio for desktop STT transcription.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "the phone hosts set this")
)]
pub fn set_voice_capabilities(system_speech_available: bool, microphone_available: bool) {
    VOICE_AVAILABLE.store(
        system_speech_available,
        std::sync::atomic::Ordering::Relaxed,
    );
    VOICE_MICROPHONE_AVAILABLE.store(microphone_available, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the host has a usable on-device system speech recognizer.
pub fn voice_available() -> bool {
    VOICE_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the host has a microphone capable of recording local audio for desktop STT.
pub fn voice_microphone_available() -> bool {
    VOICE_MICROPHONE_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

fn push_voice_event_into(queue: &mut VecDeque<VoiceEvent>, event: VoiceEvent) {
    // Coalesce consecutive high-frequency Recording ticks: only the latest
    // elapsed duration and audio level matter once the UI resumes.
    if matches!(event, VoiceEvent::Recording { .. })
        && let Some(back @ VoiceEvent::Recording { .. }) = queue.back_mut()
    {
        *back = event;
        return;
    }
    // Coalesce consecutive non-empty Partial updates without clobbering a
    // non-empty partial with an empty string (which the session handler ignores).
    if let VoiceEvent::Partial(ref text) = event
        && !text.is_empty()
        && let Some(back @ VoiceEvent::Partial(_)) = queue.back_mut()
    {
        *back = event;
        return;
    }
    while queue.len() >= MAX_VOICE_EVENTS {
        if let Some(pos) = queue.iter().position(|existing| {
            matches!(
                existing,
                VoiceEvent::Recording { .. } | VoiceEvent::Partial(_)
            )
        }) {
            queue.remove(pos);
        } else {
            queue.pop_front();
        }
    }
    queue.push_back(event);
}

fn push_voice_event(event: VoiceEvent) {
    let queue = VOICE_EVENTS.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
    push_voice_event_into(&mut guard, event);
}

fn has_parent_dir_traversal(path: &str) -> bool {
    std::path::Path::new(path)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        || path.split(['/', '\\']).any(|seg| seg == "..")
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_partial(text: &str) {
    push_voice_event(VoiceEvent::Partial(text.trim().to_owned()));
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_final(text: &str) {
    push_voice_event(VoiceEvent::Final(text.trim().to_owned()));
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_error(reason: &str) {
    let trimmed = reason.trim();
    if !trimmed.is_empty() {
        push_voice_event(VoiceEvent::Error(trimmed.to_owned()));
    }
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_ended() {
    push_voice_event(VoiceEvent::Ended);
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_fallback_recording() {
    push_voice_event(VoiceEvent::FallbackRecording);
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_recording(elapsed_ms: u64, level: u8) {
    push_voice_event(VoiceEvent::Recording {
        elapsed_ms,
        level: level.min(100),
    });
}

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform hosts")
)]
pub fn push_voice_audio_clip(path: &str, label: &str, mime_type: &str) {
    let trimmed_path = path.trim();
    if trimmed_path.is_empty() || has_parent_dir_traversal(trimmed_path) {
        push_voice_event(VoiceEvent::Ended);
        return;
    }
    let resolved_label = if label.trim().is_empty() {
        std::path::Path::new(trimmed_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("voice.m4a")
            .to_owned()
    } else {
        label.trim().to_owned()
    };
    let resolved_mime = if mime_type.trim().is_empty() {
        infer_mime_from_path(trimmed_path).to_owned()
    } else {
        mime_type.trim().to_owned()
    };
    push_voice_event(VoiceEvent::AudioClip(SharedAttachment {
        path: trimmed_path.to_owned(),
        label: resolved_label,
        mime_type: resolved_mime,
    }));
}

/// Drains all queued voice recognition events in order.
pub fn take_voice_events() -> Vec<VoiceEvent> {
    VOICE_EVENTS
        .get()
        .map(|slot| {
            slot.lock()
                .unwrap_or_else(|error| error.into_inner())
                .drain(..)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// Asks the host to start voice input, optionally allowing local WAV recording
/// fallback for desktop STT transcription when system recognition is unavailable.
pub fn request_voice_start(allow_audio_fallback: bool) -> bool {
    let can_start = voice_available() || (allow_audio_fallback && voice_microphone_available());
    if !can_start {
        return false;
    }
    push_request(if allow_audio_fallback {
        HostRequest::VoiceStart
    } else {
        HostRequest::VoiceStartSystemOnly
    });
    true
}

/// Asks the host to stop listening and deliver final recognition text.
pub fn request_voice_stop() {
    push_request(HostRequest::VoiceStop);
}

/// Asks the host to cancel speech recognition and discard audio.
pub fn request_voice_cancel() {
    push_request(HostRequest::VoiceCancel);
}

/// Queues a prompt submitted from the Android floating capsule quick-ask overlay.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "called by the Android capsule overlay")
)]
pub fn push_capsule_quick_ask(text: &str, new_session: bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let queue = CAPSULE_QUICK_ASKS.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
    while guard.len() >= MAX_CAPSULE_QUICK_ASKS {
        guard.pop_front();
    }
    guard.push_back(CapsuleQuickAsk {
        text: trimmed.to_owned(),
        new_session,
    });
}

/// Drains queued prompts submitted from the floating quick-ask overlay.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
pub fn take_capsule_quick_asks() -> Vec<CapsuleQuickAsk> {
    CAPSULE_QUICK_ASKS
        .get()
        .map(|slot| {
            slot.lock()
                .unwrap_or_else(|error| error.into_inner())
                .drain(..)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// Signals that the user triggered voice input from the Android floating capsule.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "called by the Android capsule overlay")
)]
pub fn request_capsule_voice() {
    CAPSULE_VOICE_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
}

/// Returns true once if the floating capsule requested immediate voice input.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
pub fn take_capsule_voice_request() -> bool {
    CAPSULE_VOICE_REQUESTED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Signals that the user requested opening the target session from the Android
/// floating capsule (via long-press, urgent tap, or the Progress action).
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "called by the Android capsule overlay")
)]
pub fn request_capsule_open_session(session_id: Option<&str>) {
    let normalized = session_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    *CAPSULE_OPEN_SESSION_REQUEST
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(normalized);
}

/// Returns the pending session-open request from the floating capsule, if any.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
pub fn take_capsule_open_session_request() -> Option<Option<String>> {
    CAPSULE_OPEN_SESSION_REQUEST.get().and_then(|slot| {
        slot.lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    })
}

/// Maximum queued host requests retained if no embedding shell drains them.
pub const MAX_HOST_REQUESTS: usize = 64;

/// Requests the host has not taken yet. The shells poll them: a request is a
/// button press, not a stream, so polling on their existing timer is enough
/// and needs no callback object across JNI.
static REQUESTS: OnceLock<Mutex<VecDeque<HostRequest>>> = OnceLock::new();

fn requests() -> &'static Mutex<VecDeque<HostRequest>> {
    REQUESTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn push_request(req: HostRequest) {
    let mut guard = requests().lock().unwrap_or_else(|error| error.into_inner());
    while guard.len() >= MAX_HOST_REQUESTS {
        guard.pop_front();
    }
    guard.push_back(req);
}

/// Asks the shell for the camera.
#[allow(
    dead_code,
    reason = "an embedding host may still poll this queue; the standalone app scans in Rust"
)]
pub fn request_scan() {
    push_request(HostRequest::Scan);
}

/// Asks the shell to open this app's system settings page.
#[allow(dead_code, reason = "an embedding host may still poll this queue")]
pub fn request_app_settings() {
    push_request(HostRequest::AppSettings);
}

/// Asks the Android host to open Live Updates / Fluid Cloud promotion settings.
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "only Android exposes promoted live update settings"
    )
)]
pub fn request_live_updates_settings() {
    push_request(HostRequest::LiveUpdatesSettings);
}

/// Asks the Android host to request unrestricted background execution or open
/// OEM power-management settings so Live Updates are not frozen in background.
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "only Android exposes battery optimization keepalive settings"
    )
)]
pub fn request_background_keepalive_settings() {
    push_request(HostRequest::BackgroundKeepaliveSettings);
}

/// Asks the Android host to prompt for runtime `POST_NOTIFICATIONS` permission
/// in place (or fall back to system app notification settings when blocked).
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "only Android exposes the runtime notification permission host request"
    )
)]
pub fn request_notification_permission_prompt() {
    push_request(HostRequest::RequestNotificationPermission);
}

/// Asks the shell to start or stop local-network discovery.
#[allow(
    dead_code,
    reason = "an embedding host may still poll this queue; the standalone app discovers in Rust"
)]
pub fn request_discovery(start: bool) {
    push_request(if start {
        HostRequest::DiscoveryStart
    } else {
        HostRequest::DiscoveryStop
    });
}

/// The next request, if any.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform entry points only")
)]
pub fn take_request() -> Option<HostRequest> {
    requests()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .pop_front()
}

/// The next request as the platform entry points' number (0: none).
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform entry points only")
)]
pub fn take_request_code() -> i32 {
    take_request().map_or(0, HostRequest::code)
}

/// Starts the host-event reader for `service`.
///
/// Called once from the root component. A second call is a no-op: the phone
/// runs one surface, and a second reader would split the events.
pub fn start(service: PairingService) {
    let (sender, mut receiver) = unbounded();
    let slot = SENDER.get_or_init(|| Mutex::new(None));
    let mut slot = slot.lock().unwrap_or_else(|error| error.into_inner());
    if slot.is_some() {
        return;
    }
    *slot = Some(sender);
    drop(slot);
    spawn(async move {
        while let Some(event) = receiver.next().await {
            service.apply_host_event(event);
        }
    });
}

/// Sends an event to the running app; false when it has not started.
pub fn send(event: HostEvent) -> bool {
    let Some(slot) = SENDER.get() else {
        return false;
    };
    let sender = slot
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    sender.is_some_and(|sender| sender.unbounded_send(event).is_ok())
}

/// A discovery message in the host's JSON contract.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum DiscoveryMessage {
    Candidate {
        #[serde(default)]
        key: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        service_instance: String,
        #[serde(default)]
        host: String,
        /// Every IPv4 address the record resolved to, most reachable first.
        /// Older hosts report one address in `host` instead.
        #[serde(default)]
        hosts: Vec<String>,
        #[serde(default)]
        port: u16,
        #[serde(default)]
        txt: std::collections::BTreeMap<String, String>,
    },
    Removed {
        #[serde(default)]
        key: String,
    },
    PermissionDenied,
    Failed {
        message: String,
    },
}

/// Parses a discovery message from the host.
///
/// A message that does not parse becomes a failure rather than being dropped:
/// a bridge sending the wrong shape should be visible on the page.
pub fn parse_discovery(value: &str) -> HostEvent {
    match serde_json::from_str::<DiscoveryMessage>(value) {
        Ok(DiscoveryMessage::Candidate {
            key,
            name,
            service_instance,
            host,
            hosts,
            port,
            txt,
        }) => {
            let key = if key.is_empty() {
                service_instance.clone()
            } else {
                key
            };
            let name = if name.is_empty() {
                txt.get("display_name")
                    .cloned()
                    .unwrap_or_else(|| service_instance.clone())
            } else {
                name
            };
            let zero_config = txt.get("mode").map(String::as_str) == Some("zero_config")
                && txt.get("version").map(String::as_str) == Some("1")
                && txt.get("pairing").map(String::as_str) == Some("available")
                && txt.get("protocol_min").map(String::as_str) == Some("2")
                && txt.get("protocol_max").map(String::as_str) == Some("2");
            let mut reported = hosts;
            reported.retain(|address| !address.trim().is_empty());
            if reported.is_empty() && !host.trim().is_empty() {
                reported.push(host);
            }
            let origins = if zero_config && port != 0 {
                crate::discovery::origins_from_hosts(reported, port)
            } else {
                Vec::new()
            };
            let server_id = zero_config.then(|| txt.get("server_id").cloned()).flatten();
            let server_key = zero_config
                .then(|| txt.get("server_identity_public_key").cloned())
                .flatten();
            HostEvent::DiscoveryCandidate {
                key,
                name,
                origins,
                server_id,
                server_key,
            }
        }
        Ok(DiscoveryMessage::Removed { key }) => HostEvent::DiscoveryRemoved { key },
        Ok(DiscoveryMessage::PermissionDenied) => HostEvent::DiscoveryPermissionDenied,
        Ok(DiscoveryMessage::Failed { message }) => HostEvent::DiscoveryFailed(message),
        Err(error) => HostEvent::DiscoveryFailed(format!(
            "the discovery bridge sent an invalid message: {error}"
        )),
    }
}

/// Parses a discovery message and sends it to the running app.
///
/// Only the platform modules call this; on the host target it has no caller.
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    allow(dead_code, reason = "called by the platform entry points only")
)]
pub fn send_discovery_json(value: &str) -> bool {
    send(parse_discovery(value))
}

#[cfg(test)]
fn host_queue_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_candidate_carries_its_key_and_name() {
        assert_eq!(
            parse_discovery(r#"{"kind":"candidate","key":"desktop-1","name":"Studio"}"#),
            HostEvent::DiscoveryCandidate {
                key: "desktop-1".to_owned(),
                name: "Studio".to_owned(),
                origins: Vec::new(),
                server_id: None,
                server_key: None,
            }
        );
    }

    #[test]
    fn a_candidate_offers_every_reported_address() {
        let json = r#"{"kind":"candidate","key":"desktop-1","port":1429,
            "hosts":["172.17.0.1","192.168.0.105"],
            "txt":{"mode":"zero_config","version":"1","pairing":"available",
            "protocol_min":"2","protocol_max":"2","server_id":"desktop-1",
            "server_identity_public_key":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}"#;
        let HostEvent::DiscoveryCandidate { origins, .. } = parse_discovery(json) else {
            panic!("a candidate");
        };
        assert_eq!(
            origins.first().map(String::as_str),
            Some("http://192.168.0.105:1429"),
            "the LAN address is offered before a container bridge"
        );
        assert!(origins.contains(&"http://172.17.0.1:1429".to_owned()));
    }

    #[test]
    fn a_removed_runtime_is_reported() {
        assert_eq!(
            parse_discovery(r#"{"kind":"removed","key":"desktop-1"}"#),
            HostEvent::DiscoveryRemoved {
                key: "desktop-1".to_owned()
            }
        );
    }

    #[test]
    fn a_platform_device_name_is_kept_when_usable() {
        set_device_name("  Pixel 8  ");
        assert_eq!(device_name().as_deref(), Some("Pixel 8"));
        set_device_name("   ");
        // A blank name does not erase the one already reported.
        assert_eq!(device_name().as_deref(), Some("Pixel 8"));
    }

    #[test]
    fn host_requests_are_taken_once_in_order() {
        let _guard = host_queue_test_lock();
        while take_request_code() != 0 {}
        request_scan();
        request_discovery(true);
        request_discovery(false);
        assert_eq!(take_request_code(), 1);
        assert_eq!(take_request_code(), 2);
        assert_eq!(take_request_code(), 3);
        assert_eq!(take_request_code(), 0);
    }

    #[test]
    fn an_unknown_message_is_a_failure() {
        match parse_discovery("not json") {
            HostEvent::DiscoveryFailed(message) => assert!(message.contains("invalid message")),
            other => panic!("expected a failure, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod shared_text_tests {
    use super::*;

    #[test]
    fn a_shortcut_request_is_taken_once() {
        request_new_session();
        assert!(take_new_session_request());
        assert!(!take_new_session_request());
    }

    #[test]
    fn shared_text_is_trimmed_and_taken_once() {
        share_text("  hello  ");
        assert_eq!(take_shared_text().as_deref(), Some("hello"));
        assert_eq!(take_shared_text(), None);
    }

    #[test]
    fn shared_attachments_filter_traversal_and_infer_metadata() {
        let _ = take_shared_attachments();
        share_attachments_json(
            r#"[
                {"path":"/cache/shared/shot.png","label":"","mimeType":""},
                {"path":"/cache/../etc/passwd","label":"bad","mimeType":"text/plain"},
                {"path":"   ","label":"empty"},
                {"path":"/cache/shared/report.pdf","label":"Q4.pdf","mime_type":"application/pdf"}
            ]"#,
        );
        let items = take_shared_attachments();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "shot.png");
        assert_eq!(items[0].mime_type, "image/png");
        assert_eq!(items[1].label, "Q4.pdf");
        assert_eq!(items[1].mime_type, "application/pdf");
        assert!(take_shared_attachments().is_empty());
    }

    #[test]
    fn voice_events_and_requests_preserve_order() {
        let _guard = host_queue_test_lock();
        let _ = take_voice_events();
        set_voice_capabilities(true, true);
        assert!(voice_available());
        assert!(voice_microphone_available());
        while take_request_code() != 0 {}
        assert!(request_voice_start(true));
        request_voice_stop();
        request_voice_cancel();
        assert!(request_voice_start(false));
        assert_eq!(take_request_code(), 6);
        assert_eq!(take_request_code(), 7);
        assert_eq!(take_request_code(), 8);
        assert_eq!(take_request_code(), 9);

        // Without system recognition, only fallback-allowed start succeeds when a mic exists.
        set_voice_capabilities(false, true);
        assert!(!voice_available());
        assert!(voice_microphone_available());
        assert!(!request_voice_start(false));
        assert!(request_voice_start(true));
        assert_eq!(take_request_code(), 6);

        push_voice_fallback_recording();
        push_voice_partial("hello");
        push_voice_final("hello world");
        push_voice_ended();
        assert_eq!(
            take_voice_events(),
            vec![
                VoiceEvent::FallbackRecording,
                VoiceEvent::Partial("hello".to_owned()),
                VoiceEvent::Final("hello world".to_owned()),
                VoiceEvent::Ended,
            ]
        );
        assert!(take_voice_events().is_empty());
    }

    #[test]
    fn host_queues_stay_bounded_under_flood() {
        let _guard = host_queue_test_lock();

        // 1. VOICE_EVENTS stays strictly bounded (coalescing high-frequency ticks and capping total).
        let _ = take_voice_events();
        for i in 0..600_u64 {
            push_voice_recording(i * 16, (i % 100) as u8);
        }
        let coalesced = take_voice_events();
        assert_eq!(
            coalesced,
            vec![VoiceEvent::Recording {
                elapsed_ms: 599 * 16,
                level: 99,
            }]
        );

        // Flooding mixed/terminal events strictly respects MAX_VOICE_EVENTS.
        push_voice_final("keep-terminal");
        for i in 0..(MAX_VOICE_EVENTS * 2) {
            push_voice_recording(i as u64, 50);
            push_voice_partial(&format!("token-{i}"));
        }
        let mixed = take_voice_events();
        assert!(
            mixed.len() <= MAX_VOICE_EVENTS,
            "mixed voice queue exceeded cap: {}",
            mixed.len()
        );
        assert!(
            mixed.contains(&VoiceEvent::Final("keep-terminal".to_owned())),
            "terminal voice event should survive non-terminal flood"
        );

        for i in 0..(MAX_VOICE_EVENTS + 40) {
            push_voice_final(&format!("final-{i}"));
        }
        let finals = take_voice_events();
        assert_eq!(finals.len(), MAX_VOICE_EVENTS);
        assert_eq!(
            finals.first(),
            Some(&VoiceEvent::Final("final-40".to_owned()))
        );
        assert_eq!(
            finals.last(),
            Some(&VoiceEvent::Final(format!(
                "final-{}",
                MAX_VOICE_EVENTS + 39
            )))
        );

        // 2. REQUESTS stays strictly bounded at MAX_HOST_REQUESTS and drops oldest first.
        while take_request().is_some() {}
        for _ in 0..MAX_HOST_REQUESTS {
            request_scan();
        }
        for _ in 0..10 {
            request_app_settings();
        }
        let mut drained_requests = Vec::new();
        while let Some(req) = take_request() {
            drained_requests.push(req);
        }
        assert_eq!(drained_requests.len(), MAX_HOST_REQUESTS);
        assert_eq!(
            drained_requests
                .iter()
                .filter(|r| **r == HostRequest::AppSettings)
                .count(),
            10
        );
        assert_eq!(drained_requests.last(), Some(&HostRequest::AppSettings));

        // 3. CAPSULE_QUICK_ASKS stays strictly bounded at MAX_CAPSULE_QUICK_ASKS.
        #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
        {
            let _ = take_capsule_quick_asks();
            for i in 0..(MAX_CAPSULE_QUICK_ASKS + 20) {
                push_capsule_quick_ask(&format!("prompt-{i}"), i % 2 == 0);
            }
            let asks = take_capsule_quick_asks();
            assert_eq!(asks.len(), MAX_CAPSULE_QUICK_ASKS);
            assert_eq!(asks.first().map(|a| a.text.as_str()), Some("prompt-20"));
            assert_eq!(
                asks.last().map(|a| a.text.as_str()),
                Some(format!("prompt-{}", MAX_CAPSULE_QUICK_ASKS + 19).as_str())
            );
        }
    }

    #[test]
    fn push_voice_audio_clip_allows_double_dot_filename_and_rejects_parent_traversal() {
        let _guard = host_queue_test_lock();
        let _ = take_voice_events();

        // Double-dot in a normal filename must be accepted as an AudioClip.
        push_voice_audio_clip("/data/cache/voice..m4a", "", "");
        push_voice_audio_clip("/data/cache/recording..1.m4a", "clip..1", "audio/mp4");
        // Parent directory traversal (POSIX and backslash forms) must be rejected as Ended.
        push_voice_audio_clip("/data/cache/../secret.m4a", "", "");
        push_voice_audio_clip("../escape.m4a", "", "");
        push_voice_audio_clip(r"C:\cache\..\secret.m4a", "", "");
        push_voice_audio_clip("   ", "", "");

        assert_eq!(
            take_voice_events(),
            vec![
                VoiceEvent::AudioClip(SharedAttachment {
                    path: "/data/cache/voice..m4a".to_owned(),
                    label: "voice..m4a".to_owned(),
                    mime_type: "audio/mp4".to_owned(),
                }),
                VoiceEvent::AudioClip(SharedAttachment {
                    path: "/data/cache/recording..1.m4a".to_owned(),
                    label: "clip..1".to_owned(),
                    mime_type: "audio/mp4".to_owned(),
                }),
                VoiceEvent::Ended,
                VoiceEvent::Ended,
                VoiceEvent::Ended,
                VoiceEvent::Ended,
            ]
        );
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[test]
    fn capsule_quick_ask_and_voice_request_preserve_order() {
        let _guard = host_queue_test_lock();
        let _ = take_capsule_quick_asks();
        let _ = take_capsule_voice_request();

        push_capsule_quick_ask("   ", false);
        push_capsule_quick_ask(" summarize this ", false);
        push_capsule_quick_ask("new topic", true);
        assert_eq!(
            take_capsule_quick_asks(),
            vec![
                CapsuleQuickAsk {
                    text: "summarize this".to_owned(),
                    new_session: false,
                },
                CapsuleQuickAsk {
                    text: "new topic".to_owned(),
                    new_session: true,
                },
            ]
        );
        assert!(take_capsule_quick_asks().is_empty());

        assert!(!take_capsule_voice_request());
        request_capsule_voice();
        assert!(take_capsule_voice_request());
        assert!(!take_capsule_voice_request());
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[test]
    fn capsule_open_session_request_normalizes_and_drains_once() {
        let _ = take_capsule_open_session_request();
        assert_eq!(take_capsule_open_session_request(), None);

        request_capsule_open_session(Some("  sess_123  "));
        assert_eq!(
            take_capsule_open_session_request(),
            Some(Some("sess_123".to_owned()))
        );
        assert_eq!(take_capsule_open_session_request(), None);

        request_capsule_open_session(Some("   "));
        assert_eq!(take_capsule_open_session_request(), Some(None));
        assert_eq!(take_capsule_open_session_request(), None);

        request_capsule_open_session(None);
        assert_eq!(take_capsule_open_session_request(), Some(None));
        assert_eq!(take_capsule_open_session_request(), None);
    }
}

#[cfg(test)]
mod connection_service_tests {
    use vibex_mobile_ui::copy::{self, Language, LanguagePreference};

    use super::*;

    #[test]
    fn connection_service_copy_covers_every_shipped_language() {
        let languages = [
            Language::English,
            Language::SimplifiedChinese,
            Language::TraditionalChinese,
            Language::Japanese,
            Language::Korean,
            Language::German,
            Language::French,
            Language::Spanish,
            Language::BrazilianPortuguese,
            Language::Russian,
        ];
        for language in languages {
            let copy = ConnectionServiceCopy::for_language(language);
            assert!(!copy.content_text.is_empty());
            assert!(!copy.channel_name.is_empty());
            assert!(!copy.channel_description.is_empty());
        }
        assert_eq!(
            ConnectionServiceCopy::for_language(Language::English).content_text,
            "Connected to your desktop"
        );
        assert_eq!(
            ConnectionServiceCopy::for_language(Language::SimplifiedChinese).content_text,
            "已连接桌面端"
        );
        assert_eq!(
            ConnectionServiceCopy::for_language(Language::TraditionalChinese).content_text,
            "已連線桌面版"
        );
    }

    #[test]
    fn connection_service_refreshes_copy_on_start_and_language_change() {
        let previous = copy::preference();

        set_connection_service(false);
        let _ = take_connection_service();

        // Changing language while disconnected updates cached copy without
        // starting the foreground service.
        copy::set_preference(LanguagePreference::SimplifiedChinese);
        sync_connection_service_language();
        assert_eq!(connection_service_copy().content_text, "已连接桌面端");
        assert_eq!(take_connection_service(), -1);

        // Starting the service picks up the active language.
        set_connection_service(true);
        assert_eq!(take_connection_service(), 1);
        assert_eq!(connection_service_copy().content_text, "已连接桌面端");

        // Changing language while connected triggers a banner refresh.
        copy::set_preference(LanguagePreference::Japanese);
        sync_connection_service_language();
        assert_eq!(
            connection_service_copy().content_text,
            "デスクトップに接続中"
        );
        assert_eq!(take_connection_service(), 1);

        // Re-syncing the same language is a no-op.
        sync_connection_service_language();
        assert_eq!(take_connection_service(), -1);
        assert!(is_connection_service_active());

        // Ensuring the service re-emits a start request while desired.
        ensure_connection_service();
        assert_eq!(take_connection_service(), 1);

        // Stopping clears active state so subsequent language changes or ensure calls stay idle.
        set_connection_service(false);
        assert!(!is_connection_service_active());
        assert_eq!(take_connection_service(), 0);
        ensure_connection_service();
        assert_eq!(take_connection_service(), -1);
        copy::set_preference(LanguagePreference::English);
        sync_connection_service_language();
        assert_eq!(
            connection_service_copy().content_text,
            "Connected to your desktop"
        );
        assert_eq!(take_connection_service(), -1);

        copy::set_preference(previous);
    }

    #[test]
    fn connection_wake_flag_is_consumed_once() {
        let _ = take_connection_wake();
        assert!(!take_connection_wake());
        note_connection_wake();
        assert!(take_connection_wake());
        assert!(!take_connection_wake());
    }
}

#[cfg(test)]
mod html_sheet_hardening_tests {
    use super::*;

    fn poison_mutex<T>(mutex: &Mutex<T>) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = mutex.lock().unwrap_or_else(|error| error.into_inner());
            panic!("intentional mutex poison for recovery test");
        }));
        assert!(mutex.is_poisoned());
    }

    #[test]
    fn html_sheet_queues_recover_from_poisoned_mutexes() {
        let _guard = host_queue_test_lock();
        let _ = take_html_sheet_json();
        let _ = take_html_sheet_actions();
        let _ = take_html_sheet_bridge_replies_json();

        let sheet_slot = HTML_SHEET_JSON.get_or_init(|| Mutex::new(None));
        let actions_slot = HTML_SHEET_ACTIONS.get_or_init(|| Mutex::new(VecDeque::new()));
        let replies_slot = HTML_SHEET_REPLIES.get_or_init(|| Mutex::new(VecDeque::new()));
        poison_mutex(sheet_slot);
        poison_mutex(actions_slot);
        poison_mutex(replies_slot);

        request_html_sheet(HtmlSheetRequest {
            surface_id: "surf_poison".to_owned(),
            revision: 3,
            title: "Preview".to_owned(),
            origin_label: "local".to_owned(),
            html: "<p>ok</p>".to_owned(),
        });
        let sheet_json = take_html_sheet_json().expect("must recover HTML_SHEET_JSON after poison");
        assert!(sheet_json.contains("surf_poison"));
        assert_eq!(take_html_sheet_json(), None);

        push_html_sheet_action("surf_poison", 3, "submit", r#"{"accepted":true}"#);
        let actions = take_html_sheet_actions();
        assert_eq!(
            actions,
            vec![HtmlSheetAction {
                surface_id: "surf_poison".to_owned(),
                revision: 3,
                action_id: "submit".to_owned(),
                values_json: r#"{"accepted":true}"#.to_owned(),
            }]
        );
        assert!(take_html_sheet_actions().is_empty());

        push_html_sheet_bridge_reply(HtmlSheetBridgeReply {
            surface_id: "surf_poison".to_owned(),
            request_id: "req_1".to_owned(),
            response_json: r#"{"ok":true}"#.to_owned(),
            open_url: None,
        });
        let replies_json = take_html_sheet_bridge_replies_json()
            .expect("must recover HTML_SHEET_REPLIES after poison");
        assert!(replies_json.contains("req_1"));
        assert_eq!(take_html_sheet_bridge_replies_json(), None);
    }

    #[test]
    fn html_sheet_action_and_reply_reject_payloads_exceeding_4_mib() {
        let _guard = host_queue_test_lock();
        let _ = take_html_sheet_actions();
        let _ = take_html_sheet_bridge_replies_json();

        assert_eq!(MAX_HTML_SHEET_PAYLOAD_BYTES, 4 * 1024 * 1024);

        let oversized = "x".repeat(MAX_HTML_SHEET_PAYLOAD_BYTES + 1);
        push_html_sheet_action("surf_guard", 1, "flood", &oversized);
        assert!(
            take_html_sheet_actions().is_empty(),
            "action payload exceeding 4 MiB must be dropped"
        );

        let exact = "y".repeat(MAX_HTML_SHEET_PAYLOAD_BYTES);
        push_html_sheet_action("surf_guard", 1, "boundary", &exact);
        let accepted = take_html_sheet_actions();
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].action_id, "boundary");
        assert_eq!(accepted[0].values_json.len(), MAX_HTML_SHEET_PAYLOAD_BYTES);

        push_html_sheet_bridge_reply(HtmlSheetBridgeReply {
            surface_id: "surf_guard".to_owned(),
            request_id: "req_oversized".to_owned(),
            response_json: oversized,
            open_url: None,
        });
        assert_eq!(
            take_html_sheet_bridge_replies_json(),
            None,
            "bridge reply payload exceeding 4 MiB must be dropped"
        );

        push_html_sheet_bridge_reply(HtmlSheetBridgeReply {
            surface_id: "surf_guard".to_owned(),
            request_id: "req_ok".to_owned(),
            response_json: exact,
            open_url: None,
        });
        assert!(take_html_sheet_bridge_replies_json().is_some());
    }
}
