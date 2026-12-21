//! Global Speech / Speech-to-Text (STT) preferences persisted in
//! `DesktopUiStateV1`.
//!
//! Shared across Project Chat dictation, Bot Chat dictation, and Bot Live
//! Co-Pilot continuous voice input.

use serde::{Deserialize, Serialize};
use vibex_core::BotLiveSttConfig;

pub const DEFAULT_SPEECH_BUILTIN_MODEL_ID: &str = "sensevoice-small";
pub const DEFAULT_SPEECH_IDLE_UNLOAD_SECS: u32 = 900; // 15 minutes
pub const DEFAULT_SPEECH_LOCAL_BASE_URL: &str = "http://127.0.0.1:8178";
pub const DEFAULT_SPEECH_PROVIDER_MODEL: &str = "whisper-1";

/// Configured speech-to-text source for desktop voice input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechSttSource {
    /// Speech-to-text disabled (text input & visual co-pilot only).
    #[default]
    Off,
    /// Built-in offline single-file GGUF engine (`transcribe.cpp` + Silero VAD).
    Builtin,
    /// Local loopback Whisper/OpenAI-compatible transcription endpoint (`127.0.0.1`/`localhost`).
    LocalLoopback,
    /// Saved Provider Profile `/v1/audio/transcriptions` endpoint.
    Provider,
}

/// Hardware acceleration policy for built-in offline `transcribe.cpp` inference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechAcceleration {
    /// Automatically prefer Metal (macOS) / Vulkan (Linux/Windows) with automatic CPU fallback.
    #[default]
    Auto,
    /// Restrict inference strictly to CPU threads.
    Cpu,
}

/// Persisted global Speech input configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechUiState {
    /// Master switch for voice input across Vibex surfaces.
    #[serde(default)]
    pub enabled: bool,
    /// Active speech-to-text source when voice input is enabled.
    #[serde(default)]
    pub stt_source: SpeechSttSource,
    /// Selected curated GGUF model ID when `stt_source == Builtin`.
    #[serde(default = "default_speech_builtin_model_id")]
    pub builtin_model_id: String,
    /// Hardware acceleration preference for the isolated offline speech worker.
    #[serde(default)]
    pub acceleration: SpeechAcceleration,
    /// Idle auto-unload timeout for the loaded offline speech worker in seconds.
    /// `Some(0)` unloads immediately after each dictation; `None` keeps loaded indefinitely.
    #[serde(default = "default_speech_idle_unload_secs")]
    pub idle_unload_secs: Option<u32>,
    /// Loopback Whisper server URL (e.g. `http://127.0.0.1:8178`).
    #[serde(default = "default_speech_local_base_url")]
    pub local_base_url: String,
    /// Saved Provider Profile ID when `stt_source == Provider`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    /// Transcription model ID when `stt_source == Provider` (e.g. `whisper-1`).
    #[serde(default = "default_speech_provider_model")]
    pub provider_model: String,
    /// Optional BCP-47 / ISO-639-1 language hint (`None` = auto-detect).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

fn default_speech_builtin_model_id() -> String {
    DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string()
}

fn default_speech_idle_unload_secs() -> Option<u32> {
    Some(DEFAULT_SPEECH_IDLE_UNLOAD_SECS)
}

fn default_speech_local_base_url() -> String {
    DEFAULT_SPEECH_LOCAL_BASE_URL.to_string()
}

fn default_speech_provider_model() -> String {
    DEFAULT_SPEECH_PROVIDER_MODEL.to_string()
}

impl Default for SpeechUiState {
    fn default() -> Self {
        Self {
            enabled: false,
            stt_source: SpeechSttSource::Off,
            builtin_model_id: default_speech_builtin_model_id(),
            acceleration: SpeechAcceleration::Auto,
            idle_unload_secs: default_speech_idle_unload_secs(),
            local_base_url: default_speech_local_base_url(),
            provider_profile_id: None,
            provider_model: default_speech_provider_model(),
            language: None,
        }
    }
}

