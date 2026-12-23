//! Documented multimodal WebSocket wire adapters for Tier 1 [`crate::NativeRealtimeBackend`].

pub mod gemini_live;
pub mod mock;
pub mod openai_compat;
pub mod qwen_omni;

use base64::Engine as _;
use serde_json::Value;

use crate::backend::{EncodedVisualFrame, LiveCortexEvent, LiveCortexInit, LiveToolResult};
use crate::error::RealtimeResult;

pub use gemini_live::GeminiLiveWire;
pub use mock::{MockLiveCortexBackend, MockScriptedStep, MockWire};
pub use openai_compat::OpenAiCompatRealtimeWire;
pub use qwen_omni::QwenOmniRealtimeWire;

/// Audio & frame policy advertised by a specific [`RealtimeWire`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RealtimeAudioPolicy {
    pub capture_sample_rate_hz: u32,
    pub playback_sample_rate_hz: u32,
    /// When `true` (e.g. DashScope Qwen-Omni-Realtime), outbound video frames
    /// MUST wait until at least one audio frame has been sent on the socket.
    pub require_audio_before_image: bool,
    pub max_frame_edge_px: u32,
    pub jpeg_quality: u8,
}

impl Default for RealtimeAudioPolicy {
    fn default() -> Self {
        Self {
            capture_sample_rate_hz: 16_000,
            playback_sample_rate_hz: 24_000,
            require_audio_before_image: false,
            max_frame_edge_px: 1_280,
            jpeg_quality: 76,
        }
    }
}

/// Outbound logical action translated by a [`RealtimeWire`] into protocol JSON frames.
#[derive(Debug, Clone)]
pub enum RealtimeOutbound {
    Audio16k(Vec<i16>),
    Frame(EncodedVisualFrame),
    Text(String),
    ToolResults(Vec<LiveToolResult>),
    Interrupt { response_id: Option<String> },
}

/// Decoded inbound message from a [`RealtimeWire`].
#[derive(Debug, Clone, PartialEq)]
pub enum WireDecodeOutcome {
    /// Setup handshake acknowledged by the upstream server.
    SetupComplete,
    /// Protocol event forwarded to the unified `LiveCortexEvent` stream.
    Event(LiveCortexEvent),
    /// Active response identifier tracked for explicit cancellation.
    ResponseStarted(String),
}

/// Protocol codec implemented by each native full-duplex WebSocket vendor adapter.
pub trait RealtimeWire: Send + Sync {
    /// Human-readable protocol identifier (e.g. `"openai_realtime_compat"`).
    fn protocol_id(&self) -> &'static str;

    /// Audio and frame constraints for this wire.
    fn audio_policy(&self) -> RealtimeAudioPolicy {
        RealtimeAudioPolicy::default()
    }

    /// Initial JSON frames sent immediately after WebSocket connect to configure
    /// instructions, voice, modalities, and tool declarations.
    fn setup_messages(&mut self, init: &LiveCortexInit) -> Vec<Value>;

    /// Whether [`crate::NativeRealtimeBackend`] should wait for a
    /// [`WireDecodeOutcome::SetupComplete`] frame before emitting `start()` success.
    fn expects_setup_ack(&self) -> bool {
        true
    }

    /// Encodes one outbound audio/video/text/tool message into zero or more JSON frames.
    fn encode(&mut self, outbound: RealtimeOutbound) -> Vec<Value>;

    /// Decodes one inbound JSON frame from the server into zero or more outcomes.
    fn decode(&mut self, frame: Value) -> RealtimeResult<Vec<WireDecodeOutcome>>;

    /// Builds an optional explicit response cancellation frame for barge-in.
    fn cancel_response(&self, response_id: Option<&str>) -> Option<Value>;

    /// Returns `true` when this wire currently holds a server-issued session
    /// resumption handle that will be sent inside `setup_messages` on reconnect
    /// so the server restores prior conversation state automatically.
    fn has_resumption_handle(&self) -> bool {
        false
    }

    /// Clears any cached session resumption handle so a retry can fall back
    /// cleanly to a fresh session if the server rejects an expired handle.
    fn clear_resumption_handle(&mut self) {}
}

/// Encodes mono PCM16LE samples into standard base64.
pub(crate) fn encode_pcm16_b64(samples: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decodes standard base64 mono PCM16LE audio into `Vec<i16>`.
pub(crate) fn decode_pcm16_b64(encoded: &str) -> Vec<i16> {
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return Vec::new();
    };
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| i16::from_le_bytes(chunk))
        .collect()
}

/// Encodes raw JPEG bytes into standard base64.
pub(crate) fn encode_jpeg_b64(jpeg_bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(jpeg_bytes)
}
