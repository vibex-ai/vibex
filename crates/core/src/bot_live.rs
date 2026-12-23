//! Shared domain contracts for Vibex Bot Live Co-Pilot.
//!
//! Covers collaborative desktop control modes, vendor-agnostic `LiveCortexBackend`
//! configuration (Tier 1 native multimodal WebSocket + Tier 2 composed Model
//! Gateway / Provider streaming), deictic pointer grounding, conservative
//! cross-platform capability probes, anti-spoof confirmation payloads, bounded
//! session events, and redacted timeline summaries.

use serde::{Deserialize, Serialize};

use crate::bot::BotAutonomyPreset;
use crate::computer::{ComputerPlatform, ComputerRect, ComputerRiskClass};
use crate::ids::{BotId, BotItemId, BotLiveSessionId, ComputerSessionId, VibexSessionId};

/// Maximum UTF-8 character count preserved in a redacted pointer selection excerpt.
pub const BOT_LIVE_MAX_SELECTION_EXCERPT_CHARS: usize = 512;
/// Default inactivity timeout (seconds) before closing an idle live session.
pub const BOT_LIVE_DEFAULT_IDLE_TIMEOUT_SECS: u32 = 180;
/// Lower bound for live co-pilot idle timeout (seconds).
pub const BOT_LIVE_MIN_IDLE_TIMEOUT_SECS: u32 = 30;
/// Upper bound for live co-pilot idle timeout (seconds).
pub const BOT_LIVE_MAX_IDLE_TIMEOUT_SECS: u32 = 1_800;
/// Maximum number of summary bullets written to a Bot home timeline archive.
pub const BOT_LIVE_MAX_SUMMARY_BULLETS: usize = 5;
/// Maximum number of simultaneous click-through Guide overlay shapes.
pub const BOT_LIVE_MAX_OVERLAY_SHAPES: usize = 24;
/// Maximum number of semantic workflow steps retained in one `Demonstrate` recording.
pub const BOT_LIVE_MAX_DEMO_STEPS: usize = 32;
/// Attribution header value sent to Model Gateway by Live Co-Pilot composed turns.
pub const BOT_LIVE_GATEWAY_AGENT: &str = "vibex-bot-live";
/// Default model ID for OpenAI-compatible Native Realtime WebSocket sessions.
pub const DEFAULT_OPENAI_REALTIME_MODEL: &str = "gpt-realtime";
/// Default model ID for Gemini Live (`BidiGenerateContent`) WebSocket sessions.
pub const DEFAULT_GEMINI_LIVE_MODEL: &str = "gemini-4-live";
/// Default model ID for Qwen-Omni DashScope Realtime WebSocket sessions.
pub const DEFAULT_QWEN_OMNI_MODEL: &str = "qwen-omni-turbo-realtime";
/// Correlation ID prefix used when archiving a redacted Live Co-Pilot summary
/// into the owning Bot's home session timeline.
pub const BOT_LIVE_SUMMARY_CORRELATION_PREFIX: &str = "bot_live_summary:";

/// Returns the default native realtime model ID for a protocol identifier.
/// Used strictly for default selection/placeholders without mutating saved configs.
pub fn default_native_realtime_model(protocol: &str) -> &'static str {
    match protocol.trim().to_ascii_lowercase().as_str() {
        "gemini_live" | "gemini" => DEFAULT_GEMINI_LIVE_MODEL,
        "qwen_omni_dashscope" | "qwen_omni" | "dashscope" => DEFAULT_QWEN_OMNI_MODEL,
        _ => DEFAULT_OPENAI_REALTIME_MODEL,
    }
}

