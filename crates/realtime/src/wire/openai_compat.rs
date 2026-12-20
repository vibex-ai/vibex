//! Universal OpenAI-Compatible Realtime WebSocket wire adapter (`/v1/realtime`).
//!
//! Serves OpenAI `gpt-realtime-*`, OpenAI-compatible cloud gateways/relays,
//! xAI Grok Voice, and **self-hosted open-weight Omni servers** (such as
//! `vLLM-Omni` / `SGLang-Omni` serving `MiniCPM-o 4.5` or open-weight `Qwen-Omni`)
//! with configurable `endpoint_url`, `model`, and optional bearer authentication.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::backend::{LiveCortexEvent, LiveCortexInit, LiveCortexUsage, LiveToolCall};
use crate::error::RealtimeResult;
use crate::wire::{
    RealtimeAudioPolicy, RealtimeOutbound, RealtimeWire, WireDecodeOutcome, decode_pcm16_b64,
    encode_jpeg_b64, encode_pcm16_b64,
};

#[derive(Debug, Default)]
struct PendingFunctionCall {
    name: String,
    args_buf: String,
}

/// Wire codec for standard OpenAI-Compatible `/v1/realtime` WebSockets.
#[derive(Debug)]
pub struct OpenAiCompatRealtimeWire {
    model: String,
    pending_calls: HashMap<String, PendingFunctionCall>,
}

impl OpenAiCompatRealtimeWire {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            pending_calls: HashMap::new(),
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }
}

impl RealtimeWire for OpenAiCompatRealtimeWire {
    fn protocol_id(&self) -> &'static str {
        "openai_realtime_compat"
    }

    fn audio_policy(&self) -> RealtimeAudioPolicy {
        RealtimeAudioPolicy {
            capture_sample_rate_hz: 16_000,
            playback_sample_rate_hz: 24_000,
            require_audio_before_image: false,
            max_frame_edge_px: 1_280,
            jpeg_quality: 76,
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
            "output_audio_format": "pcm16",
            "input_audio_transcription": { "model": "whisper-1" },
            "turn_detection": {
                "type": "server_vad",
                "interrupt_response": true,
            },
            "tools": tools,
            "tool_choice": "auto",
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
                vec![json!({
                    "type": "input_audio_buffer.append",
                    "audio": encode_pcm16_b64(&pcm),
                })]
            }
            RealtimeOutbound::Frame(frame) => {
                let data_url = format!(
                    "data:image/jpeg;base64,{}",
                    encode_jpeg_b64(&frame.jpeg_bytes)
                );
                vec![json!({
                    "type": "conversation.item.create",
                    "item": {
                        "type": "message",
                        "role": "user",
                        "content": [{
                            "type": "input_image",
                            "image_url": data_url,
                        }],
                    },
                })]
            }
            RealtimeOutbound::Text(text) => {
                vec![
                    json!({
                        "type": "conversation.item.create",
                        "item": {
                            "type": "message",
                            "role": "user",
                            "content": [{
                                "type": "input_text",
                                "text": text,
                            }],
                        },
                    }),
                    json!({
                        "type": "response.create",
                    }),
                ]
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
                frames.push(json!({
                    "type": "response.create",
                }));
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
            "conversation.item.input_audio_transcription.delta" => {
                if let Some(delta) = frame.get("delta").and_then(Value::as_str) {
                    out.push(WireDecodeOutcome::Event(
                        LiveCortexEvent::InputTranscriptDelta {
                            text: delta.to_string(),
                            is_final: false,
                        },
                    ));
                }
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
            "response.audio_transcript.delta"
            | "response.output_audio_transcript.delta"
            | "response.text.delta"
            | "response.output_text.delta" => {
                if let Some(delta) = frame.get("delta").and_then(Value::as_str) {
                    out.push(WireDecodeOutcome::Event(LiveCortexEvent::OutputTextDelta {
                        text: delta.to_string(),
                        is_final: false,
                    }));
                }
            }
            "response.audio_transcript.done"
            | "response.output_audio_transcript.done"
            | "response.text.done"
            | "response.output_text.done" => {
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
            "response.audio.delta" | "response.output_audio.delta" => {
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
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    self.pending_calls.insert(
                        call_id.to_string(),
                        PendingFunctionCall {
                            name,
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
            "response.cancelled" => {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::Interrupted));
            }
            "response.done" => {
                if let Some(usage) = frame.get("response").and_then(|r| r.get("usage")) {
                    out.push(WireDecodeOutcome::Event(LiveCortexEvent::Usage(
                        LiveCortexUsage {
                            input_tokens: usage.get("input_tokens").and_then(Value::as_u64),
                            output_tokens: usage.get("output_tokens").and_then(Value::as_u64),
                            audio_input_tokens: usage
                                .get("input_token_details")
                                .and_then(|d| d.get("audio_tokens"))
                                .and_then(Value::as_u64),
                            audio_output_tokens: usage
                                .get("output_token_details")
                                .and_then(|d| d.get("audio_tokens"))
                                .and_then(Value::as_u64),
                        },
                    )));
                }
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::TurnComplete));
            }
            "error" => {
                let err = frame.get("error").unwrap_or(&frame);
                let code = err
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("realtime_upstream_error")
                    .to_string();
                let message = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("realtime upstream returned an error")
                    .to_string();
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::Error {
                    code,
                    message,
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
