//! Shared wire contracts for Android virtual-screen phone control.
//!
//! Sensitive payloads (screenshots, accessibility text, typed input parameters)
//! are redacted in `Debug` output so logs and audit rows never leak user data.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::remote::RemoteAuthProof;

fn default_true() -> bool {
    true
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

/// Request parameters for `device.phone.stream_start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneStreamStartRequest {
    #[serde(default = "default_stream_fps")]
    pub fps: u32,
    #[serde(default = "default_stream_max_width")]
    pub max_width: u32,
    #[serde(default = "default_stream_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default = "default_true")]
    pub skip_unchanged: bool,
}

/// Result of `device.phone.stream_start` / `device.phone.stream_stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhoneStreamResult {
    pub ok: bool,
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
    #[serde(default)]
    pub stopped: bool,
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

/// One live frame as received by the host or forwarded to a remote desktop client.
#[derive(Clone, PartialEq, Eq)]
pub struct PhoneLiveFrame {
    pub device_id: String,
    pub stream_id: String,
    pub sequence: u64,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub received_at_ms: i64,
}

impl fmt::Debug for PhoneLiveFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhoneLiveFrame")
            .field("device_id", &self.device_id)
            .field("stream_id", &self.stream_id)
            .field("sequence", &self.sequence)
            .field("mime_type", &self.mime_type)
            .field("byte_len", &self.bytes.len())
            .field("received_at_ms", &self.received_at_ms)
            .finish()
    }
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

/// Typed Remote v2 Phone Control operations routed over `RemoteDeviceRequest::PhoneRpc`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RemotePhoneAction {
    ListDevices,
    SetDeviceAllowed {
        device_id: String,
        allowed: bool,
    },
    ListActiveLeases,
    DeviceStatus {
        device_id: String,
    },
    UserAct {
        device_id: String,
        action_kind: PhoneActionKind,
        #[serde(default)]
        params: Value,
    },
    HandoffDevice {
        device_id: String,
        direction: PhoneHandoffDirection,
        reason: String,
    },
    ReleaseDevice {
        device_id: String,
        close_display: bool,
    },
    StopDeviceControl {
        device_id: String,
    },
    StreamStart {
        device_id: String,
        request: PhoneStreamStartRequest,
    },
    StreamStop {
        device_id: String,
    },
    SetRelayLivePreview {
        allowed: bool,
    },
    RelayServerAllowsLivePreview,
}

impl RemotePhoneAction {
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::ListDevices
                | Self::ListActiveLeases
                | Self::DeviceStatus { .. }
                | Self::RelayServerAllowsLivePreview
        )
    }

    pub const fn action_name(&self) -> &'static str {
        match self {
            Self::ListDevices => "list_devices",
            Self::SetDeviceAllowed { .. } => "set_device_allowed",
            Self::ListActiveLeases => "list_active_leases",
            Self::DeviceStatus { .. } => "device_status",
            Self::UserAct { .. } => "user_act",
            Self::HandoffDevice { .. } => "handoff_device",
            Self::ReleaseDevice { .. } => "release_device",
            Self::StopDeviceControl { .. } => "stop_device_control",
            Self::StreamStart { .. } => "stream_start",
            Self::StreamStop { .. } => "stream_stop",
            Self::SetRelayLivePreview { .. } => "set_relay_live_preview",
            Self::RelayServerAllowsLivePreview => "relay_server_allows_live_preview",
        }
    }
}

impl fmt::Debug for RemotePhoneAction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UserAct {
                device_id,
                action_kind,
                ..
            } => formatter
                .debug_struct("RemotePhoneAction::UserAct")
                .field("device_id", device_id)
                .field("action_kind", action_kind)
                .field("params", &"<redacted>")
                .finish(),
            Self::ListDevices => formatter.write_str("RemotePhoneAction::ListDevices"),
            Self::SetDeviceAllowed { device_id, allowed } => formatter
                .debug_struct("RemotePhoneAction::SetDeviceAllowed")
                .field("device_id", device_id)
                .field("allowed", allowed)
                .finish(),
            Self::ListActiveLeases => formatter.write_str("RemotePhoneAction::ListActiveLeases"),
            Self::DeviceStatus { device_id } => formatter
                .debug_struct("RemotePhoneAction::DeviceStatus")
                .field("device_id", device_id)
                .finish(),
            Self::HandoffDevice {
                device_id,
                direction,
                ..
            } => formatter
                .debug_struct("RemotePhoneAction::HandoffDevice")
                .field("device_id", device_id)
                .field("direction", direction)
                .finish(),
            Self::ReleaseDevice {
                device_id,
                close_display,
            } => formatter
                .debug_struct("RemotePhoneAction::ReleaseDevice")
                .field("device_id", device_id)
                .field("close_display", close_display)
                .finish(),
            Self::StopDeviceControl { device_id } => formatter
                .debug_struct("RemotePhoneAction::StopDeviceControl")
                .field("device_id", device_id)
                .finish(),
            Self::StreamStart { device_id, request } => formatter
                .debug_struct("RemotePhoneAction::StreamStart")
                .field("device_id", device_id)
                .field("request", request)
                .finish(),
            Self::StreamStop { device_id } => formatter
                .debug_struct("RemotePhoneAction::StreamStop")
                .field("device_id", device_id)
                .finish(),
            Self::SetRelayLivePreview { allowed } => formatter
                .debug_struct("RemotePhoneAction::SetRelayLivePreview")
                .field("allowed", allowed)
                .finish(),
            Self::RelayServerAllowsLivePreview => {
                formatter.write_str("RemotePhoneAction::RelayServerAllowsLivePreview")
            }
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePhoneRpcRequest {
    pub auth: RemoteAuthProof,
    pub action: RemotePhoneAction,
}

impl fmt::Debug for RemotePhoneRpcRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemotePhoneRpcRequest")
            .field("auth", &self.auth)
            .field("action", &self.action)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_phone_actions_preserve_breach_safety_and_redaction() {
        assert!(RemotePhoneAction::ListDevices.is_read_only());
        assert!(RemotePhoneAction::ListActiveLeases.is_read_only());
        assert!(RemotePhoneAction::RelayServerAllowsLivePreview.is_read_only());

        let act = RemotePhoneAction::UserAct {
            device_id: "phone-1".to_string(),
            action_kind: PhoneActionKind::TypeText,
            params: serde_json::json!({ "text": "phone-pin-9988" }),
        };
        assert!(!act.is_read_only());
        let act_dbg = format!("{act:?}");
        assert!(!act_dbg.contains("phone-pin-9988"));

        let frame = PhoneLiveFrame {
            device_id: "phone-1".to_string(),
            stream_id: "phone-1".to_string(),
            sequence: 9,
            mime_type: "image/jpeg".to_string(),
            bytes: b"raw-phone-jpeg-secret".to_vec(),
            received_at_ms: 1_000,
        };
        let frame_dbg = format!("{frame:?}");
        assert!(frame_dbg.contains("byte_len: 21"));
        assert!(!frame_dbg.contains("raw-phone-jpeg-secret"));
    }
}