/// Stable typed error codes surfaced by Bot Live Co-Pilot.
pub mod bot_live_codes {
    pub const ALREADY_ACTIVE: &str = "bot_live_already_active";
    pub const PROVIDER_NOT_CONFIGURED: &str = "bot_live_provider_not_configured";
    pub const STT_UNAVAILABLE: &str = "bot_live_stt_unavailable";
    pub const PERMISSION_MISSING: &str = "bot_live_permission_missing";
    pub const AUDIO_UNAVAILABLE: &str = "bot_live_audio_unavailable";
    pub const REALTIME_DISCONNECTED: &str = "bot_live_realtime_disconnected";
    pub const CUA_VERSION_UNSUPPORTED: &str = "bot_live_cua_version_unsupported";
    pub const OVERLAY_UNAVAILABLE: &str = "bot_live_overlay_unavailable";
    pub const IDLE_TIMEOUT: &str = "bot_live_idle_timeout";
    pub const HARD_STOPPED: &str = "bot_live_hard_stopped";
    pub const SCENE_DRIFTED: &str = "live_scene_drifted";
    pub const CONFIRM_INVALID: &str = "bot_live_confirm_invalid";
    pub const NOT_ACTIVE: &str = "bot_live_not_active";
}

/// Collaborative execution mode for a Bot Live Co-Pilot session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveCoPilotMode {
    /// Observe, speak, and draw click-through guidance only; all desktop input is refused.
    Guide,
    /// Prefer non-focus-stealing background AX execution; politely yield to Watching on foreground human input.
    CoOp,
    /// Record human semantic AX actions + keyframes, then repeat or save to Bot memory on confirmation.
    Demonstrate,
}

impl BotLiveCoPilotMode {
    pub fn default_for_autonomy(preset: BotAutonomyPreset) -> Self {
        match preset {
            BotAutonomyPreset::Cautious => Self::Guide,
            BotAutonomyPreset::StandardEngineering | BotAutonomyPreset::HighAutonomy => Self::CoOp,
        }
    }

    pub fn allows_desktop_input(self) -> bool {
        matches!(self, Self::CoOp)
    }
}

/// Capture privacy boundary for outbound Live Co-Pilot visual frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveCaptureScope {
    /// Default: only the active observed window (strongest privacy default).
    #[default]
    ActiveWindow,
    /// Selected physical display (or primary display).
    Display,
    /// Vibex isolated virtual desktop (Xvfb on Linux, CreateDesktopW on Windows).
    VirtualDesktop,
}

/// Authoritative lifecycle phase of a Bot Live Co-Pilot session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveCoPilotPhase {
    Connecting,
    Listening,
    Watching,
    Acting,
    Guide,
    AwaitingConfirm,
    Paused,
    Stopped,
}

/// Backward-compatible projection of live co-pilot visual avatar states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveExpressionHint {
    Listening,
    Speaking,
    Watching,
    Confirming,
}

impl BotLiveExpressionHint {
    pub fn from_phase(phase: BotLiveCoPilotPhase, speaking: bool) -> Self {
        match phase {
            BotLiveCoPilotPhase::AwaitingConfirm => Self::Confirming,
            BotLiveCoPilotPhase::Watching => Self::Watching,
            _ if speaking => Self::Speaking,
            _ => Self::Listening,
        }
    }
}

/// Semantic gesture recognized from the owner's physical pointer / selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLivePointerGesture {
    Dwell,
    Click,
    CircleRegion,
    TextSelection,
}

/// Short-lived deictic pointer anchor grounded against `ComputerService`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeicticPointerContext {
    pub gesture: BotLivePointerGesture,
    pub captured_at_ms: i64,
    /// Logical desktop coordinates of pointer or region center.
    pub point: (f64, f64),
    /// Bounding box when gesture is `CircleRegion` or resolved AX element bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<ComputerRect>,
    /// Canonical app identity from `ComputerService` when resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    /// Short-lived AX element snapshot under cursor (stripped when `redacted == true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_ref: Option<String>,
    /// Bounded, redacted selection excerpt (max 512 chars; omitted when `redacted == true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_text_excerpt: Option<String>,
    /// True when the pointer hit a credential app or secure text field.
    #[serde(default)]
    pub redacted: bool,
}

