//! Domain models for Android virtual-screen phone control.
//!
//! Sensitive payloads (screenshots, accessibility text, typed strings) are kept
//! out of `Debug` summaries where appropriate so logs and audit rows never leak
//! screen contents or user input.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Control ownership state machine on the Android virtual display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneControlState {
    #[default]
    Idle,
    AiActive,
    AiThinking,
    UserTakeover,
    UserStopped,
    #[serde(other)]
    Unknown,
}

impl PhoneControlState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::AiActive => "ai_active",
            Self::AiThinking => "ai_thinking",
            Self::UserTakeover => "user_takeover",
            Self::UserStopped => "user_stopped",
            Self::Unknown => "unknown",
        }
    }
}

/// Active privilege channel on the Android device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhonePrivilegeMode {
    #[default]
    None,
    WirelessAdb,
    Shizuku,
    Root,
    #[serde(other)]
    Unknown,
}

impl PhonePrivilegeMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::WirelessAdb => "wireless_adb",
            Self::Shizuku => "shizuku",
            Self::Root => "root",
            Self::Unknown => "unknown",
        }
    }
}

/// Summary of an online paired Android device eligible for phone control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneDeviceInfo {
    pub device_id: String,
    pub display_name: String,
    pub online: bool,
    pub vscreen_supported: bool,
    pub enabled_on_phone: bool,
    pub allowed_on_desktop: bool,
    pub ready: bool,
    #[serde(default)]
    pub privilege: PhonePrivilegeMode,
    #[serde(default)]
    pub control_state: PhoneControlState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_app_label: Option<String>,
}

/// Detailed live status returned by `device.phone.status`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneStatusSnapshot {
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub enabled_by_user: bool,
    #[serde(default)]
    pub privilege: PhonePrivilegeMode,
    #[serde(default)]
    pub overlay_granted: bool,
    #[serde(default)]
    pub a11y_enabled: bool,
    #[serde(default)]
    pub battery_unrestricted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_locked: Option<bool>,
    #[serde(default)]
    pub control_state: PhoneControlState,
    #[serde(default)]
    pub display_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_activity: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub rotation: u32,
    #[serde(default)]
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android_api_level: Option<u32>,
}

/// User-configured access level for an Android application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneAppAccessMode {
    #[default]
    Allowed,
    ReadOnly,
    Blocked,
    #[serde(other)]
    Unknown,
}

/// Launchable application entry on the Android device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneAppEntry {
    pub package_name: String,
    pub label: String,
    #[serde(default)]
    pub user_id: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_label: Option<String>,
    #[serde(default)]
    pub access_mode: PhoneAppAccessMode,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default, alias = "is_overridden")]
    pub policy_overridden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
}

/// Request parameters for `device.phone.list_apps`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneListAppsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default)]
    pub include_system: bool,
}

/// Request parameters for `device.phone.launch_app`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneLaunchAppRequest {
    pub package_name: String,
    #[serde(default)]
    pub user_id: i32,
    #[serde(default = "default_true")]
    pub mute_audio: bool,
    pub session_id: String,
}

fn default_true() -> bool {
    true
}

/// Result of `device.phone.launch_app`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneLaunchAppResult {
    pub display_id: i32,
    pub epoch: u64,
    pub foreground_package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_activity: Option<String>,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_locked: Option<bool>,
}

/// Request parameters for `device.phone.take_user_app`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneTakeUserAppRequest {
    #[serde(default = "default_true")]
    pub mute_audio: bool,
    pub session_id: String,
}

/// Result of `device.phone.take_user_app`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneTakeUserAppResult {
    pub display_id: i32,
    pub epoch: u64,
    pub foreground_package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_label: Option<String>,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub moved_existing_task: bool,
    #[serde(default)]
    pub fell_back_to_launch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_locked: Option<bool>,
}

/// Request parameters for `device.phone.present_to_user`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhonePresentToUserRequest {
    #[serde(default = "default_true")]
    pub restore_audio: bool,
    #[serde(default = "default_true")]
    pub park_display: bool,
}

impl Default for PhonePresentToUserRequest {
    fn default() -> Self {
        Self {
            restore_audio: true,
            park_display: true,
        }
    }
}

/// Result of `device.phone.present_to_user`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhonePresentToUserResult {
    pub ok: bool,
    #[serde(default)]
    pub moved_to_main: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    #[serde(default)]
    pub epoch: u64,
    #[serde(default)]
    pub parked: bool,
    #[serde(default)]
    pub control_state: PhoneControlState,
}

