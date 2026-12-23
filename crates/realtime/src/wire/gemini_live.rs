//! Gemini Live (`BidiGenerateContent`) multimodal WebSocket wire adapter.
//!
//! Supports `setup` + `setupComplete` (with `contextWindowCompression` sliding
//! window and `sessionResumption` handles), 16 kHz PCM16 audio & JPEG video via
//! `realtimeInput`, `inputTranscription` / `outputTranscription`,
//! `serverContent.interrupted` barge-in, `toolCall` / `toolCallCancellation` /
//! `toolResponse`, `sessionResumptionUpdate`, and `goAway` graceful session rotation.

use serde_json::{Value, json};
use vibex_core::DEFAULT_GEMINI_LIVE_MODEL;

use crate::backend::{LiveCortexEvent, LiveCortexInit, LiveCortexUsage, LiveToolCall};
use crate::error::RealtimeResult;
use crate::wire::{
    RealtimeAudioPolicy, RealtimeOutbound, RealtimeWire, WireDecodeOutcome, decode_pcm16_b64,
    encode_jpeg_b64, encode_pcm16_b64,
};

#[derive(Debug)]
pub struct GeminiLiveWire {
    model: String,
    resumption_handle: Option<String>,
}

impl GeminiLiveWire {
    pub fn new(model: impl Into<String>) -> Self {
        let model = model.into();
        let normalized = if model.trim().is_empty() {
            DEFAULT_GEMINI_LIVE_MODEL.to_string()
        } else {
            model
        };
        Self {
            model: normalized,
            resumption_handle: None,
        }
    }

    /// Latest server-issued session resumption handle, if any.
    pub fn resumption_handle(&self) -> Option<&str> {
        self.resumption_handle.as_deref()
    }

    fn normalized_model_path(&self) -> String {
        if self.model.starts_with("models/") {
            self.model.clone()
        } else {
            format!("models/{}", self.model)
        }
    }
}

