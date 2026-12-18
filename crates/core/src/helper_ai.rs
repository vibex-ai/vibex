//! Contracts for the Utility / Helper AI: one-shot, use-and-discard model calls
//! that small built-in features (prompt rephrasing, commit messages) make.
//!
//! A helper call is not an Agent session. It has no history, no tools, and no
//! process; it is one system prompt, one user message, and one text reply. The
//! runtime answers it through the local Model Gateway (attributed to the
//! `helper` identity) or, as a fallback, by calling a saved Provider directly.
//!
//! The types live here rather than in the runtime so the backend trait can name
//! them on every target, including the remote and wasm clients that only ever
//! return a capability error for them.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{AgentId, ModelProviderProfileId, VibexError, VibexResult};

/// The identity a helper call presents to the Model Gateway.
///
/// The gateway strips the `vibex-` prefix, so the ledger and usage statistics
/// show the call as `helper`.
pub const HELPER_GATEWAY_AGENT: &str = "vibex-helper";

/// Nothing usable is configured: no model, no Provider, or the source is off.
pub const HELPER_NOT_CONFIGURED: &str = "helper_not_configured";
/// The Model Gateway is not listening, so a gateway helper call has nowhere to go.
pub const HELPER_GATEWAY_UNAVAILABLE: &str = "helper_gateway_unavailable";
/// The call did not finish inside its timeout.
pub const HELPER_TIMEOUT: &str = "helper_timeout";
/// The gateway or the Provider refused the call or could not be reached.
pub const HELPER_UPSTREAM: &str = "helper_upstream";
/// The model answered, but with no text.
pub const HELPER_EMPTY_REPLY: &str = "helper_empty_reply";
/// The runtime cannot make helper calls (a remote or disconnected backend).
pub const HELPER_UNAVAILABLE: &str = "helper_unavailable";

/// The longest a single helper call may run.
pub const HELPER_MAX_TIMEOUT: Duration = Duration::from_secs(300);
/// The largest reply a helper call may ask for.
pub const HELPER_MAX_OUTPUT_TOKENS: u32 = 32_768;

/// Built-in Agents that support non-interactive one-shot Helper AI execution
/// via [`HelperTarget::AgentAccount`].
pub const HELPER_AGENT_ACCOUNT_IDS: &[&str] = &["claude", "codex", "gemini", "opencode"];

/// Returns whether `agent_id` supports one-shot Helper AI execution using its
/// locally installed CLI account.
pub fn supports_helper_agent_account(agent_id: &AgentId) -> bool {
    HELPER_AGENT_ACCOUNT_IDS.contains(&agent_id.as_str())
}

/// Where a helper call is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum HelperTarget {
    /// A model the local Model Gateway serves, named by its routable id
    /// (`group/<route>/<model>`).
    Gateway { model: String },
    /// A saved Provider, called directly with one of its own models.
    Provider {
        profile_id: ModelProviderProfileId,
        model: String,
    },
    /// A locally installed, signed-in Agent CLI invoked in non-interactive
    /// one-shot mode without requiring a saved ProviderProfile or gateway.
    AgentAccount {
        agent_id: AgentId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

impl HelperTarget {
    /// The model the call asks for (empty when an `AgentAccount` uses its fast
    /// default helper model).
    pub fn model(&self) -> &str {
        match self {
            Self::Gateway { model } | Self::Provider { model, .. } => model,
            Self::AgentAccount { model, .. } => model.as_deref().unwrap_or(""),
        }
    }
}

/// One helper call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperCompletionRequest {
    pub target: HelperTarget,
    /// The instruction. May be empty, in which case no system turn is sent.
    pub system: String,
    /// The text the helper works on. Must not be empty.
    pub user: String,
    /// Sampling temperature. `None` leaves it to the upstream's default.
    pub temperature: Option<f64>,
    pub max_tokens: u32,
    pub timeout: Duration,
}

impl HelperCompletionRequest {
    /// Rejects a request that cannot be sent, before any network call.
    pub fn validate(&self) -> VibexResult<()> {
        if !matches!(self.target, HelperTarget::AgentAccount { .. })
            && self.target.model().trim().is_empty()
        {
            return Err(VibexError::validation(
                HELPER_NOT_CONFIGURED,
                "choose a model for the Helper AI first",
            ));
        }
        if self.user.trim().is_empty() {
            return Err(VibexError::validation(
                "helper_request_empty",
                "a helper request needs some text to work on",
            ));
        }
        if self.max_tokens == 0 || self.max_tokens > HELPER_MAX_OUTPUT_TOKENS {
            return Err(VibexError::validation(
                "helper_request_invalid",
                format!("max output tokens must be between 1 and {HELPER_MAX_OUTPUT_TOKENS}"),
            ));
        }
        if self.timeout.is_zero() || self.timeout > HELPER_MAX_TIMEOUT {
            return Err(VibexError::validation(
                "helper_request_invalid",
                format!(
                    "the timeout must be between 1 and {} seconds",
                    HELPER_MAX_TIMEOUT.as_secs()
                ),
            ));
        }
        if let Some(temperature) = self.temperature
            && !(0.0..=2.0).contains(&temperature)
        {
            return Err(VibexError::validation(
                "helper_request_invalid",
                "the temperature must be between 0 and 2",
            ));
        }
        Ok(())
    }
}

/// A helper call's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperCompletion {
    /// The reply text, trimmed. Never empty.
    pub text: String,
    /// The model that answered, as the upstream reported it (or as requested
    /// when the upstream did not say).
    pub model: String,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> HelperCompletionRequest {
        HelperCompletionRequest {
            target: HelperTarget::Gateway {
                model: "group/r1/gpt".to_string(),
            },
            system: "Fix spelling.".to_string(),
            user: "helo".to_string(),
            temperature: Some(0.2),
            max_tokens: 256,
            timeout: Duration::from_secs(30),
        }
    }

    #[test]
    fn a_complete_request_validates() {
        request().validate().unwrap();
    }

    #[test]
    fn a_request_without_a_model_is_not_configured() {
        let mut request = request();
        request.target = HelperTarget::Provider {
            profile_id: ModelProviderProfileId::new(),
            model: "  ".to_string(),
        };
        assert_eq!(request.validate().unwrap_err().code, HELPER_NOT_CONFIGURED);
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let mut empty = request();
        empty.user = " ".to_string();
        assert!(empty.validate().is_err());
        let mut tokens = request();
        tokens.max_tokens = 0;
        assert!(tokens.validate().is_err());
        let mut timeout = request();
        timeout.timeout = Duration::ZERO;
        assert!(timeout.validate().is_err());
        let mut temperature = request();
        temperature.temperature = Some(3.0);
        assert!(temperature.validate().is_err());
    }

    #[test]
    fn the_target_round_trips_through_json() {
        let target = HelperTarget::Provider {
            profile_id: ModelProviderProfileId::new(),
            model: "deepseek-chat".to_string(),
        };
        let json = serde_json::to_string(&target).unwrap();
        assert!(json.contains("\"kind\":\"provider\""));
        assert_eq!(serde_json::from_str::<HelperTarget>(&json).unwrap(), target);
    }
}