/// Bounds in upright logical pixels on the virtual display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PhoneRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PhoneRect {
    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }

    pub fn is_valid(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
}

/// Compact numbered accessibility UI node extracted from the virtual display.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneUiNode {
    pub id: u32,
    /// Where the node came from.
    ///
    /// `accessibility` is the tree the platform reported. `ocr` is a text box
    /// the on-device recognizer found in the frame, merged in because the tree
    /// was empty or sparse — a game, a canvas, a WebView that publishes
    /// nothing. The distinction is kept because a reader acting on a
    /// recognized word is trusting a guess about pixels, not a fact the
    /// platform stated, and the two must never be presented as the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_desc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    pub bounds: PhoneRect,
    #[serde(default)]
    pub clickable: bool,
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub scrollable: bool,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub focused: bool,
}

impl PhoneUiNode {
    /// Whether this node was recognized from pixels rather than reported by the
    /// platform's accessibility tree.
    pub fn is_from_ocr(&self) -> bool {
        self.source.as_deref() == Some("ocr")
    }
}

impl fmt::Debug for PhoneUiNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PhoneUiNode")
            .field("id", &self.id)
            .field("role", &self.role)
            .field("bounds", &self.bounds)
            .field("clickable", &self.clickable)
            .field("editable", &self.editable)
            .finish_non_exhaustive()
    }
}

/// Request parameters for `device.phone.observe`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneObserveRequest {
    #[serde(default = "default_true")]
    pub include_screenshot: bool,
    #[serde(default = "default_true")]
    pub include_a11y_tree: bool,
    #[serde(default = "default_max_width")]
    pub max_width: u32,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default = "default_wait_stable_ms")]
    pub wait_stable_ms: u32,
}

fn default_max_width() -> u32 {
    720
}

fn default_jpeg_quality() -> u8 {
    70
}

fn default_wait_stable_ms() -> u32 {
    350
}

impl Default for PhoneObserveRequest {
    fn default() -> Self {
        Self {
            include_screenshot: true,
            include_a11y_tree: true,
            max_width: default_max_width(),
            jpeg_quality: default_jpeg_quality(),
            wait_stable_ms: default_wait_stable_ms(),
        }
    }
}

/// Compressed screenshot frame returned alongside `device.phone.observe`.
#[derive(Clone, PartialEq, Eq)]
pub struct PhoneScreenshotFrame {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for PhoneScreenshotFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PhoneScreenshotFrame")
            .field("mime_type", &self.mime_type)
            .field("bytes_len", &self.bytes.len())
            .finish()
    }
}

/// Observation result combining metadata, accessibility tree, and optional frame.
#[derive(Debug, Clone)]
pub struct PhoneObserveResult {
    pub snapshot_id: String,
    pub epoch: u64,
    pub foreground_package: Option<String>,
    pub foreground_activity: Option<String>,
    pub width: u32,
    pub height: u32,
    pub rotation: u32,
    pub nodes: Vec<PhoneUiNode>,
    pub screenshot: Option<PhoneScreenshotFrame>,
    pub screen_on: Option<bool>,
    pub device_locked: Option<bool>,
}

/// Supported high-level actions in `phone_act` / `device.phone.act`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneActionKind {
    Tap,
    LongPress,
    Swipe,
    TypeText,
    Key,
    Scroll,
    Wait,
}

impl PhoneActionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tap => "tap",
            Self::LongPress => "long_press",
            Self::Swipe => "swipe",
            Self::TypeText => "type_text",
            Self::Key => "key",
            Self::Scroll => "scroll",
            Self::Wait => "wait",
        }
    }
}

/// Request parameters for `device.phone.act`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneActRequest {
    pub expected_epoch: u64,
    pub action: PhoneActionKind,
    #[serde(default)]
    pub params: Value,
    #[serde(default = "default_verify_after_ms")]
    pub verify_after_ms: u32,
}

fn default_verify_after_ms() -> u32 {
    250
}

impl fmt::Debug for PhoneActRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Deliberately omit `params` so typed text never enters logs.
        f.debug_struct("PhoneActRequest")
            .field("expected_epoch", &self.expected_epoch)
            .field("action", &self.action)
            .field("verify_after_ms", &self.verify_after_ms)
            .finish()
    }
}