impl DeicticPointerContext {
    /// Truncates a selection excerpt cleanly to [`BOT_LIVE_MAX_SELECTION_EXCERPT_CHARS`]
    /// and strips any sensitive content when `redacted` is set.
    pub fn sanitize(&mut self) {
        if self.redacted {
            self.ax_name = None;
            self.selected_text_excerpt = None;
            return;
        }
        if let Some(excerpt) = self.selected_text_excerpt.as_mut() {
            let trimmed = excerpt.trim();
            if trimmed.is_empty() {
                self.selected_text_excerpt = None;
            } else {
                let bounded: String = trimmed
                    .chars()
                    .take(BOT_LIVE_MAX_SELECTION_EXCERPT_CHARS)
                    .collect();
                *excerpt = bounded;
            }
        }
    }
}

/// Vendor-agnostic backend selection for the Bot's Live Cortex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotLiveBackendSelection {
    /// Reuses the Bot's own configured default Agent/Provider/Model Route runtime
    /// (zero extra model configuration) with optional STT inherited from global Speech settings.
    BotDefault {
        #[serde(default)]
        stt: BotLiveSttConfig,
    },
    /// Tier 1: single-connection native multimodal WebSocket (300–600 ms latency).
    NativeRealtime {
        /// Protocol family: `"openai_realtime_compat"` | `"gemini_live"` | `"qwen_omni_dashscope"` | `"mock"`.
        protocol: String,
        /// Optional saved Provider Profile ID (resolves API key + base URL through Vibex secrets).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_profile_id: Option<String>,
        /// Optional custom endpoint override (e.g. `ws://127.0.0.1:8099/v1/realtime` for local `vLLM-Omni`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint_url: Option<String>,
        model: String,
    },
    /// Tier 2: vendor-agnostic composed streaming reusing Vibex Model Gateway / Provider Profiles.
    Composed {
        /// Any vision-capable target routed through Model Gateway or saved Provider Profile.
        brain_source: BotLiveBrainSource,
        #[serde(default)]
        stt: BotLiveSttConfig,
        #[serde(default)]
        tts: BotLiveTtsConfig,
    },
}

/// Vision-capable brain model source for Tier 2 `ComposedStreamingBackend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum BotLiveBrainSource {
    Gateway {
        model: String,
    },
    Provider {
        provider_profile_id: String,
        model: String,
    },
}

/// Speech-to-text source for `BotDefault` and Tier 2 `ComposedStreamingBackend`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotLiveSttConfig {
    /// Speech-to-text disabled (text input and visual screen co-pilot only).
    #[default]
    Off,
    /// Built-in offline GGUF speech recognition via Vibex's isolated `transcribe.cpp`
    /// worker + Silero VAD (zero external service required).
    Builtin {
        model_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    /// Local loopback Whisper/ONNX server (`127.0.0.1` / `::1` only; refuses proxies & redirects).
    LocalLoopback {
        base_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    /// OpenAI-compatible `/v1/audio/transcriptions` or Provider-backed streaming STT.
    Provider {
        provider_profile_id: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
}

/// Text-to-speech output configuration for Tier 2 `ComposedStreamingBackend`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotLiveTtsConfig {
    #[default]
    Off,
    SystemNative {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
    },
    LocalLoopback {
        base_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
    },
    Provider {
        provider_profile_id: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
    },
}

/// Persisted per-Bot configuration for Live Co-Pilot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveCoPilotConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<BotLiveBackendSelection>,
    #[serde(default = "default_live_mode")]
    pub default_mode: BotLiveCoPilotMode,
    #[serde(default)]
    pub default_capture_scope: BotLiveCaptureScope,
    #[serde(default)]
    pub speak_replies: bool,
    #[serde(default = "default_true")]
    pub pointer_copilot_enabled: bool,
    /// Whether recent User & Bot messages appear as translucent floating
    /// subtitles beneath the collapsed SayGo companion pill. Default `true`.
    #[serde(default = "default_true")]
    pub show_subtitles: bool,
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_timeout_secs: u32,
    #[serde(default = "default_hotkey_toggle")]
    pub hotkey_toggle: String,
    #[serde(default = "default_hotkey_mute")]
    pub hotkey_mute: String,
    #[serde(default = "default_hotkey_circle_modifier")]
    pub hotkey_circle_modifier: String,
}

fn default_live_mode() -> BotLiveCoPilotMode {
    BotLiveCoPilotMode::CoOp
}

fn default_true() -> bool {
    true
}

