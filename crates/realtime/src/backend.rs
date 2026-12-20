//! Vendor-agnostic `LiveCortexBackend` abstraction shared by Tier 1 native
//! multimodal WebSocket backends and Tier 2 composed Model Gateway streaming.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;
use vibex_core::ComputerRect;

use crate::error::RealtimeResult;

/// Architectural latency/capability tier of a [`LiveCortexBackend`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveCortexTier {
    /// Single-connection native multimodal WebSocket (OpenAI-compatible / local Omni, Gemini Live, Qwen-Omni).
    NativeFullDuplex,
    /// Vendor-agnostic local VAD + pluggable STT + Vibex Model Gateway / Provider vision model + optional TTS.
    ComposedStreaming,
}

/// Provider-neutral tool declaration supplied to the Live Cortex at session setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// One tool invocation requested by the Live Cortex.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
}

/// Result returned to the Live Cortex after `LiveToolBridge` finishes a call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveToolResult {
    pub call_id: String,
    pub name: String,
    pub output: Value,
    pub is_error: bool,
}

/// Usage counters reported by a realtime turn or session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveCortexUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub audio_input_tokens: Option<u64>,
    pub audio_output_tokens: Option<u64>,
}

/// Encoded JPEG frame emitted by `FrameScheduler` / `PointerCompositor`.
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedVisualFrame {
    pub jpeg_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub captured_at_ms: i64,
    /// Content hash / fingerprint used for scene-drift detection.
    pub fingerprint: u64,
    /// Optional crop region in logical desktop coordinates when sending a circled high-res crop.
    pub crop_bounds: Option<ComputerRect>,
}

/// Session initialization parameters passed once to [`LiveCortexBackend::start`].
#[derive(Debug, Clone)]
pub struct LiveCortexInit {
    pub instructions: String,
    pub tools: Vec<LiveToolDef>,
    pub voice: Option<String>,
    pub speak_replies: bool,
    pub language_hint: Option<String>,
}

/// Unified inbound event stream emitted identically by Tier 1 and Tier 2 backends.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveCortexEvent {
    SpeechStarted,
    InputTranscriptDelta {
        text: String,
        is_final: bool,
    },
    OutputTextDelta {
        text: String,
        is_final: bool,
    },
    AudioOut24k(Vec<i16>),
    ToolCalls(Vec<LiveToolCall>),
    ToolCallsCancelled {
        call_ids: Vec<String>,
    },
    Interrupted,
    TurnComplete,
    Usage(LiveCortexUsage),
    SessionRotating {
        reason: String,
    },
    Error {
        code: String,
        message: String,
        fatal: bool,
    },
}

/// Bounded receiver of [`LiveCortexEvent`]s produced by a running backend.
pub struct LiveCortexEventStream {
    rx: mpsc::Receiver<LiveCortexEvent>,
}

impl LiveCortexEventStream {
    pub fn new(rx: mpsc::Receiver<LiveCortexEvent>) -> Self {
        Self { rx }
    }

    pub async fn recv(&mut self) -> Option<LiveCortexEvent> {
        self.rx.recv().await
    }

    pub fn try_recv(&mut self) -> Result<LiveCortexEvent, mpsc::error::TryRecvError> {
        self.rx.try_recv()
    }
}

/// Uniform backend-neutral Live Cortex contract.
///
/// Upper orchestration (`FloorController`, `DeicticPointerTracker`, `LiveToolBridge`,
/// and `BotLiveCoPilotRuntime`) interacts exclusively with this trait so no vendor
/// assumptions leak out of `crates/realtime`.
#[async_trait]
pub trait LiveCortexBackend: Send + Sync {
    fn tier(&self) -> LiveCortexTier;

    async fn start(&mut self, init: LiveCortexInit) -> RealtimeResult<LiveCortexEventStream>;

    async fn send_audio_16k(&mut self, pcm: Vec<i16>) -> RealtimeResult<()>;

    async fn send_frame(&mut self, frame: EncodedVisualFrame) -> RealtimeResult<()>;

    async fn send_text(&mut self, text: String) -> RealtimeResult<()>;

    async fn send_tool_results(&mut self, results: Vec<LiveToolResult>) -> RealtimeResult<()>;

    async fn interrupt(&mut self) -> RealtimeResult<()>;

    async fn close(&mut self) -> RealtimeResult<()>;
}
