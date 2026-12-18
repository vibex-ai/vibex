//! Persisted Utility / Helper AI preferences.
//!
//! Small built-in AI features — rephrasing a draft, writing a commit message —
//! share one configuration: where the one-shot call goes and how it is run.
//! These are the user's decisions, edited on the settings page and read when a
//! helper runs, so they live in the desktop UI state.
//!
//! The source ships **off**. A helper sends the user's text to a model, so
//! nothing may be sent until the user has chosen where it goes.

use serde::{Deserialize, Serialize};

/// The longest model id or Provider id kept.
const HELPER_AI_ID_MAX_CHARS: usize = 512;

pub const HELPER_AI_TEMPERATURE_TENTHS_MAX: u8 = 20;
pub const HELPER_AI_TEMPERATURE_TENTHS_DEFAULT: u8 = 2;
pub const HELPER_AI_MAX_OUTPUT_TOKENS_MIN: u32 = 128;
pub const HELPER_AI_MAX_OUTPUT_TOKENS_MAX: u32 = 8_192;
pub const HELPER_AI_MAX_OUTPUT_TOKENS_DEFAULT: u32 = 1_024;
pub const HELPER_AI_TIMEOUT_SECS_MIN: u16 = 5;
pub const HELPER_AI_TIMEOUT_SECS_MAX: u16 = 120;
pub const HELPER_AI_TIMEOUT_SECS_DEFAULT: u16 = 30;

/// Where helper calls go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum HelperAiSource {
    /// Helpers are turned off. The default.
    #[default]
    Off,
    /// A model the local Model Gateway serves.
    Gateway,
    /// A saved Provider, called directly.
    Provider,
    /// A signed-in local Agent CLI invoked in one-shot mode without extra setup.
    AgentAccount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperAiUiState {
    #[serde(default)]
    pub source: HelperAiSource,
    /// The gateway model's routable id (`group/<route>/<model>`).
    #[serde(default)]
    pub gateway_model: Option<String>,
    /// The saved Provider a direct call uses.
    #[serde(default)]
    pub provider_profile_id: Option<String>,
    /// One of that Provider's models.
    #[serde(default)]
    pub provider_model: Option<String>,
    /// The local Agent CLI used when `source == HelperAiSource::AgentAccount`.
    #[serde(default)]
    pub agent_id: Option<String>,
    /// Optional model override passed to the local Agent CLI (`None` uses the CLI default).
    #[serde(default)]
    pub agent_model: Option<String>,
    /// Sampling temperature in tenths, so `2` is `0.2`.
    #[serde(default = "default_temperature_tenths")]
    pub temperature_tenths: u8,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u16,
    /// Whether a helper that can use project context (`CLAUDE.md`,
    /// `AGENTS.md`) may send it along. Off by default.
    #[serde(default)]
    pub include_project_context: bool,
}

impl Default for HelperAiUiState {
    fn default() -> Self {
        Self {
            source: HelperAiSource::Off,
            gateway_model: None,
            provider_profile_id: None,
            provider_model: None,
            agent_id: None,
            agent_model: None,
            temperature_tenths: HELPER_AI_TEMPERATURE_TENTHS_DEFAULT,
            max_output_tokens: HELPER_AI_MAX_OUTPUT_TOKENS_DEFAULT,
            timeout_secs: HELPER_AI_TIMEOUT_SECS_DEFAULT,
            include_project_context: false,
        }
    }
}

const fn default_temperature_tenths() -> u8 {
    HELPER_AI_TEMPERATURE_TENTHS_DEFAULT
}

const fn default_max_output_tokens() -> u32 {
    HELPER_AI_MAX_OUTPUT_TOKENS_DEFAULT
}

const fn default_timeout_secs() -> u16 {
    HELPER_AI_TIMEOUT_SECS_DEFAULT
}

impl HelperAiUiState {
    /// Clamps every value into the range the settings page offers.
    pub fn normalize(&mut self) {
        self.gateway_model = bounded_id(self.gateway_model.take());
        self.provider_profile_id = bounded_id(self.provider_profile_id.take());
        self.provider_model = bounded_id(self.provider_model.take());
        self.agent_id = bounded_id(self.agent_id.take());
        self.agent_model = bounded_id(self.agent_model.take());
        self.temperature_tenths = self
            .temperature_tenths
            .min(HELPER_AI_TEMPERATURE_TENTHS_MAX);
        self.max_output_tokens = self.max_output_tokens.clamp(
            HELPER_AI_MAX_OUTPUT_TOKENS_MIN,
            HELPER_AI_MAX_OUTPUT_TOKENS_MAX,
        );
        self.timeout_secs = self
            .timeout_secs
            .clamp(HELPER_AI_TIMEOUT_SECS_MIN, HELPER_AI_TIMEOUT_SECS_MAX);
    }

    /// The temperature as the wire value.
    pub fn temperature(&self) -> f64 {
        f64::from(
            self.temperature_tenths
                .min(HELPER_AI_TEMPERATURE_TENTHS_MAX),
        ) / 10.0
    }

    /// Whether the chosen source has everything a call needs.
    pub fn is_configured(&self) -> bool {
        match self.source {
            HelperAiSource::Off => false,
            HelperAiSource::Gateway => self.gateway_model.is_some(),
            HelperAiSource::Provider => {
                self.provider_profile_id.is_some() && self.provider_model.is_some()
            }
            HelperAiSource::AgentAccount => self
                .agent_id
                .as_deref()
                .and_then(|id| vibex_core::AgentId::parse(id).ok())
                .is_some_and(|id| vibex_core::supports_helper_agent_account(&id)),
        }
    }