fn default_idle_timeout_secs() -> u32 {
    BOT_LIVE_DEFAULT_IDLE_TIMEOUT_SECS
}

fn default_hotkey_toggle() -> String {
    "CmdOrCtrl+Shift+L".to_string()
}

fn default_hotkey_mute() -> String {
    "CmdOrCtrl+Shift+M".to_string()
}

fn default_hotkey_circle_modifier() -> String {
    "Alt".to_string()
}

impl Default for BotLiveCoPilotConfig {
    fn default() -> Self {
        Self::default_for_autonomy(BotAutonomyPreset::StandardEngineering)
    }
}

impl BotLiveCoPilotConfig {
    pub fn default_for_autonomy(preset: BotAutonomyPreset) -> Self {
        Self {
            backend: None,
            default_mode: BotLiveCoPilotMode::default_for_autonomy(preset),
            default_capture_scope: BotLiveCaptureScope::ActiveWindow,
            speak_replies: false,
            pointer_copilot_enabled: true,
            show_subtitles: true,
            idle_timeout_secs: BOT_LIVE_DEFAULT_IDLE_TIMEOUT_SECS,
            hotkey_toggle: default_hotkey_toggle(),
            hotkey_mute: default_hotkey_mute(),
            hotkey_circle_modifier: default_hotkey_circle_modifier(),
        }
    }

    pub fn clamped_idle_timeout_secs(&self) -> u32 {
        self.idle_timeout_secs.clamp(
            BOT_LIVE_MIN_IDLE_TIMEOUT_SECS,
            BOT_LIVE_MAX_IDLE_TIMEOUT_SECS,
        )
    }
}

/// Conservative graded capability indicator reported by runtime host probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveCapabilitySupport {
    Full,
    Degraded,
    #[default]
    Unavailable,
}

/// Honest cross-platform capability probe for Bot Live Co-Pilot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLivePlatformCapabilities {
    pub display_server: ComputerPlatform,
    pub audio_capture: BotLiveCapabilitySupport,
    pub audio_playback: BotLiveCapabilitySupport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cua_driver_version: Option<String>,
    pub cua_driver_meets_floor: bool,
    pub cua_persistent_transport: bool,
    pub cua_agent_cursor: bool,
    pub cua_diff_observation: bool,
    pub physical_input_monitor: BotLiveCapabilitySupport,
    pub click_through_overlay: BotLiveCapabilitySupport,
    pub capture_hud_exclusion: BotLiveCapabilitySupport,
    pub virtual_desktop_fallback: BotLiveCapabilitySupport,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Click-through Guide overlay primitive drawn in the Bot's `tile_color`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotLiveOverlayShape {
    Box {
        rect: ComputerRect,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Arrow {
        from: (f64, f64),
        to: (f64, f64),
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Step {
        index: u32,
        point: (f64, f64),
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Label {
        point: (f64, f64),
        text: String,
    },
}

/// Single-use anti-spoof confirmation request anchored to a desktop target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveConfirmRequest {
    pub request_id: String,
    pub summary: String,
    pub target_app: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bounds: Option<ComputerRect>,
    pub risk_class: ComputerRiskClass,
    pub expires_at_ms: i64,
    pub scene_generation: u64,
}

/// Provenance of a confirmation decision (synthetic sources are never accepted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveConfirmSource {
    PhysicalClick,
    PhysicalKeyboard,
    OwnerVoice,
}

/// Resolution submitted by the owner for a pending [`BotLiveConfirmRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveConfirmResolution {
    pub request_id: String,
    pub approved: bool,
    pub source: BotLiveConfirmSource,
    pub resolved_at_ms: i64,
}

/// Bounded, redacted summary archived into the Bot's home timeline on session end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveSummary {
    pub session_id: BotLiveSessionId,
    pub bot_id: BotId,
    pub mode: BotLiveCoPilotMode,
    pub capture_scope: BotLiveCaptureScope,
    pub duration_ms: u64,
    pub action_count: u32,
    pub bullets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_item_ids: Vec<BotItemId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_worker_sessions: Vec<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_journal_ids: Vec<String>,
    pub end_reason: String,
}

