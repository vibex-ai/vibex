//! Structured errors for the phone virtual-screen control subsystem.

use thiserror::Error;

/// Canonical phone control error codes shared between Android RPC responses
/// and PC MCP tool results.
pub mod codes {
    pub const PRIVILEGE_UNAVAILABLE: &str = "PRIVILEGE_UNAVAILABLE";
    pub const DISABLED_BY_USER: &str = "DISABLED_BY_USER";
    pub const APP_IN_USE_ON_MAIN: &str = "APP_IN_USE_ON_MAIN";
    pub const APP_BLOCKED: &str = "APP_BLOCKED";
    pub const APP_READ_ONLY: &str = "APP_READ_ONLY";
    pub const OPENED_ELSEWHERE: &str = "OPENED_ELSEWHERE";
    pub const STRONG_CONFIRM_DENIED: &str = "STRONG_CONFIRM_DENIED";
    pub const HANDOFF_FAILED: &str = "HANDOFF_FAILED";
    pub const NO_USER_APP: &str = "NO_USER_APP";
    /// The device cannot push a live screen stream. Not a user-facing failure:
    /// the caller falls back to still images.
    pub const STREAM_UNSUPPORTED: &str = "STREAM_UNSUPPORTED";
    pub const USER_TAKEOVER: &str = "USER_TAKEOVER";
    pub const USER_STOPPED: &str = "USER_STOPPED";
    pub const STALE_EPOCH: &str = "STALE_EPOCH";
    pub const INPUT_DROPPED_SCREEN_OFF: &str = "INPUT_DROPPED_SCREEN_OFF";
    pub const DISPLAY_NOT_ACTIVE: &str = "DISPLAY_NOT_ACTIVE";
    pub const TIMEOUT: &str = "TIMEOUT";
    pub const DEVICE_OFFLINE: &str = "DEVICE_OFFLINE";
    pub const DEVICE_NOT_FOUND: &str = "DEVICE_NOT_FOUND";
    pub const DEVICE_BUSY: &str = "DEVICE_BUSY";
    pub const PERMISSION_DENIED: &str = "PERMISSION_DENIED";
    pub const LOOP_GUARD_TRIPPED: &str = "LOOP_GUARD_TRIPPED";
    pub const INVALID_ARGUMENT: &str = "INVALID_ARGUMENT";
    pub const INTERNAL_ERROR: &str = "INTERNAL_ERROR";
}

#[derive(Debug, Clone, Error)]
#[error("{code}: {message}")]
pub struct PhoneError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub recovery_hint: Option<String>,
}

impl PhoneError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            recovery_hint: None,
        }
    }

    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.recovery_hint = Some(hint.into());
        self
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_ARGUMENT, message)
    }

    pub fn permission_denied(message: impl Into<String>) -> Self {
        Self::new(codes::PERMISSION_DENIED, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(codes::INTERNAL_ERROR, message)
    }
}

pub type PhoneResult<T> = Result<T, PhoneError>;
