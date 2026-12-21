//! Tier 2 [`ComposedStreamingBackend`]: vendor-agnostic local VAD + pluggable
//! STT + any vision-capable model via Vibex `Model Gateway` or Provider Profile
//! + optional TTS, implementing the exact same [`LiveCortexBackend`] contract.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use url::Url;
use vibex_core::BOT_LIVE_GATEWAY_AGENT;

use crate::audio::{
    CAPTURE_SAMPLE_RATE_HZ, EchoGate, decode_pcm16_wav_to_24k, encode_pcm16_wav, pcm16_rms,
};
use crate::backend::{
    EncodedVisualFrame, LiveCortexBackend, LiveCortexEvent, LiveCortexEventStream, LiveCortexInit,
    LiveCortexTier, LiveCortexUsage, LiveToolCall, LiveToolResult,
};
use crate::error::{RealtimeError, RealtimeResult};

/// Joins an OpenAI-compatible `base_url` with a `/v1`-relative path segment
/// (e.g. `"chat/completions"`, `"audio/transcriptions"`, `"audio/speech"`)
/// without duplicating `/v1` when `base_url` already ends in `/v1`.
pub fn join_openai_v1_path(base_url: &str, v1_relative_path: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let rel = v1_relative_path.trim().trim_start_matches('/');
    let rel = rel
        .strip_prefix("v1/")
        .or_else(|| rel.strip_prefix("V1/"))
        .unwrap_or(rel);
    let has_v1_suffix = base.as_bytes().ends_with(b"/v1") || base.as_bytes().ends_with(b"/V1");
    if has_v1_suffix {
        format!("{base}/{rel}")
    } else {
        format!("{base}/v1/{rel}")
    }
}

/// Validates that a local-loopback STT or TTS URL strictly targets `127.0.0.1`,
/// `::1`, or `localhost` over `http://` or `https://`.
pub fn validate_loopback_base_url(raw: &str) -> RealtimeResult<Url> {
    let url = Url::parse(raw.trim()).map_err(|_| {
        RealtimeError::InvalidConfig("local loopback endpoint URL is malformed".to_string())
    })?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(RealtimeError::InvalidConfig(format!(
                "local loopback endpoint must use http:// or https:// (got `{scheme}`)"
            )));
        }
    }
    let is_loopback = match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if !is_loopback {
        return Err(RealtimeError::InvalidConfig(
            "local loopback STT/TTS endpoint must target 127.0.0.1, ::1, or localhost only"
                .to_string(),
        ));
    }
    Ok(url)
}

/// Resolved HTTP target for the vision-capable Brain turn.
#[derive(Debug, Clone)]
pub struct ComposedBrainEndpoint {
    /// Base URL (e.g. `http://127.0.0.1:PORT` for Model Gateway or Provider base URL).
    pub base_url: String,
    pub model: String,
    /// Optional API key for direct Provider mode; `None` for local Model Gateway or local Ollama.
    pub bearer_token: Option<String>,
    /// True when calling Vibex's local `Model Gateway` (attaches `x-vibex-agent: vibex-bot-live`
    /// and disables proxies/redirects).
    pub via_model_gateway: bool,
    pub timeout: Duration,
}

/// Resolved HTTP target for Speech-to-Text (`/v1/audio/transcriptions`).
#[derive(Debug, Clone)]
pub struct ComposedSttEndpoint {
    pub base_url: String,
    pub model: String,
    pub language: Option<String>,
    pub bearer_token: Option<String>,
    /// Enforces `127.0.0.1`/`::1`/`localhost` + `no_proxy` + `redirect::Policy::none()`.
    pub local_loopback_only: bool,
    pub timeout: Duration,
}