impl RealtimeWire for GeminiLiveWire {
    fn protocol_id(&self) -> &'static str {
        "gemini_live"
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
            json!(["AUDIO"])
        } else {
            json!(["TEXT"])
        };
        let mut generation_config = json!({
            "responseModalities": modalities,
        });
        if let Some(voice) = init
            .voice
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            generation_config["speechConfig"] = json!({
                "voiceConfig": {
                    "prebuiltVoiceConfig": {
                        "voiceName": voice,
                    }
                }
            });
        }

        let function_declarations: Vec<Value> = init
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                })
            })
            .collect();

        let session_resumption = match self.resumption_handle.as_deref() {
            Some(handle) if !handle.is_empty() => json!({ "handle": handle }),
            _ => json!({}),
        };

        let mut setup = json!({
            "model": self.normalized_model_path(),
            "generationConfig": generation_config,
            "systemInstruction": {
                "parts": [{ "text": init.instructions }]
            },
            "inputAudioTranscription": {},
            "outputAudioTranscription": {},
            "contextWindowCompression": {
                "slidingWindow": {},
            },
            "sessionResumption": session_resumption,
        });
        if !function_declarations.is_empty() {
            setup["tools"] = json!([{
                "functionDeclarations": function_declarations,
            }]);
        }

        vec![json!({ "setup": setup })]
    }

    fn encode(&mut self, outbound: RealtimeOutbound) -> Vec<Value> {
        match outbound {
            RealtimeOutbound::Audio16k(pcm) => {
                if pcm.is_empty() {
                    return Vec::new();
                }
                vec![json!({
                    "realtimeInput": {
                        "audio": {
                            "mimeType": "audio/pcm;rate=16000",
                            "data": encode_pcm16_b64(&pcm),
                        }
                    }
                })]
            }
            RealtimeOutbound::Frame(frame) => {
                vec![json!({
                    "realtimeInput": {
                        "video": {
                            "mimeType": "image/jpeg",
                            "data": encode_jpeg_b64(&frame.jpeg_bytes),
                        }
                    }
                })]
            }
            RealtimeOutbound::Text(text) => {
                vec![json!({
                    "clientContent": {
                        "turns": [{
                            "role": "user",
                            "parts": [{ "text": text }],
                        }],
                        "turnComplete": true,
                    }
                })]
            }
            RealtimeOutbound::ToolResults(results) => {
                let responses: Vec<Value> = results
                    .into_iter()
                    .map(|res| {
                        json!({
                            "id": res.call_id,
                            "name": res.name,
                            "response": {
                                "ok": !res.is_error,
                                "result": res.output,
                            },
                        })
                    })
                    .collect();
                vec![json!({
                    "toolResponse": {
                        "functionResponses": responses,
                    }
                })]
            }
            RealtimeOutbound::Interrupt { .. } => {
                // Gemini Live interrupts naturally on client audio/activity; sending
                // an empty activityStart marker signals explicit local barge-in.
                vec![json!({
                    "realtimeInput": {
                        "activityStart": {}
                    }
                })]
            }
        }
    }

    fn decode(&mut self, frame: Value) -> RealtimeResult<Vec<WireDecodeOutcome>> {
        let mut out = Vec::new();

        if frame.get("setupComplete").is_some() {
            out.push(WireDecodeOutcome::SetupComplete);
        }

        if let Some(update) = frame.get("sessionResumptionUpdate") {
            let resumable = update
                .get("resumable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if resumable
                && let Some(new_handle) = update
                    .get("newHandle")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
            {
                self.resumption_handle = Some(new_handle.to_string());
            }
        }

        if let Some(go_away) = frame.get("goAway") {
            let reason = go_away
                .get("timeLeft")
                .and_then(Value::as_str)
                .map(|t| format!("server goAway (timeLeft={t})"))
                .unwrap_or_else(|| "server goAway rotation".to_string());
            out.push(WireDecodeOutcome::Event(LiveCortexEvent::SessionRotating {
                reason,
            }));
        }

        if let Some(cancel) = frame.get("toolCallCancellation") {
            let call_ids = cancel
                .get("ids")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            out.push(WireDecodeOutcome::Event(
                LiveCortexEvent::ToolCallsCancelled { call_ids },
            ));
        }

        if let Some(tool_call) = frame.get("toolCall")
            && let Some(calls) = tool_call.get("functionCalls").and_then(Value::as_array)
        {
            let parsed: Vec<LiveToolCall> = calls
                .iter()
                .filter_map(|call| {
                    let name = call.get("name").and_then(Value::as_str)?.to_string();
                    let call_id = call
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("gemini_{}", uuid::Uuid::new_v4().simple()));
                    let arguments = call.get("args").cloned().unwrap_or_else(|| json!({}));
                    Some(LiveToolCall {
                        call_id,
                        name,
                        arguments,
                    })
                })
                .collect();
            if !parsed.is_empty() {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::ToolCalls(parsed)));
            }
        }

        if let Some(server) = frame.get("serverContent") {
            if server
                .get("interrupted")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::Interrupted));
            }

            if let Some(input_tx) = server
                .get("inputTranscription")
                .and_then(|t| t.get("text"))
                .and_then(Value::as_str)
                && !input_tx.is_empty()
            {
                out.push(WireDecodeOutcome::Event(
                    LiveCortexEvent::InputTranscriptDelta {
                        text: input_tx.to_string(),
                        is_final: server
                            .get("inputTranscription")
                            .and_then(|t| t.get("finished"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    },
                ));
            }

            if let Some(output_tx) = server
                .get("outputTranscription")
                .and_then(|t| t.get("text"))
                .and_then(Value::as_str)
                && !output_tx.is_empty()
            {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::OutputTextDelta {
                    text: output_tx.to_string(),
                    is_final: server
                        .get("outputTranscription")
                        .and_then(|t| t.get("finished"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                }));
            }

            if let Some(parts) = server
                .get("modelTurn")
                .and_then(|turn| turn.get("parts"))
                .and_then(Value::as_array)
            {
                for part in parts {
                    if let Some(text) = part.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        out.push(WireDecodeOutcome::Event(LiveCortexEvent::OutputTextDelta {
                            text: text.to_string(),
                            is_final: false,
                        }));
                    }
                    if let Some(inline) = part.get("inlineData")
                        && inline
                            .get("mimeType")
                            .and_then(Value::as_str)
                            .is_some_and(|m| m.starts_with("audio/pcm"))
                        && let Some(data) = inline.get("data").and_then(Value::as_str)
                    {
                        let pcm = decode_pcm16_b64(data);
                        if !pcm.is_empty() {
                            out.push(WireDecodeOutcome::Event(LiveCortexEvent::AudioOut24k(pcm)));
                        }
                    }
                }
            }

            if server
                .get("turnComplete")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                out.push(WireDecodeOutcome::Event(LiveCortexEvent::TurnComplete));
            }
        }

        if let Some(usage) = frame.get("usageMetadata") {
            out.push(WireDecodeOutcome::Event(LiveCortexEvent::Usage(
                LiveCortexUsage {
                    input_tokens: usage.get("promptTokenCount").and_then(Value::as_u64),
                    output_tokens: usage.get("responseTokenCount").and_then(Value::as_u64),
                    audio_input_tokens: None,
                    audio_output_tokens: None,
                },
            )));
        }

        Ok(out)
    }

    fn cancel_response(&self, _response_id: Option<&str>) -> Option<Value> {
        Some(json!({
            "realtimeInput": {
                "activityStart": {}
            }
        }))
    }

    fn has_resumption_handle(&self) -> bool {
        self.resumption_handle.is_some()
    }

    fn clear_resumption_handle(&mut self) {
        self.resumption_handle = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_init() -> LiveCortexInit {
        LiveCortexInit {
            instructions: "Be concise.".to_string(),
            tools: Vec::new(),
            voice: None,
            speak_replies: true,
            language_hint: None,
        }
    }

    #[test]
    fn setup_includes_sliding_window_compression_and_tracks_resumption_handle() {
        let mut wire = GeminiLiveWire::new("");
        let init = sample_init();

        let initial = wire.setup_messages(&init);
        assert_eq!(initial.len(), 1);
        let setup = &initial[0]["setup"];
        assert_eq!(
            setup["model"].as_str(),
            Some(format!("models/{DEFAULT_GEMINI_LIVE_MODEL}").as_str())
        );
        assert_eq!(
            setup["contextWindowCompression"],
            json!({ "slidingWindow": {} })
        );
        assert_eq!(setup["sessionResumption"], json!({}));
        assert!(!wire.has_resumption_handle());

        // Non-resumable or empty updates do not overwrite or populate handle.
        wire.decode(json!({
            "sessionResumptionUpdate": { "resumable": false, "newHandle": "ignored" }
        }))
        .unwrap();
        assert_eq!(wire.resumption_handle(), None);

        // Resumable update caches the handle for reconnect setup frames.
        wire.decode(json!({
            "sessionResumptionUpdate": { "resumable": true, "newHandle": "handle_v1" }
        }))
        .unwrap();
        assert_eq!(wire.resumption_handle(), Some("handle_v1"));
        assert!(wire.has_resumption_handle());

        // Mid-turn `resumable: false` preserves the last known good checkpoint handle.
        wire.decode(json!({
            "sessionResumptionUpdate": { "resumable": false }
        }))
        .unwrap();
        assert_eq!(wire.resumption_handle(), Some("handle_v1"));

        let resumed = wire.setup_messages(&init);
        assert_eq!(
            resumed[0]["setup"]["sessionResumption"],
            json!({ "handle": "handle_v1" })
        );

        wire.clear_resumption_handle();
        assert!(!wire.has_resumption_handle());
        let reset = wire.setup_messages(&init);
        assert_eq!(reset[0]["setup"]["sessionResumption"], json!({}));
    }
}
