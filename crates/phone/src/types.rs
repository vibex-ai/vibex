//! Domain models for Android virtual-screen phone control.
//!
//! Sensitive payloads (screenshots, accessibility text, typed strings) are kept
//! out of `Debug` summaries where appropriate so logs and audit rows never leak
//! screen contents or user input.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use vibex_core::{
    PhoneActionKind, PhoneActiveLeaseSnapshot, PhoneControlState, PhoneDeviceInfo,
    PhoneHandoffDirection, PhoneHandoffResult, PhoneLiveFrame, PhonePrivilegeMode,
    PhoneStatusSnapshot, PhoneStreamResult, PhoneStreamStartRequest,
};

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