/// Optional TTS target for speaking replies in Tier 2 Composed mode.
#[derive(Debug, Clone, Default)]
pub enum ComposedTtsEndpoint {
    #[default]
    Off,
    /// Uses the host OS native speech synthesizer (`say` on macOS, `espeak-ng`/`espeak`/`pico2wave`
    /// on Linux, PowerShell `System.Speech` on Windows) decoded to 24 kHz mono PCM16.
    SystemNative {
        voice: Option<String>,
        timeout: Duration,
        /// Optional custom executable producing a RIFF/WAV stream on stdout (for tests/overrides).
        command_override: Option<(PathBuf, Vec<String>)>,
    },
    OpenAiCompat {
        base_url: String,
        model: String,
        voice: String,
        bearer_token: Option<String>,
        local_loopback_only: bool,
        timeout: Duration,
    },
}

/// Local energy VAD tuning for utterance segmentation in Tier 2 Composed mode.
#[derive(Debug, Clone, Copy)]
pub struct LocalVadConfig {
    pub speech_rms_threshold: f64,
    pub silence_commit_chunks: usize,
    pub min_utterance_chunks: usize,
    pub max_utterance_chunks: usize,
}

impl Default for LocalVadConfig {
    fn default() -> Self {
        Self {
            speech_rms_threshold: 0.018,
            silence_commit_chunks: 25, // ~500 ms at 20 ms chunks
            min_utterance_chunks: 5,   // ~100 ms minimum speech
            max_utterance_chunks: 750, // ~15 s cap
        }
    }
}

/// Full configuration for [`ComposedStreamingBackend`].
#[derive(Debug, Clone)]
pub struct ComposedBackendConfig {
    pub brain: ComposedBrainEndpoint,
    /// Optional speech-to-text endpoint; `None` disables voice transcription cleanly
    /// while keeping text input and visual screen co-pilot fully operational.
    pub stt: Option<ComposedSttEndpoint>,
    pub tts: ComposedTtsEndpoint,
    pub vad: LocalVadConfig,
}

#[derive(Debug, Default)]
struct ComposedConversation {
    init: Option<LiveCortexInit>,
    messages: Vec<Value>,
    latest_frame: Option<EncodedVisualFrame>,
}

/// Vendor-agnostic Tier 2 [`LiveCortexBackend`] connecting local VAD + STT +
/// Vibex `Model Gateway` (or any OpenAI-compatible Provider) + optional TTS.
pub struct ComposedStreamingBackend {
    config: ComposedBackendConfig,
    echo_gate: EchoGate,
    speech_buffer: Vec<i16>,
    speech_chunks: usize,
    silence_chunks: usize,
    in_speech: bool,
    clock_ms: i64,
    event_tx: Option<mpsc::Sender<LiveCortexEvent>>,
    conversation: Arc<Mutex<ComposedConversation>>,
    in_flight_turn: Option<JoinHandle<()>>,
}

impl ComposedStreamingBackend {
    pub fn new(config: ComposedBackendConfig) -> RealtimeResult<Self> {
        if let Some(stt) = config.stt.as_ref()
            && stt.local_loopback_only
        {
            validate_loopback_base_url(&stt.base_url)?;
        }
        if config.brain.via_model_gateway {
            validate_loopback_base_url(&config.brain.base_url)?;
        }
        if let ComposedTtsEndpoint::OpenAiCompat {
            base_url,
            local_loopback_only: true,
            ..
        } = &config.tts
        {
            validate_loopback_base_url(base_url)?;
        }

        Ok(Self {
            config,
            echo_gate: EchoGate::default(),
            speech_buffer: Vec::new(),
            speech_chunks: 0,
            silence_chunks: 0,
            in_speech: false,
            clock_ms: 0,
            event_tx: None,
            conversation: Arc::new(Mutex::new(ComposedConversation::default())),
            in_flight_turn: None,
        })
    }

    fn cancel_in_flight(&mut self) -> bool {
        if let Some(handle) = self.in_flight_turn.take() {
            handle.abort();
            return true;
        }
        false
    }

