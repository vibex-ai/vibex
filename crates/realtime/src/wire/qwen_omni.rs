//! DashScope Qwen-Omni-Realtime WebSocket wire adapter (`/api-ws/v1/realtime`).
//!
//! Enforces DashScope's **audio-before-image** ordering invariant: any video
//! frame arriving before the first audio chunk is buffered (keeping only the
//! latest frame) and automatically flushed right after the first audio packet.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::backend::{EncodedVisualFrame, LiveCortexEvent, LiveCortexInit, LiveToolCall};
use crate::error::RealtimeResult;
use crate::wire::{
    RealtimeAudioPolicy, RealtimeOutbound, RealtimeWire, WireDecodeOutcome, decode_pcm16_b64,
    encode_jpeg_b64, encode_pcm16_b64,
};

#[derive(Debug, Default)]
struct PendingCall {
    name: String,
    args_buf: String,
}

#[derive(Debug)]
pub struct QwenOmniRealtimeWire {
    model: String,
    audio_sent: bool,
    deferred_frame: Option<EncodedVisualFrame>,
    pending_calls: HashMap<String, PendingCall>,
}

impl QwenOmniRealtimeWire {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            audio_sent: false,
            deferred_frame: None,
            pending_calls: HashMap::new(),
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    fn encode_image_frame(frame: &EncodedVisualFrame) -> Value {
        json!({
            "type": "input_image_buffer.append",
            "image": encode_jpeg_b64(&frame.jpeg_bytes),
        })
    }
}