/// Request to start a Bot Live Co-Pilot session and claim the desktop write lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartBotLiveCoPilotRequest {
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<BotLiveCoPilotMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_scope: Option<BotLiveCaptureScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<BotLiveBackendSelection>,
    /// Optional inactivity timeout override (seconds, clamped to `30..=1800`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_timeout_secs: Option<u32>,
    /// Whether the Bot should speak replies aloud via TTS/audio output (default `true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speak_replies: Option<bool>,
    /// Whether human mouse dwell/click/circle pointer grounding & overlay compositing are enabled (default `true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_copilot_enabled: Option<bool>,
    /// When `true`, atomically ends and archives any currently active Bot's live session
    /// before claiming the desktop write lease for `bot_id`.
    #[serde(default)]
    pub force_handover: bool,
}

/// Encodes a [`BotLiveSummary`] into a compact JSON string stored inside a
/// `SystemNoticePayload` tagged with [`BOT_LIVE_SUMMARY_CORRELATION_PREFIX`].
pub fn encode_live_summary_notice(summary: &BotLiveSummary) -> String {
    serde_json::to_string(summary).unwrap_or_else(|_| {
        format!(
            "Bot SayGo session ended ({} actions): {}",
            summary.action_count,
            summary.bullets.join(" ")
        )
    })
}

/// Parses an archived [`BotLiveSummary`] from a Bot home-timeline `SystemNotice`
/// whose correlation ID carries [`BOT_LIVE_SUMMARY_CORRELATION_PREFIX`].
pub fn parse_live_summary_notice(
    correlation_id: Option<&str>,
    message: &str,
) -> Option<BotLiveSummary> {
    let corr = correlation_id?;
    if !corr.starts_with(BOT_LIVE_SUMMARY_CORRELATION_PREFIX) {
        return None;
    }
    serde_json::from_str::<BotLiveSummary>(message.trim()).ok()
}

/// Semantic kind of a recorded human step during `Demonstrate` ("show me") mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveDemoStepKind {
    Click,
    CircleRegion,
    KeyPress,
    Note,
}

/// One semantic, privacy-bounded step captured while the owner demonstrates a workflow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveDemoStep {
    /// 1-based step order inside the active demonstration recording.
    pub index: u32,
    pub kind: BotLiveDemoStepKind,
    pub captured_at_ms: i64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<ComputerRect>,
    /// True when the step touched a credential app or secure text field.
    #[serde(default)]
    pub redacted: bool,
}

impl BotLiveDemoStep {
    /// Strips any sensitive metadata when `redacted` is set and bounds summary length.
    pub fn sanitize(&mut self) {
        if self.redacted {
            self.ax_name = None;
            self.element_ref = None;
            self.summary = "[Redacted sensitive step]".to_string();
            return;
        }
        let trimmed = self.summary.trim();
        self.summary = trimmed.chars().take(180).collect();
    }
}

/// Authoritative snapshot of a `Demonstrate` ("show me") workflow recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveDemoRecording {
    pub recording_id: String,
    pub title: String,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<BotLiveDemoStep>,
    #[serde(default)]
    pub replay_running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_replay_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_memory_journal_id: Option<String>,
}

/// Authoritative snapshot of the active Bot Live Co-Pilot session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveCoPilotSnapshot {
    pub seq: u64,
    pub session_id: BotLiveSessionId,
    pub bot_id: BotId,
    pub bot_name: String,
    pub mode: BotLiveCoPilotMode,
    pub capture_scope: BotLiveCaptureScope,
    pub phase: BotLiveCoPilotPhase,
    pub expression_hint: BotLiveExpressionHint,
    pub speaking: bool,
    pub muted: bool,
    pub speak_replies: bool,
    /// True while the session's built-in offline speech recognition model is still
    /// downloading and installing before microphone recording begins.
    #[serde(default)]
    pub stt_model_downloading: bool,
    /// Optional download progress percentage (`0..=100`) while `stt_model_downloading` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_download_percent: Option<u8>,
    pub scene_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_pointer: Option<DeicticPointerContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_confirm: Option<BotLiveConfirmRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlay_shapes: Vec<BotLiveOverlayShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demo_recording: Option<BotLiveDemoRecording>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_worker_sessions: Vec<VibexSessionId>,
    /// Desktop computer-use session ID owned by this live co-pilot session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_session_id: Option<ComputerSessionId>,
    /// Ephemeral ACP agent session ID backing `BotDefault` live turns, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral_agent_session_id: Option<VibexSessionId>,
    pub capabilities: BotLivePlatformCapabilities,
    pub started_at_ms: i64,
    pub last_activity_at_ms: i64,
}

