//! Error taxonomy for Forge CLI execution, parsing, and policy guards.

use thiserror::Error;
use vibex_core::VibexError;

#[derive(Debug, Error)]
pub enum ForgeError {
    #[error("forge CLI binary '{binary}' not found in PATH")]
    BinaryNotFound { binary: String },

    #[error("forge CLI '{binary}' version {found} is below minimum supported {minimum}")]
    UnsupportedVersion {
        binary: String,
        found: String,
        minimum: String,
    },

    #[error("forge CLI is not authenticated for host '{host}': {detail}")]
    NotAuthenticated { host: String, detail: String },

    #[error("forge CLI command timed out after {timeout_ms}ms: {program}")]
    Timeout { program: String, timeout_ms: u64 },

    #[error("forge rate limit exceeded for '{host}' (retry after {reset_at_ms:?}): {detail}")]
    RateLimited {
        host: String,
        reset_at_ms: Option<i64>,
        detail: String,
    },

    #[error("forge command failed (exit={exit_code:?}): {message}")]
    CommandFailed {
        exit_code: Option<i32>,
        message: String,
        /// `true` when failure happened before or without remote execution certainty
        /// (e.g. validation error, 4xx rejection); `false` when remote state may have mutated.
        definitely_not_executed: bool,
    },

    #[error("head SHA mismatch: expected {expected}, actual {actual}")]
    HeadShaMismatch { expected: String, actual: String },

    #[error("policy guard rejected operation: {0}")]
    PolicyRejected(String),

    #[error("unsupported forge operation: {0}")]
    Unsupported(String),

    #[error("failed to parse forge response: {0}")]
    ParseError(String),

    #[error("failed to resolve forge remote: {0}")]
    RemoteResolution(String),

    #[error("I/O error invoking forge CLI: {0}")]
    Io(String),
}

impl ForgeError {
    /// Returns `true` when we can be certain the remote Forge did not commit the mutation.
    pub fn is_definitely_not_executed(&self) -> bool {
        match self {
            Self::BinaryNotFound { .. }
            | Self::UnsupportedVersion { .. }
            | Self::NotAuthenticated { .. }
            | Self::HeadShaMismatch { .. }
            | Self::PolicyRejected(_)
            | Self::Unsupported(_)
            | Self::RemoteResolution(_) => true,
            Self::CommandFailed {
                definitely_not_executed,
                ..
            } => *definitely_not_executed,
            Self::Timeout { .. } | Self::RateLimited { .. } | Self::ParseError(_) | Self::Io(_) => {
                false
            }
        }
    }

    /// Converts into the canonical `VibexError` for runtime/RPC boundaries.
    pub fn into_vibex_error(self) -> VibexError {
        let code = match &self {
            Self::BinaryNotFound { .. } => "forge_binary_not_found",
            Self::UnsupportedVersion { .. } => "forge_unsupported_version",
            Self::NotAuthenticated { .. } => "forge_not_authenticated",
            Self::Timeout { .. } => "forge_timeout",
            Self::RateLimited { .. } => "forge_rate_limited",
            Self::HeadShaMismatch { .. } => "forge_head_sha_mismatch",
            Self::PolicyRejected(_) => "forge_policy_rejected",
            Self::Unsupported(_) => "forge_unsupported",
            Self::ParseError(_) => "forge_parse_error",
            Self::RemoteResolution(_) => "forge_remote_resolution",
            Self::CommandFailed { .. } => "forge_command_failed",
            Self::Io(_) => "forge_io_error",
        };
        match self {
            Self::PolicyRejected(_) => VibexError::permission(code, self.to_string()),
            Self::HeadShaMismatch { .. } => VibexError::conflict(code, self.to_string()),
            Self::Unsupported(_) => VibexError::capability(code, self.to_string()),
            Self::NotAuthenticated { .. } | Self::RateLimited { .. } => {
                VibexError::provider(code, self.to_string())
            }
            Self::RemoteResolution(_) => VibexError::validation(code, self.to_string()),
            _ => VibexError::process(code, self.to_string()),
        }
    }
}

pub type ForgeResult<T> = Result<T, ForgeError>;