impl RealtimeWire for QwenOmniRealtimeWire {
    fn protocol_id(&self) -> &'static str {
        "qwen_omni_dashscope"
    }

    fn audio_policy(&self) -> RealtimeAudioPolicy {
        RealtimeAudioPolicy {
            capture_sample_rate_hz: 16_000,
            playback_sample_rate_hz: 24_000,
            require_audio_before_image: true,
            max_frame_edge_px: 1_280,
            jpeg_quality: 74,
        }
    }

    fn setup_messages(&mut self, init: &LiveCortexInit) -> Vec<Value> {
        let modalities = if init.speak_replies {
            json!(["text", "audio"])
        } else {
            json!(["text"])
        };
        let tools: Vec<Value> = init
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                })
            })
            .collect();

        let mut session = json!({
            "modalities": modalities,
            "instructions": init.instructions,
            "input_audio_format": "pcm16",
            "output_audio_format": "pcm24",
            "turn_detection": {
                "type": "server_vad",
                "threshold": 0.5,
                "silence_duration_ms": 600,
            },
            "tools": tools,
        });
        if let Some(voice) = init
            .voice
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            session["voice"] = json!(voice);
        }

        vec![json!({
            "type": "session.update",
            "session": session,
        })]
    }

    fn encode(&mut self, outbound: RealtimeOutbound) -> Vec<Value> {
        match outbound {
            RealtimeOutbound::Audio16k(pcm) => {
                if pcm.is_empty() {
                    return Vec::new();
                }
                let mut frames = vec![json!({
                    "type": "input_audio_buffer.append",
                    "audio": encode_pcm16_b64(&pcm),
                })];
                if !self.audio_sent {
                    self.audio_sent = true;
                    if let Some(pending) = self.deferred_frame.take() {
                        frames.push(Self::encode_image_frame(&pending));
                    }
                }
                frames
            }
            RealtimeOutbound::Frame(frame) => {
                if !self.audio_sent {
                    // Preserve DashScope's strict audio-before-image ordering invariant.
                    self.deferred_frame = Some(frame);
                    return Vec::new();
                }
                vec![Self::encode_image_frame(&frame)]
            }
            RealtimeOutbound::Text(text) => {
                let mut frames = Vec::new();
                // If user sends a text prompt before any microphone packet,
                // emit a minimal 20 ms silence audio chunk first if a frame is waiting.
                if !self.audio_sent
                    && let Some(pending) = self.deferred_frame.take()
                {
                    self.audio_sent = true;
                    frames.push(json!({
                        "type": "input_audio_buffer.append",
                        "audio": encode_pcm16_b64(&vec![0i16; 320]),
                    }));
                    frames.push(Self::encode_image_frame(&pending));
                }
                frames.push(json!({
                    "type": "conversation.item.create",
                    "item": {
                        "type": "message",
                        "role": "user",
                        "content": [{
                            "type": "input_text",
                            "text": text,
                        }],
                    },
                }));
                frames.push(json!({ "type": "response.create" }));
                frames
            }
            RealtimeOutbound::ToolResults(results) => {
                let mut frames = Vec::with_capacity(results.len() + 1);
                for result in results {
                    let payload = serde_json::to_string(&json!({
                        "ok": !result.is_error,
                        "output": result.output,
                    }))
                    .unwrap_or_else(|_| "{}".to_string());
                    frames.push(json!({
                        "type": "conversation.item.create",
                        "item": {
                            "type": "function_call_output",
                            "call_id": result.call_id,
                            "output": payload,
                        },
                    }));
                }
                frames.push(json!({ "type": "response.create" }));
                frames
            }
            RealtimeOutbound::Interrupt { response_id } => self
                .cancel_response(response_id.as_deref())
                .into_iter()
                .collect(),
        }
    }

    fn decode(&mut self, frame: Value) -> RealtimeResult<Vec<WireDecodeOutcome>> {
        let Some(event_type) = frame.get("type").and_then(Value::as_str) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        match event_type {
            "session.created" | "session.updated" => {
                out.push(WireDecodeOutcome::SetupComplete);
            }
            "response.created" => {
                if let Some(id) = frame
                    .get("response")
                    .and_then(|r| r.get("id"))
                    .and_then(Value::as_str)
                {
                    out.push(WireDecodeOutcome::ResponseStarted(id.to_string()));
                }
            }
            "input_audio_buffer.speech_started" => {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::SpeechStarted));
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::Interrupted));
            }
            "conversation.item.input_audio_transcription.completed" => {
                if let Some(transcript) = frame.get("transcript").and_then(Value::as_str) {
                    out.push(WireDecodeOutcome::Event(
                        LiveCortexEvent::InputTranscriptDelta {
                            text: transcript.to_string(),
                            is_final: true,
                        },
                    ));
                }
            }
            "response.audio_transcript.delta" | "response.text.delta" => {
                if let Some(delta) = frame.get("delta").and_then(Value::as_str) {
                    out.push(WireDecodeOutcome::Event(LiveCortexEvent::OutputTextDelta {
                        text: delta.to_string(),
                        is_final: false,
                    }));
                }
            }
            "response.audio_transcript.done" | "response.text.done" => {
                if let Some(text) = frame
                    .get("transcript")
                    .or_else(|| frame.get("text"))
                    .and_then(Value::as_str)
                {
                    out.push(WireDecodeOutcome::Event(LiveCortexEvent::OutputTextDelta {
                        text: text.to_string(),
                        is_final: true,
                    }));
                }
            }
            "response.audio.delta" => {
                if let Some(delta) = frame.get("delta").and_then(Value::as_str) {
                    let pcm = decode_pcm16_b64(delta);
                    if !pcm.is_empty() {
                        out.push(WireDecodeOutcome::Event(LiveCortexEvent::AudioOut24k(pcm)));
                    }
                }
            }
            "response.output_item.added" => {
                if let Some(item) = frame.get("item")
                    && item.get("type").and_then(Value::as_str) == Some("function_call")
                    && let Some(call_id) = item.get("call_id").and_then(Value::as_str)
                {
                    self.pending_calls.insert(
                        call_id.to_string(),
                        PendingCall {
                            name: item
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            args_buf: String::new(),
                        },
                    );
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(call_id) = frame.get("call_id").and_then(Value::as_str)
                    && let Some(delta) = frame.get("delta").and_then(Value::as_str)
                {
                    self.pending_calls
                        .entry(call_id.to_string())
                        .or_default()
                        .args_buf
                        .push_str(delta);
                }
            }
            "response.function_call_arguments.done" => {
                if let Some(call_id) = frame.get("call_id").and_then(Value::as_str) {
                    let pending = self.pending_calls.remove(call_id).unwrap_or_default();
                    let name = frame
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .filter(|n| !n.is_empty())
                        .unwrap_or(pending.name);
                    let raw_args = frame
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or(&pending.args_buf);
                    let arguments =
                        serde_json::from_str::<Value>(raw_args).unwrap_or_else(|_| json!({}));
                    if !name.is_empty() {
                        out.push(WireDecodeOutcome::Event(LiveCortexEvent::ToolCalls(vec![
                            LiveToolCall {
                                call_id: call_id.to_string(),
                                name,
                                arguments,
                            },
                        ])));
                    }
                }
            }
            "response.done" => {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::TurnComplete));
            }
            "error" => {
                let err = frame.get("error").unwrap_or(&frame);
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::Error {
                    code: err
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("qwen_omni_error")
                        .to_string(),
                    message: err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Qwen-Omni realtime error")
                        .to_string(),
                    fatal: false,
                }));
            }
            _ => {}
        }
        Ok(out)
    }

    fn cancel_response(&self, response_id: Option<&str>) -> Option<Value> {
        let mut msg = json!({ "type": "response.cancel" });
        if let Some(id) = response_id {
            msg["response_id"] = json!(id);
        }
        Some(msg)
    }
}