    /// Where a helper call goes, or `None` when the source is Off or misses
    /// its model or a valid Provider/Agent id. Every helper reads its target here.
    pub fn target(&self) -> Option<vibex_core::HelperTarget> {
        Some(match self.source {
            HelperAiSource::Off => return None,
            HelperAiSource::Gateway => vibex_core::HelperTarget::Gateway {
                model: self.gateway_model.clone()?,
            },
            HelperAiSource::Provider => vibex_core::HelperTarget::Provider {
                profile_id: vibex_core::ModelProviderProfileId::parse(
                    self.provider_profile_id.clone()?,
                )
                .ok()?,
                model: self.provider_model.clone()?,
            },
            HelperAiSource::AgentAccount => {
                let agent_id = vibex_core::AgentId::parse(self.agent_id.clone()?).ok()?;
                if !vibex_core::supports_helper_agent_account(&agent_id) {
                    return None;
                }
                vibex_core::HelperTarget::AgentAccount {
                    agent_id,
                    model: self.agent_model.clone(),
                }
            }
        })
    }
}

fn bounded_id(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && value.chars().count() <= HELPER_AI_ID_MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_off_with_conservative_run_options() {
        let state = HelperAiUiState::default();
        assert_eq!(state.source, HelperAiSource::Off);
        assert_eq!(state.temperature_tenths, 2);
        assert_eq!(state.max_output_tokens, 1_024);
        assert_eq!(state.timeout_secs, 30);
        assert!(!state.include_project_context);
        assert!(!state.is_configured());
    }

    #[test]
    fn an_empty_object_decodes_as_the_default() {
        let state: HelperAiUiState = serde_json::from_str("{}").unwrap();
        assert_eq!(state, HelperAiUiState::default());
    }

    #[test]
    fn normalize_clamps_and_drops_blank_ids() {
        let mut state = HelperAiUiState {
            source: HelperAiSource::Provider,
            gateway_model: Some("   ".to_string()),
            provider_profile_id: Some(" model_provider_1 ".to_string()),
            provider_model: Some("x".repeat(HELPER_AI_ID_MAX_CHARS + 1)),
            agent_id: Some(" claude ".to_string()),
            agent_model: Some("   ".to_string()),
            temperature_tenths: 99,
            max_output_tokens: 1,
            timeout_secs: 9_999,
            include_project_context: true,
        };
        state.normalize();
        assert_eq!(state.gateway_model, None);
        assert_eq!(
            state.provider_profile_id.as_deref(),
            Some("model_provider_1")
        );
        assert_eq!(state.provider_model, None);
        assert_eq!(state.agent_id.as_deref(), Some("claude"));
        assert_eq!(state.agent_model, None);
        assert_eq!(state.temperature_tenths, HELPER_AI_TEMPERATURE_TENTHS_MAX);
        assert_eq!(state.max_output_tokens, HELPER_AI_MAX_OUTPUT_TOKENS_MIN);
        assert_eq!(state.timeout_secs, HELPER_AI_TIMEOUT_SECS_MAX);
        assert!(!state.is_configured());
        assert!((state.temperature() - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn a_configured_source_needs_its_model() {
        let gateway = HelperAiUiState {
            source: HelperAiSource::Gateway,
            gateway_model: Some("group/r1/m".to_string()),
            ..HelperAiUiState::default()
        };
        assert!(gateway.is_configured());
        let provider = HelperAiUiState {
            source: HelperAiSource::Provider,
            provider_profile_id: Some("model_provider_1".to_string()),
            ..HelperAiUiState::default()
        };
        assert!(!provider.is_configured());
        let agent_default_model = HelperAiUiState {
            source: HelperAiSource::AgentAccount,
            agent_id: Some("claude".to_string()),
            ..HelperAiUiState::default()
        };
        assert!(agent_default_model.is_configured());
        let unsupported_agent = HelperAiUiState {
            source: HelperAiSource::AgentAccount,
            agent_id: Some("cursor".to_string()),
            ..HelperAiUiState::default()
        };
        assert!(!unsupported_agent.is_configured());
    }

    #[test]
    fn the_target_follows_the_source() {
        assert_eq!(HelperAiUiState::default().target(), None);
        let gateway = HelperAiUiState {
            source: HelperAiSource::Gateway,
            gateway_model: Some("group/r1/m".to_string()),
            ..HelperAiUiState::default()
        };
        assert_eq!(
            gateway.target(),
            Some(vibex_core::HelperTarget::Gateway {
                model: "group/r1/m".to_string()
            })
        );
        let profile_id = vibex_core::ModelProviderProfileId::new();
        let provider = HelperAiUiState {
            source: HelperAiSource::Provider,
            provider_profile_id: Some(profile_id.as_str().to_string()),
            provider_model: Some("m".to_string()),
            ..HelperAiUiState::default()
        };
        assert_eq!(
            provider.target(),
            Some(vibex_core::HelperTarget::Provider {
                profile_id,
                model: "m".to_string()
            })
        );
        let agent = HelperAiUiState {
            source: HelperAiSource::AgentAccount,
            agent_id: Some("codex".to_string()),
            agent_model: Some("gpt-5.4-mini".to_string()),
            ..HelperAiUiState::default()
        };
        assert_eq!(
            agent.target(),
            Some(vibex_core::HelperTarget::AgentAccount {
                agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                model: Some("gpt-5.4-mini".to_string()),
            })
        );
        let unparsable = HelperAiUiState {
            provider_profile_id: Some("not a profile id".to_string()),
            ..provider.clone()
        };
        assert_eq!(unparsable.target(), None);
        let no_model = HelperAiUiState {
            provider_model: None,
            ..provider
        };
        assert_eq!(no_model.target(), None);
    }
}
