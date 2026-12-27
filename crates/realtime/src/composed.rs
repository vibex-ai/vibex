//! Tier 2 [`ComposedStreamingBackend`]: vendor-agnostic local VAD + pluggable
//! STT + any vision-capable model via Vibex `Model Gateway` or Provider Profile
//! + optional TTS, implementing the exact same [`LiveCortexBackend`] contract.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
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

const MAX_STT_BRAIN_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TTS_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const STREAM_READ_CHUNK_BYTES: usize = 16 * 1024;
const CHILD_REAP_TIMEOUT: Duration = Duration::from_secs(2);

fn standard_http_client() -> Result<&'static reqwest::Client, &'static str> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(BOT_LIVE_GATEWAY_AGENT)
                .connect_timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(String::as_str)
}

fn direct_http_client() -> Result<&'static reqwest::Client, &'static str> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(BOT_LIVE_GATEWAY_AGENT)
                .connect_timeout(Duration::from_secs(15))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(String::as_str)
}

fn composed_http_client(direct: bool) -> Result<&'static reqwest::Client, &'static str> {
    if direct {
        direct_http_client()
    } else {
        standard_http_client()
    }
}

async fn read_response_bytes_bounded(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(content_len) = response.content_length()
        && content_len > max_bytes as u64
    {
        return Err(format!(
            "response content-length ({content_len} bytes) exceeds {max_bytes}-byte limit"
        ));
    }
    let initial_cap = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(0, |len| len.min(max_bytes).min(64 * 1024));
    let mut bytes = Vec::with_capacity(initial_cap);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("failed reading response body: {e}"))?
    {
        let next_len = bytes.len().checked_add(chunk.len());
        if next_len.is_none_or(|total| total > max_bytes) {
            return Err(format!("response body exceeded {max_bytes}-byte limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn transcribe_utterance(
    cfg: &ComposedSttEndpoint,
    pcm: &[i16],
) -> RealtimeResult<String> {
    let wav = encode_pcm16_wav(pcm, CAPTURE_SAMPLE_RATE_HZ);
    transcribe_wav(cfg, &wav).await
}

pub async fn transcribe_wav(
    cfg: &ComposedSttEndpoint,
    wav: &[u8],
) -> RealtimeResult<String> {
    if cfg.local_loopback_only {
        validate_loopback_base_url(&cfg.base_url)?;
    }
    let boundary = format!("vibex-stt-{}", uuid::Uuid::new_v4().simple());
    let body = build_stt_multipart_body(&boundary, wav, &cfg.model, cfg.language.as_deref());

    let client = composed_http_client(cfg.local_loopback_only)
        .map_err(|e| RealtimeError::SttUnavailable(format!("STT client error: {e}")))?;

    let url = join_openai_v1_path(&cfg.base_url, "audio/transcriptions");
    let mut req = client
        .post(url)
        .timeout(cfg.timeout)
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
    let raw = read_response_bytes_bounded(response, MAX_STT_BRAIN_RESPONSE_BYTES)
        .await
        .map_err(|e| RealtimeError::SttUnavailable(format!("STT response error: {e}")))?;
    let payload: Value = serde_json::from_slice(&raw)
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

    let client = composed_http_client(brain_cfg.via_model_gateway)
        .map_err(|e| RealtimeError::Connection(format!("brain HTTP client error: {e}")))?;

    let url = join_openai_v1_path(&brain_cfg.base_url, "chat/completions");
    let mut req = client.post(url).timeout(brain_cfg.timeout).json(&body);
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
    let raw = read_response_bytes_bounded(response, MAX_STT_BRAIN_RESPONSE_BYTES)
        .await
        .map_err(|e| RealtimeError::Protocol(format!("brain response error: {e}")))?;
    let reply: Value = serde_json::from_slice(&raw)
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
            let Ok(client) = composed_http_client(*local_loopback_only) else {
                return;
            };
            let url = join_openai_v1_path(base_url, "audio/speech");
            let mut req = client.post(url).timeout(*timeout).json(&json!({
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
            {
                match read_response_bytes_bounded(resp, MAX_TTS_RESPONSE_BYTES).await {
                    Ok(bytes) => {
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
                    Err(err) => {
                        tracing::warn!("OpenAI-compatible TTS response rejected: {err}");
                    }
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
    run_wav_stdout_command_with_limit(program, args, timeout, MAX_TTS_RESPONSE_BYTES).await
}

#[cfg(unix)]
fn kill_unix_process_group(child: &tokio::process::Child) {
    if let Some(pid) = child.id()
        && let Ok(pgid) = libc::pid_t::try_from(pid)
        && pgid > 1
    {
        // SAFETY: `child` was placed in its own process group (`process_group(0)`)
        // and has not been reaped while `child.id()` returns `Some(pid)`, so
        // `-pgid` targets only this child's process group.
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

async fn run_wav_stdout_command_with_limit(
    program: &std::path::Path,
    args: &[String],
    timeout: Duration,
    max_bytes: usize,
) -> Option<Vec<i16>> {
    let mut cmd = tokio::process::Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.as_std_mut().process_group(0);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    let read_and_wait = async {
        let mut buf = Vec::new();
        let mut chunk = vec![0u8; STREAM_READ_CHUNK_BYTES];
        loop {
            match stdout.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    if buf
                        .len()
                        .checked_add(n)
                        .is_none_or(|total| total > max_bytes)
                    {
                        return None;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                Err(_) => return None,
            }
        }
        drop(stdout);
        let status = child.wait().await.ok()?;
        if !status.success() {
            return None;
        }
        Some(buf)
    };

    let wav = match tokio::time::timeout(timeout, read_and_wait).await {
        Ok(Some(wav)) => wav,
        Ok(None) | Err(_) => {
            #[cfg(unix)]
            kill_unix_process_group(&child);
            let _ = child.kill().await;
            let _ = tokio::time::timeout(CHILD_REAP_TIMEOUT, child.wait()).await;
            return None;
        }
    };
    decode_pcm16_wav_to_24k(&wav)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
struct RemoveFileGuard<'a> {
    path: &'a std::path::Path,
    armed: bool,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl Drop for RemoveFileGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(self.path);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn non_empty_env_dir(value: std::ffi::OsString) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(text) = value.to_str()
        && text.trim().is_empty()
    {
        return None;
    }
    Some(PathBuf::from(value))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn resolve_native_tts_temp_base(
    tmpdir_env: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    if let Some(dir) = tmpdir_env.and_then(non_empty_env_dir) {
        return dir;
    }
    if let Some(home) = home_env.and_then(non_empty_env_dir) {
        return home.join("tmp");
    }
    fallback_temp
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn private_native_tts_wav_path_from(
    tmpdir_env: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> Option<PathBuf> {
    let base = resolve_native_tts_temp_base(tmpdir_env, home_env, fallback_temp);

    #[cfg(unix)]
    let subdir = {
        use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};

        // SAFETY: `geteuid` has no preconditions and returns the effective UID of the process.
        let euid = unsafe { libc::geteuid() };
        let dir = base.join(format!("vibex-realtime-tts-{euid}"));
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                    return None;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true).mode(0o700);
                builder.create(&dir).ok()?;
                let meta = std::fs::symlink_metadata(&dir).ok()?;
                if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                    return None;
                }
            }
            Err(_) => return None,
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
        dir
    };

    #[cfg(not(unix))]
    let subdir = {
        let dir = base.join("vibex-realtime-tts");
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return None;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(&dir).ok()?;
                let meta = std::fs::symlink_metadata(&dir).ok()?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return None;
                }
            }
            Err(_) => return None,
        }
        dir
    };

    Some(subdir.join(format!(
        "vibex-native-tts-{}.wav",
        uuid::Uuid::new_v4().simple()
    )))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn private_native_tts_wav_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let home_env = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = std::env::var_os("HOME");

    private_native_tts_wav_path_from(std::env::var_os("TMPDIR"), home_env, std::env::temp_dir())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn read_file_bytes_bounded(path: &std::path::Path, max_bytes: usize) -> Option<Vec<u8>> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let opened_meta = file.metadata().await.ok()?;
    if !opened_meta.is_file() || opened_meta.len() > max_bytes as u64 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if opened_meta.dev() != meta.dev() || opened_meta.ino() != meta.ino() {
            return None;
        }
    }
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; STREAM_READ_CHUNK_BYTES];
    loop {
        match file.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                if buf
                    .len()
                    .checked_add(n)
                    .is_none_or(|total| total > max_bytes)
                {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(_) => return None,
        }
    }
    Some(buf)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn run_wav_file_command(
    program: &std::path::Path,
    args: &[String],
    out_path: &std::path::Path,
    timeout: Duration,
) -> Option<Vec<i16>> {
    run_wav_file_command_with_limit(program, args, out_path, timeout, MAX_TTS_RESPONSE_BYTES).await
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn run_wav_file_command_with_limit(
    program: &std::path::Path,
    args: &[String],
    out_path: &std::path::Path,
    timeout: Duration,
    max_bytes: usize,
) -> Option<Vec<i16>> {
    let mut cleanup = RemoveFileGuard {
        path: out_path,
        armed: true,
    };
    let mut cmd = tokio::process::Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.as_std_mut().process_group(0);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let bytes = match cmd.spawn() {
        Ok(mut child) => match tokio::time::timeout(timeout, child.wait()).await {
            Ok(Ok(status)) if status.success() => {
                read_file_bytes_bounded(out_path, max_bytes).await
            }
            Ok(Ok(_)) => None,
            Ok(Err(_)) | Err(_) => {
                #[cfg(unix)]
                kill_unix_process_group(&child);
                let _ = child.kill().await;
                let _ = tokio::time::timeout(CHILD_REAP_TIMEOUT, child.wait()).await;
                None
            }
        },
        Err(_) => None,
    };
    let _ = tokio::fs::remove_file(out_path).await;
    cleanup.armed = false;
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
        let out_path = private_native_tts_wav_path()?;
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
            let out_path = private_native_tts_wav_path()?;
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
        let out_path = private_native_tts_wav_path()?;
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::AsyncWriteExt as _;
    use tokio::net::TcpListener;

    use super::*;

    async fn drain_http_request(socket: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 1024];
        let header_end = loop {
            let n = socket.read(&mut tmp).await.unwrap_or(0);
            if n == 0 {
                return String::from_utf8_lossy(&buf).into_owned();
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            if buf.len() >= 64 * 1024 {
                return String::from_utf8_lossy(&buf).into_owned();
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body_read = buf.len().saturating_sub(header_end);
        while body_read < content_length {
            let to_read = (content_length - body_read).min(tmp.len());
            let n = socket.read(&mut tmp[..to_read]).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            body_read += n;
        }
        headers
    }

    #[tokio::test]
    async fn http_client_pools_are_reused_and_direct_disables_redirects() {
        let std1 = composed_http_client(false).expect("standard client");
        let std2 = composed_http_client(false).expect("standard client");
        let dir1 = composed_http_client(true).expect("direct client");
        let dir2 = composed_http_client(true).expect("direct client");

        assert!(std::ptr::eq(std1, std2));
        assert!(std::ptr::eq(dir1, dir2));
        assert!(!std::ptr::eq(std1, dir1));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = drain_http_request(&mut socket).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.flush().await;
            let _ = tokio::time::timeout(Duration::from_secs(1), socket.read(&mut [0u8; 32])).await;
        });

        let response = dir1
            .get(format!("http://{addr}/start"))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        let _ = server.await;
    }

    #[tokio::test]
    async fn read_response_bytes_bounded_rejects_oversized_chunked_stream_promptly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let chunks_sent = Arc::new(AtomicUsize::new(0));
        let chunks_sent_server = Arc::clone(&chunks_sent);

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = drain_http_request(&mut socket).await;
            let header =
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            if socket.write_all(header.as_bytes()).await.is_err() {
                return;
            }
            let chunk = vec![b'X'; 512];
            for _ in 0..64 {
                let frame = format!("{:x}\r\n", chunk.len());
                if socket.write_all(frame.as_bytes()).await.is_err()
                    || socket.write_all(&chunk).await.is_err()
                    || socket.write_all(b"\r\n").await.is_err()
                {
                    break;
                }
                chunks_sent_server.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });

        let client = composed_http_client(true).unwrap();
        let resp = client
            .get(format!("http://{addr}/stream"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .unwrap();
        let err = read_response_bytes_bounded(resp, 1024)
            .await
            .expect_err("chunked stream exceeding limit must fail");
        assert!(err.contains("exceeded"), "unexpected error: {err}");
        assert!(
            chunks_sent.load(Ordering::SeqCst) < 20,
            "bounded reader should abort promptly instead of draining oversized stream (sent {} chunks)",
            chunks_sent.load(Ordering::SeqCst)
        );
        let _ = server.await;
    }

    #[tokio::test]
    async fn transcribe_utterance_rejects_oversized_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = drain_http_request(&mut socket).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_STT_BRAIN_RESPONSE_BYTES + 1
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.flush().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut [0u8; 64])).await;
        });

        let cfg = ComposedSttEndpoint {
            base_url: format!("http://{addr}"),
            model: "whisper-local".to_string(),
            language: None,
            bearer_token: None,
            local_loopback_only: true,
            timeout: Duration::from_secs(3),
        };
        let err = transcribe_utterance(&cfg, &[1_000i16; 320])
            .await
            .expect_err("oversized STT response must be rejected");
        match err {
            RealtimeError::SttUnavailable(msg) => {
                assert!(msg.contains("exceeds"), "unexpected STT error: {msg}");
            }
            other => panic!("expected RealtimeError::SttUnavailable, got {other:?}"),
        }
        let _ = server.await;
    }

    #[tokio::test]
    async fn execute_brain_turn_rejects_oversized_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = drain_http_request(&mut socket).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_STT_BRAIN_RESPONSE_BYTES + 1
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.flush().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut [0u8; 64])).await;
        });

        let brain_cfg = ComposedBrainEndpoint {
            base_url: format!("http://{addr}"),
            model: "test-model".to_string(),
            bearer_token: None,
            via_model_gateway: true,
            timeout: Duration::from_secs(3),
        };
        let conversation = Arc::new(Mutex::new(ComposedConversation::default()));
        let (tx, _rx) = mpsc::channel(8);

        let err = execute_brain_turn(
            &brain_cfg,
            &ComposedTtsEndpoint::Off,
            &conversation,
            Some("hello".to_string()),
            &tx,
        )
        .await
        .expect_err("oversized brain response must be rejected");
        match err {
            RealtimeError::Protocol(msg) => {
                assert!(msg.contains("exceeds"), "unexpected brain error: {msg}");
            }
            other => panic!("expected RealtimeError::Protocol, got {other:?}"),
        }
        let _ = server.await;
    }

    #[tokio::test]
    async fn maybe_synthesize_tts_rejects_oversized_response_and_accepts_valid_pcm() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // Request 1: oversized Content-Length (> 64 MiB).
            {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = drain_http_request(&mut socket).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    MAX_TTS_RESPONSE_BYTES + 1
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.flush().await;
                let _ =
                    tokio::time::timeout(Duration::from_secs(2), socket.read(&mut [0u8; 64])).await;
            }
            // Request 2: valid 4-sample LE PCM16 payload.
            {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = drain_http_request(&mut socket).await;
                let mut pcm_bytes = Vec::new();
                for sample in [100i16, -200, 300, -400] {
                    pcm_bytes.extend_from_slice(&sample.to_le_bytes());
                }
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    pcm_bytes.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&pcm_bytes).await;
                let _ = socket.flush().await;
            }
        });

        let tts_cfg = ComposedTtsEndpoint::OpenAiCompat {
            base_url: format!("http://{addr}"),
            model: "tts-local".to_string(),
            voice: "alloy".to_string(),
            bearer_token: None,
            local_loopback_only: true,
            timeout: Duration::from_secs(3),
        };
        let (tx, mut rx) = mpsc::channel(8);

        maybe_synthesize_tts(&tts_cfg, "oversized reply", &tx).await;
        assert!(
            rx.try_recv().is_err(),
            "oversized TTS response must not emit AudioOut24k"
        );

        maybe_synthesize_tts(&tts_cfg, "valid reply", &tx).await;
        let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .expect("valid TTS response should emit AudioOut24k");
        assert_eq!(
            event,
            LiveCortexEvent::AudioOut24k(vec![100, -200, 300, -400])
        );
        let _ = server.await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_wav_stdout_command_bounds_output_and_enforces_timeout() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-realtime-stdout-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("valid.wav");
        let wav = encode_pcm16_wav(&vec![2_000i16; 320], 16_000);
        std::fs::write(&wav_path, &wav).unwrap();

        let sh = std::path::Path::new("/bin/sh");

        // 1. Valid WAV within cap succeeds.
        let valid_args = vec![
            "-c".to_string(),
            format!("exec cat '{}'", wav_path.display()),
        ];
        let decoded =
            run_wav_stdout_command_with_limit(sh, &valid_args, Duration::from_secs(3), wav.len())
                .await
                .expect("WAV matching cap should decode");
        assert!(!decoded.is_empty());

        // 2. Oversized stdout is rejected promptly without draining unbounded bytes.
        let oversize_args = vec![
            "-c".to_string(),
            "exec dd if=/dev/zero bs=4096 count=1024 2>/dev/null".to_string(),
        ];
        let oversized =
            run_wav_stdout_command_with_limit(sh, &oversize_args, Duration::from_secs(3), 2048)
                .await;
        assert!(oversized.is_none(), "oversized stdout must return None");

        // 3. Timed-out subprocess is killed and returns None promptly.
        let timeout_args = vec!["-c".to_string(), "exec sleep 10".to_string()];
        let timed_out = run_wav_stdout_command_with_limit(
            sh,
            &timeout_args,
            Duration::from_millis(120),
            64 * 1024,
        )
        .await;
        assert!(
            timed_out.is_none(),
            "timed-out stdout command must return None"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_wav_file_command_bounds_file_size_and_always_removes_out_path() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-realtime-wavfile-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src_wav = dir.join("src.wav");
        let wav = encode_pcm16_wav(&vec![1_500i16; 320], 16_000);
        std::fs::write(&src_wav, &wav).unwrap();

        let sh = std::path::Path::new("/bin/sh");

        // 1. Valid output file within limit decodes and removes out_path.
        let valid_out = dir.join("out-valid.wav");
        let valid_args = vec![
            "-c".to_string(),
            format!("cp '{}' '{}'", src_wav.display(), valid_out.display()),
        ];
        let decoded = run_wav_file_command_with_limit(
            sh,
            &valid_args,
            &valid_out,
            Duration::from_secs(3),
            wav.len(),
        )
        .await
        .expect("valid WAV file should decode");
        assert!(!decoded.is_empty());
        assert!(!valid_out.exists(), "valid out_path must be removed");

        // 2. Oversized output file returns None and removes out_path.
        let oversize_out = dir.join("out-oversize.wav");
        let oversize_args = vec![
            "-c".to_string(),
            format!("cp '{}' '{}'", src_wav.display(), oversize_out.display()),
        ];
        let oversized = run_wav_file_command_with_limit(
            sh,
            &oversize_args,
            &oversize_out,
            Duration::from_secs(3),
            wav.len() - 1,
        )
        .await;
        assert!(oversized.is_none(), "oversized WAV file must return None");
        assert!(!oversize_out.exists(), "oversized out_path must be removed");

        // 3. Timeout kills process and still removes out_path.
        let timeout_out = dir.join("out-timeout.wav");
        std::fs::write(&timeout_out, &wav).unwrap();
        let timeout_args = vec!["-c".to_string(), "exec sleep 10".to_string()];
        let timed_out = run_wav_file_command_with_limit(
            sh,
            &timeout_args,
            &timeout_out,
            Duration::from_millis(120),
            64 * 1024,
        )
        .await;
        assert!(
            timed_out.is_none(),
            "timed-out file command must return None"
        );
        assert!(
            !timeout_out.exists(),
            "out_path must still be removed after timeout"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn private_native_tts_wav_path_creates_0700_user_owned_dir_and_rejects_symlinks() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

        let root = std::env::temp_dir().join(format!(
            "vibex-realtime-private-tts-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();

        let tmpdir_dir = root.join("explicit-tmpdir");
        let home_dir = root.join("fake-home");
        let fallback_dir = root.join("fallback-tmp");
        let euid = unsafe { libc::geteuid() };
        let expected_subdir_name = format!("vibex-realtime-tts-{euid}");

        // 1. Prefers TMPDIR when non-empty and enforces 0700 user-owned subdir.
        let p1 = private_native_tts_wav_path_from(
            Some(tmpdir_dir.clone().into_os_string()),
            Some(home_dir.clone().into_os_string()),
            fallback_dir.clone(),
        )
        .expect("TMPDIR path");
        let p2 = private_native_tts_wav_path_from(
            Some(tmpdir_dir.clone().into_os_string()),
            Some(home_dir.clone().into_os_string()),
            fallback_dir.clone(),
        )
        .expect("second TMPDIR path");
        assert_ne!(p1, p2, "WAV paths must be unique");
        assert_eq!(
            p1.parent(),
            Some(tmpdir_dir.join(&expected_subdir_name).as_path())
        );
        let fname = p1.file_name().unwrap().to_string_lossy();
        assert!(fname.starts_with("vibex-native-tts-") && fname.ends_with(".wav"));
        let meta = std::fs::symlink_metadata(p1.parent().unwrap()).unwrap();
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert_eq!(meta.uid(), euid);
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);

        // 2. Falls back to $HOME/tmp when TMPDIR is absent/blank, tightening 0755 -> 0700.
        let home_tts_dir = home_dir.join("tmp").join(&expected_subdir_name);
        std::fs::create_dir_all(&home_tts_dir).unwrap();
        std::fs::set_permissions(&home_tts_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p_home = private_native_tts_wav_path_from(
            Some(std::ffi::OsString::from("   ")),
            Some(home_dir.clone().into_os_string()),
            fallback_dir.clone(),
        )
        .expect("HOME/tmp path");
        assert_eq!(p_home.parent(), Some(home_tts_dir.as_path()));
        let home_meta = std::fs::symlink_metadata(&home_tts_dir).unwrap();
        assert_eq!(home_meta.permissions().mode() & 0o777, 0o700);

        // 3. Rejects a pre-existing symlink at vibex-realtime-tts-<uid>.
        let symlink_base = root.join("symlink-base");
        std::fs::create_dir_all(&symlink_base).unwrap();
        let real_target = root.join("outside-target");
        std::fs::create_dir_all(&real_target).unwrap();
        symlink(&real_target, symlink_base.join(&expected_subdir_name)).unwrap();
        let rejected = private_native_tts_wav_path_from(
            Some(symlink_base.into_os_string()),
            None,
            fallback_dir.clone(),
        );
        assert!(rejected.is_none(), "symlink TTS dir must be rejected");

        // 4. Falls back to temp_dir when neither TMPDIR nor HOME is set.
        let p_fallback = private_native_tts_wav_path_from(None, None, fallback_dir.clone())
            .expect("fallback temp_dir path");
        assert_eq!(
            p_fallback.parent(),
            Some(fallback_dir.join(&expected_subdir_name).as_path())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_file_bytes_bounded_rejects_symlinks_directories_and_oversized_files() {
        use std::os::unix::fs::symlink;

        let dir = std::env::temp_dir().join(format!(
            "vibex-realtime-bounded-read-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let regular = dir.join("audio.wav");
        std::fs::write(&regular, b"12345678").unwrap();

        assert_eq!(
            read_file_bytes_bounded(&regular, 8).await.as_deref(),
            Some(&b"12345678"[..])
        );
        assert!(
            read_file_bytes_bounded(&regular, 7).await.is_none(),
            "file larger than max_bytes must return None"
        );

        let link = dir.join("link.wav");
        symlink(&regular, &link).unwrap();
        assert!(
            read_file_bytes_bounded(&link, 64).await.is_none(),
            "symlink file must be rejected"
        );

        let subdir = dir.join("nested-dir");
        std::fs::create_dir(&subdir).unwrap();
        assert!(
            read_file_bytes_bounded(&subdir, 64).await.is_none(),
            "directory must be rejected"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn standard_http_client_does_not_follow_302_redirects() {
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let target_hits = Arc::new(AtomicUsize::new(0));
        let target_hits_server = Arc::clone(&target_hits);
        let target_server = tokio::spawn(async move {
            while target_listener.accept().await.is_ok() {
                target_hits_server.fetch_add(1, Ordering::SeqCst);
            }
        });

        let origin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin_listener.local_addr().unwrap();
        let origin_server = tokio::spawn(async move {
            let (mut socket, _) = origin_listener.accept().await.unwrap();
            let _ = drain_http_request(&mut socket).await;
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.flush().await;
            let _ = tokio::time::timeout(Duration::from_secs(1), socket.read(&mut [0u8; 32])).await;
        });

        let client = standard_http_client().expect("standard client");
        let response = client
            .get(format!("http://{origin_addr}/start"))
            .header("authorization", "Bearer secret-token")
            .header("xi-api-key", "xi-secret-key")
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "standard_http_client must not follow 302 redirects"
        );

        let _ = origin_server.await;
        target_server.abort();
    }

    #[cfg(unix)]
    fn unix_pid_is_gone_or_zombie(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only probes process existence without delivering a signal.
        let gone = unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        #[cfg(target_os = "linux")]
        {
            gone || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| {
                    stat.rsplit_once(") ")
                        .and_then(|(_, rest)| rest.chars().next())
                })
                .is_some_and(|state| matches!(state, 'Z' | 'X'))
        }
        #[cfg(not(target_os = "linux"))]
        {
            gone
        }
    }

    #[cfg(unix)]
    struct GrandchildCleanupGuard {
        pid_file: PathBuf,
    }

    #[cfg(unix)]
    impl GrandchildCleanupGuard {
        fn read_pid(&self) -> Option<libc::pid_t> {
            std::fs::read_to_string(&self.pid_file)
                .ok()
                .and_then(|raw| raw.trim().parse::<libc::pid_t>().ok())
                .filter(|&pid| pid > 1)
        }
    }

    #[cfg(unix)]
    impl Drop for GrandchildCleanupGuard {
        fn drop(&mut self) {
            if let Some(pid) = self.read_pid() {
                // SAFETY: test cleanup for spawned background helper process.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
            let _ = std::fs::remove_file(&self.pid_file);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timed_out_wav_commands_kill_unix_process_group_grandchildren() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-realtime-pgid-timeout-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sh = std::path::Path::new("/bin/sh");

        // 1. Timed-out stdout command wrapper kills its background grandchild holding stdout.
        let stdout_pid_guard = GrandchildCleanupGuard {
            pid_file: dir.join("stdout-grandchild.pid"),
        };
        let stdout_args = vec![
            "-c".to_string(),
            format!(
                "sleep 30 & printf '%s' \"$!\" > '{}'; wait",
                stdout_pid_guard.pid_file.display()
            ),
        ];
        let started = std::time::Instant::now();
        let stdout_res = run_wav_stdout_command_with_limit(
            sh,
            &stdout_args,
            Duration::from_millis(300),
            64 * 1024,
        )
        .await;
        assert!(
            stdout_res.is_none(),
            "timed-out stdout command must return None"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stdout timeout cleanup took too long: {:?}",
            started.elapsed()
        );
        let stdout_grandchild = stdout_pid_guard
            .read_pid()
            .expect("stdout wrapper should have recorded grandchild PID before timeout");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while !unix_pid_is_gone_or_zombie(stdout_grandchild)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            unix_pid_is_gone_or_zombie(stdout_grandchild),
            "stdout grandchild pid {stdout_grandchild} must be killed with process group on timeout"
        );

        // 2. Timed-out file command wrapper kills its background grandchild and removes out_path.
        let file_pid_guard = GrandchildCleanupGuard {
            pid_file: dir.join("file-grandchild.pid"),
        };
        let out_path = dir.join("timeout-pgid.wav");
        std::fs::write(&out_path, b"partial").unwrap();
        let file_args = vec![
            "-c".to_string(),
            format!(
                "sleep 30 & printf '%s' \"$!\" > '{}'; wait",
                file_pid_guard.pid_file.display()
            ),
        ];
        let started = std::time::Instant::now();
        let file_res = run_wav_file_command_with_limit(
            sh,
            &file_args,
            &out_path,
            Duration::from_millis(300),
            64 * 1024,
        )
        .await;
        assert!(
            file_res.is_none(),
            "timed-out file command must return None"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "file timeout cleanup took too long: {:?}",
            started.elapsed()
        );
        assert!(
            !out_path.exists(),
            "out_path must be removed after file command timeout"
        );
        let file_grandchild = file_pid_guard
            .read_pid()
            .expect("file wrapper should have recorded grandchild PID before timeout");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while !unix_pid_is_gone_or_zombie(file_grandchild) && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            unix_pid_is_gone_or_zombie(file_grandchild),
            "file grandchild pid {file_grandchild} must be killed with process group on timeout"
        );

        drop(stdout_pid_guard);
        drop(file_pid_guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