    fn spawn_brain_turn(&mut self, user_message: Option<String>) -> RealtimeResult<()> {
        let Some(event_tx) = self.event_tx.clone() else {
            return Err(RealtimeError::Closed(
                "composed backend is not started".to_string(),
            ));
        };
        self.cancel_in_flight();

        let brain_cfg = self.config.brain.clone();
        let tts_cfg = self.config.tts.clone();
        let conversation = Arc::clone(&self.conversation);

        let handle = tokio::spawn(async move {
            let outcome =
                execute_brain_turn(&brain_cfg, &tts_cfg, &conversation, user_message, &event_tx)
                    .await;
            if let Err(err) = outcome {
                let _ = event_tx
                    .send(LiveCortexEvent::Error {
                        code: err.code().to_string(),
                        message: err.to_string(),
                        fatal: false,
                    })
                    .await;
            }
        });
        self.in_flight_turn = Some(handle);
        Ok(())
    }

    fn spawn_stt_then_brain(&mut self, utterance_pcm: Vec<i16>) -> RealtimeResult<()> {
        let Some(stt_cfg) = self.config.stt.clone() else {
            return Ok(());
        };
        let Some(event_tx) = self.event_tx.clone() else {
            return Err(RealtimeError::Closed(
                "composed backend is not started".to_string(),
            ));
        };
        self.cancel_in_flight();

        let brain_cfg = self.config.brain.clone();
        let tts_cfg = self.config.tts.clone();
        let conversation = Arc::clone(&self.conversation);

        let handle = tokio::spawn(async move {
            match transcribe_utterance(&stt_cfg, &utterance_pcm).await {
                Ok(transcript) => {
                    let trimmed = transcript.trim().to_string();
                    if trimmed.is_empty() {
                        return;
                    }
                    let _ = event_tx
                        .send(LiveCortexEvent::InputTranscriptDelta {
                            text: trimmed.clone(),
                            is_final: true,
                        })
                        .await;
                    if let Err(err) = execute_brain_turn(
                        &brain_cfg,
                        &tts_cfg,
                        &conversation,
                        Some(trimmed),
                        &event_tx,
                    )
                    .await
                    {
                        let _ = event_tx
                            .send(LiveCortexEvent::Error {
                                code: err.code().to_string(),
                                message: err.to_string(),
                                fatal: false,
                            })
                            .await;
                    }
                }
                Err(err) => {
                    let _ = event_tx
                        .send(LiveCortexEvent::Error {
                            code: err.code().to_string(),
                            message: err.to_string(),
                            fatal: false,
                        })
                        .await;
                }
            }
        });
        self.in_flight_turn = Some(handle);
        Ok(())
    }
}

impl Drop for ComposedStreamingBackend {
    fn drop(&mut self) {
        self.cancel_in_flight();
    }
}

#[async_trait]
impl LiveCortexBackend for ComposedStreamingBackend {
    fn tier(&self) -> LiveCortexTier {
        LiveCortexTier::ComposedStreaming
    }

    async fn start(&mut self, init: LiveCortexInit) -> RealtimeResult<LiveCortexEventStream> {
        self.cancel_in_flight();
        let (tx, rx) = mpsc::channel(256);
        self.event_tx = Some(tx);
        let mut conv = self.conversation.lock().await;
        conv.messages.clear();
        conv.messages.push(json!({
            "role": "system",
            "content": init.instructions,
        }));
        conv.init = Some(init);
        Ok(LiveCortexEventStream::new(rx))
    }

