//! Phone-control preferences.
//!
//! These are the reader's decisions about the phone, kept apart from the
//! runtime's own state because they outlive a connection and are edited in
//! Settings rather than from the phone panel.

use serde::{Deserialize, Serialize};

/// Whether a live phone preview may cross the Relay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneLivePreviewRoute {
    /// Stream over whatever route is available, including the Relay. This is
    /// the default: a reader who paired a phone to watch it expects the panel to
    /// work when they are away from their own network.
    #[default]
    AnyRoute,
    /// Stream over a Direct connection only. A watched panel is the one phone
    /// feature whose cost grows with how long it runs, so a metered or shared
    /// Relay is exactly where someone would want to keep it off the wire.
    DirectOnly,
    /// Never stream; the timeline still shows one still per step.
    Off,
}

impl PhoneLivePreviewRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AnyRoute => "any_route",
            Self::DirectOnly => "direct_only",
            Self::Off => "off",
        }
    }

    /// Whether a live stream may be opened at all.
    pub fn allows_streaming(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Whether a live stream may cross the Relay.
    pub fn allows_relay(self) -> bool {
        matches!(self, Self::AnyRoute)
    }
}

/// Phone-control preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneUiState {
    /// Whether the live preview panel may open at all.
    pub live_preview_enabled: bool,
    /// Which route a live preview may use.
    pub live_preview_route: PhoneLivePreviewRoute,
    /// Longest edge of a preview frame, in pixels.
    ///
    /// Kept in the reader's settings rather than fixed in the panel so a slow
    /// link can be answered by lowering it once instead of every session.
    pub live_preview_max_width: u32,
}

fn default_live_preview_max_width() -> u32 {
    480
}

impl Default for PhoneUiState {
    fn default() -> Self {
        Self {
            live_preview_enabled: true,
            live_preview_route: PhoneLivePreviewRoute::AnyRoute,
            live_preview_max_width: default_live_preview_max_width(),
        }
    }
}