impl SpeechUiState {
    pub fn normalize(&mut self) {
        let trimmed_builtin = self.builtin_model_id.trim();
        if trimmed_builtin.is_empty() {
            self.builtin_model_id = default_speech_builtin_model_id();
        } else {
            self.builtin_model_id = trimmed_builtin.chars().take(128).collect();
        }

        self.idle_unload_secs = self.idle_unload_secs.map(|s| s.min(86_400));

        let trimmed_url = self.local_base_url.trim();
        if trimmed_url.is_empty() {
            self.local_base_url = default_speech_local_base_url();
        } else {
            self.local_base_url = trimmed_url.chars().take(256).collect();
        }

        self.provider_profile_id = self
            .provider_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(128).collect());

        let trimmed_model = self.provider_model.trim();
        if trimmed_model.is_empty() {
            self.provider_model = default_speech_provider_model();
        } else {
            self.provider_model = trimmed_model.chars().take(128).collect();
        }

        self.language = self
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(24).collect());
    }

    /// Resolves the effective [`BotLiveSttConfig`] inherited by Bot Live Co-Pilot
    /// when using the Bot's default runtime.
    pub fn to_bot_live_stt_config(&self) -> BotLiveSttConfig {
        if !self.enabled {
            return BotLiveSttConfig::Off;
        }
        match self.stt_source {
            SpeechSttSource::Off => BotLiveSttConfig::Off,
            SpeechSttSource::Builtin => {
                let model_id = self.builtin_model_id.trim();
                BotLiveSttConfig::Builtin {
                    model_id: if model_id.is_empty() {
                        default_speech_builtin_model_id()
                    } else {
                        model_id.to_string()
                    },
                    language: self.language.clone(),
                }
            }
            SpeechSttSource::LocalLoopback => {
                let url = self.local_base_url.trim();
                BotLiveSttConfig::LocalLoopback {
                    base_url: if url.is_empty() {
                        default_speech_local_base_url()
                    } else {
                        url.to_string()
                    },
                    language: self.language.clone(),
                }
            }
            SpeechSttSource::Provider => match self
                .provider_profile_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(profile_id) => {
                    let model = self.provider_model.trim();
                    BotLiveSttConfig::Provider {
                        provider_profile_id: profile_id.to_string(),
                        model: if model.is_empty() {
                            default_speech_provider_model()
                        } else {
                            model.to_string()
                        },
                        language: self.language.clone(),
                    }
                }
                None => BotLiveSttConfig::Off,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_ui_state_defaults_disabled_and_maps_to_bot_live_stt() {
        let mut st = SpeechUiState::default();
        assert!(!st.enabled);
        assert_eq!(st.builtin_model_id, DEFAULT_SPEECH_BUILTIN_MODEL_ID);
        assert_eq!(st.idle_unload_secs, Some(DEFAULT_SPEECH_IDLE_UNLOAD_SECS));
        assert_eq!(st.to_bot_live_stt_config(), BotLiveSttConfig::Off);

        st.enabled = true;
        st.stt_source = SpeechSttSource::Builtin;
        st.language = Some(" zh ".to_string());
        st.normalize();
        assert_eq!(
            st.to_bot_live_stt_config(),
            BotLiveSttConfig::Builtin {
                model_id: DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string(),
                language: Some("zh".to_string()),
            }
        );

        st.stt_source = SpeechSttSource::LocalLoopback;
        st.local_base_url = "  http://127.0.0.1:8178/v1  ".to_string();
        st.normalize();
        assert_eq!(
            st.to_bot_live_stt_config(),
            BotLiveSttConfig::LocalLoopback {
                base_url: "http://127.0.0.1:8178/v1".to_string(),
                language: Some("zh".to_string()),
            }
        );

        st.stt_source = SpeechSttSource::Provider;
        assert_eq!(st.to_bot_live_stt_config(), BotLiveSttConfig::Off);

        st.provider_profile_id = Some("prov_openai".to_string());
        st.provider_model = "whisper-1".to_string();
        assert_eq!(
            st.to_bot_live_stt_config(),
            BotLiveSttConfig::Provider {
                provider_profile_id: "prov_openai".to_string(),
                model: "whisper-1".to_string(),
                language: Some("zh".to_string()),
            }
        );
    }
}