    async fn send_audio_16k(&mut self, pcm: Vec<i16>) -> RealtimeResult<()> {
        if self.event_tx.is_none() {
            return Err(RealtimeError::Closed(
                "composed backend is not started".to_string(),
            ));
        }
        if pcm.is_empty() || self.config.stt.is_none() {
            return Ok(());
        }
        let chunk_ms =
            ((pcm.len() as u64 * 1_000) / u64::from(CAPTURE_SAMPLE_RATE_HZ)).max(1) as i64;
        self.clock_ms += chunk_ms;

        let gate = self.echo_gate.evaluate_mic_frame(&pcm, self.clock_ms);
        if gate.barge_in_detected {
            self.echo_gate.flush_playback();
            self.cancel_in_flight();
            if let Some(tx) = &self.event_tx {
                let _ = tx.send(LiveCortexEvent::SpeechStarted).await;
                let _ = tx.send(LiveCortexEvent::Interrupted).await;
            }
        }
        if !gate.forward_audio {
            return Ok(());
        }

        let rms = pcm16_rms(&pcm);
        if rms >= self.config.vad.speech_rms_threshold {
            if !self.in_speech {
                self.in_speech = true;
                self.speech_chunks = 0;
                self.silence_chunks = 0;
                self.speech_buffer.clear();
                // Any active brain turn is interrupted when the human starts speaking.
                let cancelled = self.cancel_in_flight();
                if let Some(tx) = &self.event_tx {
                    let _ = tx.send(LiveCortexEvent::SpeechStarted).await;
                    if cancelled {
                        let _ = tx.send(LiveCortexEvent::Interrupted).await;
                    }
                }
            }
            self.speech_chunks += 1;
            self.silence_chunks = 0;
            self.speech_buffer.extend_from_slice(&pcm);
            if self.speech_chunks >= self.config.vad.max_utterance_chunks {
                let utterance = std::mem::take(&mut self.speech_buffer);
                self.in_speech = false;
                self.speech_chunks = 0;
                self.silence_chunks = 0;
                self.spawn_stt_then_brain(utterance)?;
            }
        } else if self.in_speech {
            self.silence_chunks += 1;
            self.speech_buffer.extend_from_slice(&pcm);
            if self.silence_chunks >= self.config.vad.silence_commit_chunks {
                let utterance = std::mem::take(&mut self.speech_buffer);
                let enough = self.speech_chunks >= self.config.vad.min_utterance_chunks;
                self.in_speech = false;
                self.speech_chunks = 0;
                self.silence_chunks = 0;
                if enough {
                    self.spawn_stt_then_brain(utterance)?;
                }
            }
        }
        Ok(())
    }

    async fn send_frame(&mut self, frame: EncodedVisualFrame) -> RealtimeResult<()> {
        if self.event_tx.is_none() {
            return Err(RealtimeError::Closed(
                "composed backend is not started".to_string(),
            ));
        }
        self.conversation.lock().await.latest_frame = Some(frame);
        Ok(())
    }

    async fn send_text(&mut self, text: String) -> RealtimeResult<()> {
        self.spawn_brain_turn(Some(text))
    }

    async fn send_tool_results(&mut self, results: Vec<LiveToolResult>) -> RealtimeResult<()> {
        {
            let mut conv = self.conversation.lock().await;
            for result in results {
                let content = serde_json::to_string(&json!({
                    "ok": !result.is_error,
                    "output": result.output,
                }))
                .unwrap_or_else(|_| "{}".to_string());
                conv.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": result.call_id,
                    "name": result.name,
                    "content": content,
                }));
            }
        }
        self.spawn_brain_turn(None)
    }

    async fn interrupt(&mut self) -> RealtimeResult<()> {
        self.echo_gate.flush_playback();
        self.cancel_in_flight();
        self.speech_buffer.clear();
        self.in_speech = false;
        self.speech_chunks = 0;
        self.silence_chunks = 0;
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(LiveCortexEvent::Interrupted).await;
        }
        Ok(())
    }

    async fn close(&mut self) -> RealtimeResult<()> {
        self.cancel_in_flight();
        self.event_tx = None;
        Ok(())
    }
}

