//! Typed errors for `vibex-realtime`, mapped cleanly onto `vibex_core::VibexError`.

use thiserror::Error;
use vibex_core::{VibexError, bot_live_codes};

/// Result alias for `vibex-realtime`.
pub type RealtimeResult<T> = Result<T, RealtimeError>;

/// Errors produced by `LiveCortexBackend`, audio/vision pipelines, or floor/tool guards.
#[derive(Debug, Error)]
pub enum RealtimeError {
    #[error("live co-pilot backend not configured: {0}")]
    NotConfigured(String),
    #[error("invalid live co-pilot configuration: {0}")]
    InvalidConfig(String),
    #[error("realtime connection failed: {0}")]
    Connection(String),
    #[error("realtime protocol error: {0}")]
    Protocol(String),
    #[error("realtime handshake timed out: {0}")]
    Timeout(String),
    #[error("speech-to-text unavailable: {0}")]
    SttUnavailable(String),
    #[error("audio device unavailable: {0}")]
    AudioUnavailable(String),
    #[error("session already closed: {0}")]
    Closed(String),
    #[error("scene drifted before execution: {0}")]
    SceneDrifted(String),
    #[error("confirmation invalid: {0}")]
    ConfirmInvalid(String),
    #[error("internal realtime error: {0}")]
    Internal(String),
}

impl RealtimeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotConfigured(_) | Self::InvalidConfig(_) => {
                bot_live_codes::PROVIDER_NOT_CONFIGURED
            }
            Self::Connection(_) | Self::Protocol(_) | Self::Timeout(_) | Self::Closed(_) => {
                bot_live_codes::REALTIME_DISCONNECTED
            }
            Self::SttUnavailable(_) => bot_live_codes::STT_UNAVAILABLE,
            Self::AudioUnavailable(_) => bot_live_codes::AUDIO_UNAVAILABLE,
            Self::SceneDrifted(_) => bot_live_codes::SCENE_DRIFTED,
            Self::ConfirmInvalid(_) => bot_live_codes::CONFIRM_INVALID,
            Self::Internal(_) => bot_live_codes::REALTIME_DISCONNECTED,
        }
    }

    pub fn into_vibex_error(self) -> VibexError {
        let code = self.code();
        let message = self.to_string();
        match self {
            Self::NotConfigured(_) | Self::InvalidConfig(_) | Self::ConfirmInvalid(_) => {
                VibexError::validation(code, message)
            }
            Self::SceneDrifted(_) => VibexError::conflict(code, message),
            Self::AudioUnavailable(_) | Self::SttUnavailable(_) => {
                VibexError::capability(code, message)
            }
            Self::Connection(_) | Self::Protocol(_) | Self::Timeout(_) | Self::Closed(_) => {
                VibexError::provider(code, message)
            }
            Self::Internal(_) => VibexError::process(code, message),
        }
    }
}

impl From<RealtimeError> for VibexError {
    fn from(value: RealtimeError) -> Self {
        value.into_vibex_error()
    }
}