/// Role of a live transcript delta line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotLiveTranscriptRole {
    User,
    Bot,
    System,
}

/// Bounded JSON event stream emitted by `DesktopRuntime` (never carries raw audio).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveCoPilotEvent {
    pub seq: u64,
    pub session_id: BotLiveSessionId,
    pub bot_id: BotId,
    pub timestamp_ms: i64,
    pub kind: BotLiveCoPilotEventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotLiveCoPilotEventKind {
    PhaseChanged {
        phase: BotLiveCoPilotPhase,
        expression_hint: BotLiveExpressionHint,
        scene_generation: u64,
    },
    TranscriptDelta {
        role: BotLiveTranscriptRole,
        text: String,
        is_final: bool,
    },
    PointerAnchorUpdated {
        context: DeicticPointerContext,
    },
    CircleModifierChanged {
        active: bool,
    },
    CircleDragPreview {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<ComputerRect>,
    },
    OverlayShapesUpdated {
        shapes: Vec<BotLiveOverlayShape>,
    },
    ConfirmRequested {
        request: BotLiveConfirmRequest,
    },
    ConfirmResolved {
        resolution: BotLiveConfirmResolution,
    },
    WorkerStatusLinked {
        worker_session_id: VibexSessionId,
        summary: String,
    },
    CapabilitiesDegraded {
        reason: String,
        capabilities: BotLivePlatformCapabilities,
    },
    CaptureScopeChanged {
        capture_scope: BotLiveCaptureScope,
    },
    DemoRecordingUpdated {
        recording: Option<BotLiveDemoRecording>,
    },
    SttModelDownloadStateChanged {
        downloading: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        percent: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    SessionEnded {
        summary: BotLiveSummary,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_match_autonomy_preset_and_clamp_idle_timeout() {
        let cautious = BotLiveCoPilotConfig::default_for_autonomy(BotAutonomyPreset::Cautious);
        assert_eq!(cautious.default_mode, BotLiveCoPilotMode::Guide);
        assert_eq!(
            cautious.default_capture_scope,
            BotLiveCaptureScope::ActiveWindow
        );

        let mut standard =
            BotLiveCoPilotConfig::default_for_autonomy(BotAutonomyPreset::StandardEngineering);
        assert_eq!(standard.default_mode, BotLiveCoPilotMode::CoOp);
        standard.idle_timeout_secs = 5;
        assert_eq!(
            standard.clamped_idle_timeout_secs(),
            BOT_LIVE_MIN_IDLE_TIMEOUT_SECS
        );
        standard.idle_timeout_secs = 99_999;
        assert_eq!(
            standard.clamped_idle_timeout_secs(),
            BOT_LIVE_MAX_IDLE_TIMEOUT_SECS
        );
    }

    #[test]
    fn deictic_pointer_context_sanitizes_redacted_and_long_excerpts() {
        let mut normal = DeicticPointerContext {
            gesture: BotLivePointerGesture::TextSelection,
            captured_at_ms: 100,
            point: (10.0, 20.0),
            bounds: None,
            app_id: Some("editor".to_string()),
            window_id: Some("1".to_string()),
            ax_role: Some("TextArea".to_string()),
            ax_name: Some("main.rs".to_string()),
            element_ref: Some("e1:0".to_string()),
            selected_text_excerpt: Some("x".repeat(800)),
            redacted: false,
        };
        normal.sanitize();
        assert_eq!(
            normal.selected_text_excerpt.as_deref().map(str::len),
            Some(BOT_LIVE_MAX_SELECTION_EXCERPT_CHARS)
        );

        let mut secret = normal.clone();
        secret.redacted = true;
        secret.sanitize();
        assert!(secret.ax_name.is_none());
        assert!(secret.selected_text_excerpt.is_none());
    }

    #[test]
    fn backend_selection_round_trips_both_native_and_composed_tiers() {
        let native = BotLiveBackendSelection::NativeRealtime {
            protocol: "openai_realtime_compat".to_string(),
            provider_profile_id: None,
            endpoint_url: Some("ws://127.0.0.1:8099/v1/realtime".to_string()),
            model: "MiniCPM-o-4.5".to_string(),
        };
        let encoded = serde_json::to_string(&native).unwrap();
        assert_eq!(
            serde_json::from_str::<BotLiveBackendSelection>(&encoded).unwrap(),
            native
        );

        let bot_default = BotLiveBackendSelection::BotDefault {
            stt: BotLiveSttConfig::Off,
        };
        let encoded_d = serde_json::to_string(&bot_default).unwrap();
        assert_eq!(
            serde_json::from_str::<BotLiveBackendSelection>(&encoded_d).unwrap(),
            bot_default
        );

        let composed = BotLiveBackendSelection::Composed {
            brain_source: BotLiveBrainSource::Gateway {
                model: "group/vision/claude-sonnet".to_string(),
            },
            stt: BotLiveSttConfig::LocalLoopback {
                base_url: "http://127.0.0.1:8178".to_string(),
                language: Some("zh".to_string()),
            },
            tts: BotLiveTtsConfig::Off,
        };
        let encoded_c = serde_json::to_string(&composed).unwrap();
        assert_eq!(
            serde_json::from_str::<BotLiveBackendSelection>(&encoded_c).unwrap(),
            composed
        );
    }

    #[test]
    fn demo_step_redaction_and_recording_round_trip() {
        let mut sensitive = BotLiveDemoStep {
            index: 1,
            kind: BotLiveDemoStepKind::Click,
            captured_at_ms: 100,
            summary: "Click password field".to_string(),
            app_id: Some("1password".to_string()),
            window_id: Some("w1".to_string()),
            ax_role: Some("SecureTextField".to_string()),
            ax_name: Some("Master Password".to_string()),
            element_ref: Some("e1:9".to_string()),
            point: Some((120.0, 200.0)),
            bounds: None,
            redacted: true,
        };
        sensitive.sanitize();
        assert!(sensitive.ax_name.is_none());
        assert!(sensitive.element_ref.is_none());
        assert_eq!(sensitive.summary, "[Redacted sensitive step]");

        let recording = BotLiveDemoRecording {
            recording_id: "demo_1".to_string(),
            title: "Deploy flow".to_string(),
            started_at_ms: 100,
            updated_at_ms: 200,
            steps: vec![sensitive],
            replay_running: false,
            last_replay_summary: None,
            saved_memory_journal_id: None,
        };
        let json = serde_json::to_string(&recording).unwrap();
        assert_eq!(
            serde_json::from_str::<BotLiveDemoRecording>(&json).unwrap(),
            recording
        );

        let summary = BotLiveSummary {
            session_id: BotLiveSessionId::new(),
            bot_id: BotId::new(),
            mode: BotLiveCoPilotMode::CoOp,
            capture_scope: BotLiveCaptureScope::ActiveWindow,
            duration_ms: 95_000,
            action_count: 4,
            bullets: vec!["Submitted deploy checklist".to_string()],
            created_item_ids: Vec::new(),
            linked_worker_sessions: Vec::new(),
            memory_journal_ids: vec!["mem_1".to_string()],
            end_reason: "owner_closed".to_string(),
        };
        let encoded = encode_live_summary_notice(&summary);
        let corr = format!(
            "{BOT_LIVE_SUMMARY_CORRELATION_PREFIX}{}",
            summary.session_id.as_str()
        );
        assert_eq!(
            parse_live_summary_notice(Some(&corr), &encoded),
            Some(summary)
        );
        assert!(parse_live_summary_notice(Some("other:1"), &encoded).is_none());
    }
}