pub async fn transcribe_utterance(
    cfg: &ComposedSttEndpoint,
    pcm: &[i16],
) -> RealtimeResult<String> {
    if cfg.local_loopback_only {
        validate_loopback_base_url(&cfg.base_url)?;
    }
    let wav = encode_pcm16_wav(pcm, CAPTURE_SAMPLE_RATE_HZ);
    let boundary = format!("vibex-stt-{}", uuid::Uuid::new_v4().simple());
    let body = build_stt_multipart_body(&boundary, &wav, &cfg.model, cfg.language.as_deref());

    let mut builder = reqwest::Client::builder()
        .timeout(cfg.timeout)
        .user_agent(BOT_LIVE_GATEWAY_AGENT);
    if cfg.local_loopback_only {
        builder = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
    }
    let client = builder
        .build()
        .map_err(|e| RealtimeError::SttUnavailable(format!("STT client error: {e}")))?;

    let url = join_openai_v1_path(&cfg.base_url, "audio/transcriptions");
    let mut req = client
        .post(url)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    if let Some(token) = cfg
        .bearer_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        req = req.bearer_auth(token);
    }

    let response = req
        .send()
        .await
        .map_err(|e| RealtimeError::SttUnavailable(format!("STT request failed: {e}")))?;
    if !response.status().is_success() {
        return Err(RealtimeError::SttUnavailable(format!(
            "STT endpoint rejected audio with HTTP {}",
            response.status().as_u16()
        )));
    }
    let payload: Value = response
        .json()
        .await
        .map_err(|e| RealtimeError::SttUnavailable(format!("invalid STT response JSON: {e}")))?;
    Ok(payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

fn build_stt_multipart_body(
    boundary: &str,
    wav_bytes: &[u8],
    model: &str,
    language: Option<&str>,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav_bytes.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"utterance.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav_bytes);
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(
        format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"model\"\r\n\r\n\
             {model}\r\n"
        )
        .as_bytes(),
    );
    if let Some(lang) = language.map(str::trim).filter(|l| !l.is_empty()) {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\n\
                 Content-Disposition: form-data; name=\"language\"\r\n\r\n\
                 {lang}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

async fn execute_brain_turn(
    brain_cfg: &ComposedBrainEndpoint,
    tts_cfg: &ComposedTtsEndpoint,
    conversation: &Arc<Mutex<ComposedConversation>>,
    user_message: Option<String>,
    event_tx: &mpsc::Sender<LiveCortexEvent>,
) -> RealtimeResult<()> {
    let (messages, tools_json, speak_replies) = {
        let mut conv = conversation.lock().await;
        if let Some(text) = user_message {
            let content = if let Some(frame) = conv.latest_frame.as_ref() {
                let data_url = format!(
                    "data:image/jpeg;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&frame.jpeg_bytes)
                );
                json!([
                    { "type": "text", "text": text },
                    { "type": "image_url", "image_url": { "url": data_url } },
                ])
            } else {
                json!(text)
            };
            conv.messages.push(json!({
                "role": "user",
                "content": content,
            }));
            // Keep conversation window bounded for low-latency live turns.
            const MAX_HISTORY: usize = 32;
            if conv.messages.len() > MAX_HISTORY {
                let overflow = conv.messages.len() - MAX_HISTORY;
                conv.messages.drain(1..=overflow);
            }
        }
        let tools_json: Vec<Value> = conv
            .init
            .as_ref()
            .map(|init| {
                init.tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "type": "function",
                            "function": {
                                "name": tool.name,
                                "description": tool.description,
                                "parameters": tool.parameters,
                            }
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let speak = conv.init.as_ref().is_none_or(|i| i.speak_replies);
        (conv.messages.clone(), tools_json, speak)
    };

    let mut body = json!({
        "model": brain_cfg.model,
        "messages": messages,
        "stream": false,
    });
    if !tools_json.is_empty() {
        body["tools"] = Value::Array(tools_json);
    }

    let mut builder = reqwest::Client::builder()
        .timeout(brain_cfg.timeout)
        .user_agent(BOT_LIVE_GATEWAY_AGENT);
    if brain_cfg.via_model_gateway {
        builder = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
    }
    let client = builder
        .build()
        .map_err(|e| RealtimeError::Connection(format!("brain HTTP client error: {e}")))?;

    let url = join_openai_v1_path(&brain_cfg.base_url, "chat/completions");
    let mut req = client.post(url).json(&body);
    if brain_cfg.via_model_gateway {
        req = req.header("x-vibex-agent", BOT_LIVE_GATEWAY_AGENT);
    }
    if let Some(token) = brain_cfg
        .bearer_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        req = req.bearer_auth(token);
    }

    let response = req
        .send()
        .await
        .map_err(|e| RealtimeError::Connection(format!("brain request failed: {e}")))?;
    if !response.status().is_success() {
        return Err(RealtimeError::Connection(format!(
            "brain endpoint returned HTTP {}",
            response.status().as_u16()
        )));
    }
    let reply: Value = response
        .json()
        .await
        .map_err(|e| RealtimeError::Protocol(format!("invalid brain JSON response: {e}")))?;

    if let Some(usage) = reply.get("usage") {
        let _ = event_tx
            .send(LiveCortexEvent::Usage(LiveCortexUsage {
                input_tokens: usage.get("prompt_tokens").and_then(Value::as_u64),
                output_tokens: usage.get("completion_tokens").and_then(Value::as_u64),
                audio_input_tokens: None,
                audio_output_tokens: None,
            }))
            .await;
    }

    let message = reply
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .cloned()
        .unwrap_or_else(|| json!({}));

    // Append assistant turn to conversation history for multi-turn tool continuity.
    if !message.is_null() {
        conversation.lock().await.messages.push(message.clone());
    }

    let text = message
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);

    if let Some(ref reply_text) = text {
        let _ = event_tx
            .send(LiveCortexEvent::OutputTextDelta {
                text: reply_text.clone(),
                is_final: true,
            })
            .await;
        if speak_replies {
            maybe_synthesize_tts(tts_cfg, reply_text, event_tx).await;
        }
    }

    let tool_calls: Vec<LiveToolCall> = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .filter_map(|call| {
                    let call_id = call.get("id").and_then(Value::as_str)?.to_string();
                    let func = call.get("function")?;
                    let name = func.get("name").and_then(Value::as_str)?.to_string();
                    let raw_args = func
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let arguments =
                        serde_json::from_str::<Value>(raw_args).unwrap_or_else(|_| json!({}));
                    Some(LiveToolCall {
                        call_id,
                        name,
                        arguments,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    if !tool_calls.is_empty() {
        let _ = event_tx.send(LiveCortexEvent::ToolCalls(tool_calls)).await;
    } else {
        let _ = event_tx.send(LiveCortexEvent::TurnComplete).await;
    }

    Ok(())
}

async fn maybe_synthesize_tts(
    tts_cfg: &ComposedTtsEndpoint,
    text: &str,
    event_tx: &mpsc::Sender<LiveCortexEvent>,
) {
    match tts_cfg {
        ComposedTtsEndpoint::Off => {}
        ComposedTtsEndpoint::SystemNative {
            voice,
            timeout,
            command_override,
        } => {
            let pcm = if let Some((program, args)) = command_override {
                run_wav_stdout_command(program, args, *timeout).await
            } else {
                synthesize_system_native_tts_24k(text, voice.as_deref(), *timeout).await
            };
            if let Some(pcm) = pcm
                && !pcm.is_empty()
            {
                let _ = event_tx.send(LiveCortexEvent::AudioOut24k(pcm)).await;
            }
        }
        ComposedTtsEndpoint::OpenAiCompat {
            base_url,
            model,
            voice,
            bearer_token,
            local_loopback_only,
            timeout,
        } => {
            if *local_loopback_only && validate_loopback_base_url(base_url).is_err() {
                return;
            }
            let mut builder = reqwest::Client::builder()
                .timeout(*timeout)
                .user_agent(BOT_LIVE_GATEWAY_AGENT);
            if *local_loopback_only {
                builder = builder
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none());
            }
            let Ok(client) = builder.build() else {
                return;
            };
            let url = join_openai_v1_path(base_url, "audio/speech");
            let mut req = client.post(url).json(&json!({
                "model": model,
                "voice": voice,
                "input": text,
                "response_format": "pcm",
            }));
            if let Some(token) = bearer_token
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                req = req.bearer_auth(token);
            }
            if let Ok(resp) = req.send().await
                && resp.status().is_success()
                && let Ok(bytes) = resp.bytes().await
            {
                let pcm: Vec<i16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| i16::from_le_bytes(c))
                    .collect();
                if !pcm.is_empty() {
                    let _ = event_tx.send(LiveCortexEvent::AudioOut24k(pcm)).await;
                }
            }
        }
    }
}

async fn run_wav_stdout_command(
    program: &std::path::Path,
    args: &[String],
    timeout: Duration,
) -> Option<Vec<i16>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    decode_pcm16_wav_to_24k(&output.stdout)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn run_wav_file_command(
    program: &std::path::Path,
    args: &[String],
    out_path: &std::path::Path,
    timeout: Duration,
) -> Option<Vec<i16>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(timeout, cmd.status())
        .await
        .ok()?
        .ok()?;
    let bytes = if status.success() {
        tokio::fs::read(out_path).await.ok()
    } else {
        None
    };
    let _ = tokio::fs::remove_file(out_path).await;
    bytes.and_then(|wav| decode_pcm16_wav_to_24k(&wav))
}

fn find_tts_binary(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Synthesizes `text` using the host OS native speech synthesizer and returns
/// 24 kHz mono PCM16 samples, degrading silently to `None` if unavailable.
pub async fn synthesize_system_native_tts_24k(
    text: &str,
    voice: Option<&str>,
    timeout: Duration,
) -> Option<Vec<i16>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean_voice = voice.map(str::trim).filter(|v| {
        !v.is_empty() && v.len() <= 64 && !v.contains(['\'', '"', '`', '$', ';', '\n'])
    });

    #[cfg(target_os = "macos")]
    {
        let say_bin = find_tts_binary("say")?;
        let out_path = std::env::temp_dir().join(format!(
            "vibex-native-tts-{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let mut args = vec![
            "-o".to_string(),
            out_path.to_string_lossy().into_owned(),
            "--file-format=WAVE".to_string(),
            "--data-format=LEI16@24000".to_string(),
        ];
        if let Some(v) = clean_voice {
            args.push("-v".to_string());
            args.push(v.to_string());
        }
        args.push(trimmed.to_string());
        run_wav_file_command(&say_bin, &args, &out_path, timeout).await
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(bin) = find_tts_binary("espeak-ng").or_else(|| find_tts_binary("espeak")) {
            let mut args = vec!["--stdout".to_string()];
            if let Some(v) = clean_voice {
                args.push("-v".to_string());
                args.push(v.to_string());
            }
            args.push(trimmed.to_string());
            return run_wav_stdout_command(&bin, &args, timeout).await;
        }
        if let Some(bin) = find_tts_binary("pico2wave") {
            let out_path = std::env::temp_dir().join(format!(
                "vibex-native-tts-{}.wav",
                uuid::Uuid::new_v4().simple()
            ));
            let args = vec![
                "-w".to_string(),
                out_path.to_string_lossy().into_owned(),
                trimmed.to_string(),
            ];
            return run_wav_file_command(&bin, &args, &out_path, timeout).await;
        }
        tracing::debug!("no Linux native TTS binary (espeak-ng/espeak/pico2wave) found on PATH");
        None
    }

    #[cfg(target_os = "windows")]
    {
        let ps_bin = find_tts_binary("powershell.exe").or_else(|| find_tts_binary("pwsh.exe"))?;
        let out_path = std::env::temp_dir().join(format!(
            "vibex-native-tts-{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let escaped_text = trimmed.replace('\'', "''");
        let escaped_path = out_path.to_string_lossy().replace('\'', "''");
        let voice_stmt = clean_voice
            .map(|v| {
                format!(
                    "try {{ $s.SelectVoice('{}') }} catch {{}}; ",
                    v.replace('\'', "''")
                )
            })
            .unwrap_or_default();
        let script = format!(
            "Add-Type -AssemblyName System.Speech; \
             $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             {voice_stmt}\
             $s.SetOutputToWaveFile('{escaped_path}'); \
             $s.Speak('{escaped_text}'); \
             $s.Dispose();"
        );
        let args = vec![
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-Command".to_string(),
            script,
        ];
        run_wav_file_command(&ps_bin, &args, &out_path, timeout).await
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (clean_voice, timeout);
        None
    }
}