/// Result of `device.phone.act`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneActResult {
    pub ok: bool,
    #[serde(default)]
    pub via: String,
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_activity: Option<String>,
    #[serde(default)]
    pub opened_elsewhere: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_elsewhere_package: Option<String>,
    #[serde(default)]
    pub strong_confirmed: bool,
}

/// Direction for seamless handoff between the virtual display and the user's main screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneHandoffDirection {
    ToUser,
    FromUser,
}

impl PhoneHandoffDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ToUser => "to_user",
            Self::FromUser => "from_user",
        }
    }
}

/// Request parameters for `device.phone.handoff`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneHandoffRequest {
    pub direction: PhoneHandoffDirection,
    #[serde(default)]
    pub reason: String,
    #[serde(default = "default_true")]
    pub move_to_main: bool,
}

/// Request parameters for `device.phone.stream_start`.
///
/// A live stream exists so the reader can watch the phone while the Agent
/// works. It is deliberately modest by default: a phone screen is legible at
/// 480px, and every frame the phone encodes is a frame it has to send.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneStreamStartRequest {
    /// Frames per second the device should aim for.
    #[serde(default = "default_stream_fps")]
    pub fps: u32,
    /// Longest edge of the encoded frame, in pixels.
    #[serde(default = "default_stream_max_width")]
    pub max_width: u32,
    /// JPEG quality, 30-95.
    #[serde(default = "default_stream_jpeg_quality")]
    pub jpeg_quality: u8,
    /// Skip a frame whose pixels are identical to the previous one. The phone
    /// screen is still most of the time, so this is what keeps a watched stream
    /// from spending bandwidth on a picture nobody needs twice.
    #[serde(default = "default_true")]
    pub skip_unchanged: bool,
}

fn default_stream_fps() -> u32 {
    5
}

fn default_stream_max_width() -> u32 {
    480
}

fn default_stream_jpeg_quality() -> u8 {
    55
}

/// Result of `device.phone.stream_start` / `device.phone.stream_stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneStreamResult {
    pub ok: bool,
    /// The device-side stream this result opened or closed, when one is live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_id: Option<String>,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub jpeg_quality: u8,
    #[serde(default)]
    pub skip_unchanged: bool,
    /// Set when the stream stopped because nothing was watching it any more.
    #[serde(default)]
    pub stopped: bool,
}

/// Result of `device.phone.ocr_status`.
///
/// Recognition is optional, so "not available" is an ordinary answer rather
/// than an error: `engine_linked` says whether this build carries a recognizer
/// at all, and `model_downloaded` whether one has a model to run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneOcrStatus {
    #[serde(default)]
    pub engine_linked: bool,
    #[serde(default)]
    pub model_downloaded: bool,
    /// A tree with fewer nodes than this is read from pixels instead.
    #[serde(default)]
    pub sparse_tree_threshold: u32,
}

impl PhoneOcrStatus {
    /// Whether recognition would actually run for an observation.
    pub fn active(&self) -> bool {
        self.engine_linked && self.model_downloaded
    }
}

/// One live frame as the desktop receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneLiveFrame {
    pub device_id: String,
    pub stream_id: String,
    pub sequence: u64,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub received_at_ms: i64,
}

/// Result of `device.phone.handoff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneHandoffResult {
    pub ok: bool,
    pub control_state: PhoneControlState,
    #[serde(default)]
    pub epoch: u64,
    #[serde(default)]
    pub moved_to_main: bool,
    #[serde(default)]
    pub returned_to_virtual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_package: Option<String>,
}

/// Request parameters for `device.phone.session_end`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneSessionEndRequest {
    #[serde(default)]
    pub close_display: bool,
    #[serde(default = "default_true")]
    pub restore_audio: bool,
}

impl Default for PhoneSessionEndRequest {
    fn default() -> Self {
        Self {
            close_display: false,
            restore_audio: true,
        }
    }
}

/// Result of `device.phone.session_end`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneSessionEndResult {
    #[serde(default)]
    pub parked: bool,
    #[serde(default)]
    pub restored_audio_packages: Vec<String>,
}

/// Active phone-control lease summary exposed to Desktop UI and status queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneActiveLeaseSnapshot {
    pub device_id: String,
    pub device_name: String,
    pub agent_session_id: String,
    pub control_state: PhoneControlState,
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_app_label: Option<String>,
    pub updated_at_ms: i64,
}
