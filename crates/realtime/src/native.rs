//! Tier 1 [`NativeRealtimeBackend`]: full-duplex multimodal WebSocket driver
//! parameterized by any [`RealtimeWire`] adapter.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tracing::debug;

use crate::backend::{
    EncodedVisualFrame, LiveCortexBackend, LiveCortexEvent, LiveCortexEventStream, LiveCortexInit,
    LiveCortexTier, LiveToolResult,
};
use crate::error::{RealtimeError, RealtimeResult};
use crate::wire::{
    GeminiLiveWire, MockWire, OpenAiCompatRealtimeWire, QwenOmniRealtimeWire, RealtimeOutbound,
    RealtimeWire, WireDecodeOutcome,
};

/// Default timeout for waiting on the upstream WebSocket connect + setup ack.
pub const DEFAULT_REALTIME_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);

/// Connection settings for [`NativeRealtimeBackend`].
#[derive(Debug, Clone)]
pub struct NativeRealtimeConfig {
    /// Target `ws://` or `wss://` endpoint URL.
    pub endpoint_url: String,
    /// Optional bearer token (omitted for keyless loopback/LAN servers like `vLLM-Omni`).
    pub bearer_token: Option<String>,
    /// Additional HTTP upgrade headers (e.g. `OpenAI-Beta: realtime=v1`, `X-DashScope-WorkSpace`).
    pub extra_headers: Vec<(String, String)>,
    /// Handshake deadline covering TCP/TLS/WS upgrade plus `setupComplete` / `session.updated`.
    pub handshake_timeout: Duration,
}

impl NativeRealtimeConfig {
    pub fn new(endpoint_url: impl Into<String>) -> Self {
        Self {
            endpoint_url: endpoint_url.into(),
            bearer_token: None,
            extra_headers: Vec::new(),
            handshake_timeout: DEFAULT_REALTIME_HANDSHAKE_TIMEOUT,
        }
    }

    pub fn with_bearer(mut self, token: impl Into<String>) -> Self {
        let token = token.into();
        if !token.trim().is_empty() {
            self.bearer_token = Some(token);
        }
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_headers.push((name.into(), value.into()));
        self
    }
}

/// Builds a [`RealtimeWire`] by protocol identifier from `BotLiveBackendSelection::NativeRealtime`.
pub fn wire_for_protocol(protocol: &str, model: &str) -> RealtimeResult<Box<dyn RealtimeWire>> {
    match protocol.trim().to_ascii_lowercase().as_str() {
        "openai_realtime_compat" | "openai" | "local_omni" => {
            Ok(Box::new(OpenAiCompatRealtimeWire::new(model)))
        }
        "gemini_live" | "gemini" => Ok(Box::new(GeminiLiveWire::new(model))),
        "qwen_omni_dashscope" | "qwen_omni" | "dashscope" => {
            Ok(Box::new(QwenOmniRealtimeWire::new(model)))
        }
        "mock" => Ok(Box::new(MockWire)),
        other => Err(RealtimeError::InvalidConfig(format!(
            "unsupported realtime protocol `{other}`; expected `openai_realtime_compat`, `gemini_live`, `qwen_omni_dashscope`, or `mock`"
        ))),
    }
}

enum OutboundControl {
    Wire(RealtimeOutbound),
    Close,
}

/// Full-duplex WebSocket [`LiveCortexBackend`] implementation.
pub struct NativeRealtimeBackend {
    config: NativeRealtimeConfig,
    wire: Arc<Mutex<Box<dyn RealtimeWire>>>,
    outbound_tx: Option<mpsc::Sender<OutboundControl>>,
    active_response_id: Arc<Mutex<Option<String>>>,
    io_tasks: Vec<JoinHandle<()>>,
}

impl NativeRealtimeBackend {
    pub fn new(config: NativeRealtimeConfig, wire: Box<dyn RealtimeWire>) -> Self {
        Self {
            config,
            wire: Arc::new(Mutex::new(wire)),
            outbound_tx: None,
            active_response_id: Arc::new(Mutex::new(None)),
            io_tasks: Vec::new(),
        }
    }

    fn build_request(&self) -> RealtimeResult<tokio_tungstenite::tungstenite::http::Request<()>> {
        let parsed = url::Url::parse(&self.config.endpoint_url).map_err(|_| {
            RealtimeError::InvalidConfig("realtime endpoint URL is malformed".to_string())
        })?;
        match parsed.scheme() {
            "ws" | "wss" => {}
            scheme => {
                return Err(RealtimeError::InvalidConfig(format!(
                    "realtime endpoint must use ws:// or wss:// (got `{scheme}`)"
                )));
            }
        }

        let mut request = self
            .config
            .endpoint_url
            .as_str()
            .into_client_request()
            .map_err(|_| {
                RealtimeError::InvalidConfig(
                    "could not construct WebSocket upgrade request".to_string(),
                )
            })?;

        let headers = request.headers_mut();
        if let Some(token) = self
            .config
            .bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            let value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                RealtimeError::InvalidConfig("invalid authorization header characters".to_string())
            })?;
            headers.insert(HeaderName::from_static("authorization"), value);
        }
        for (name, value) in &self.config.extra_headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                RealtimeError::InvalidConfig(format!("invalid header name `{name}`"))
            })?;
            let header_value = HeaderValue::from_str(value).map_err(|_| {
                RealtimeError::InvalidConfig(format!("invalid header value for `{name}`"))
            })?;
            headers.insert(header_name, header_value);
        }
        Ok(request)
    }

    async fn enqueue(&self, outbound: RealtimeOutbound) -> RealtimeResult<()> {
        let Some(tx) = &self.outbound_tx else {
            return Err(RealtimeError::Closed(
                "realtime backend is not connected".to_string(),
            ));
        };
        tx.send(OutboundControl::Wire(outbound))
            .await
            .map_err(|_| RealtimeError::Closed("realtime outbound channel closed".to_string()))
    }
}

impl Drop for NativeRealtimeBackend {
    fn drop(&mut self) {
        for task in self.io_tasks.drain(..) {
            task.abort();
        }
    }
}

#[async_trait]
impl LiveCortexBackend for NativeRealtimeBackend {
    fn tier(&self) -> LiveCortexTier {
        LiveCortexTier::NativeFullDuplex
    }

    async fn start(&mut self, init: LiveCortexInit) -> RealtimeResult<LiveCortexEventStream> {
        // Ensure any prior connection is torn down cleanly.
        if self.outbound_tx.is_some() {
            self.close().await?;
        }

        let request = self.build_request()?;
        let (ws_stream, _response) = tokio::time::timeout(
            self.config.handshake_timeout,
            tokio_tungstenite::connect_async(request),
        )
        .await
        .map_err(|_| RealtimeError::Timeout("WebSocket connect timed out".to_string()))?
        .map_err(|error| {
            // Do not echo the full URL in case it carries query credentials.
            RealtimeError::Connection(format!("WebSocket connect failed: {error}"))
        })?;

        let (mut ws_sink, mut ws_source) = ws_stream.split();

        let (setup_frames, expects_ack, protocol_id) = {
            let mut wire = self.wire.lock().await;
            (
                wire.setup_messages(&init),
                wire.expects_setup_ack(),
                wire.protocol_id(),
            )
        };
        for frame in setup_frames {
            let encoded = serde_json::to_string(&frame)
                .map_err(|e| RealtimeError::Protocol(format!("failed to encode setup: {e}")))?;
            ws_sink
                .send(Message::Text(encoded.into()))
                .await
                .map_err(|e| RealtimeError::Connection(format!("failed to send setup: {e}")))?;
        }

        let (event_tx, event_rx) = mpsc::channel::<LiveCortexEvent>(256);

        if expects_ack {
            let wire_ref = Arc::clone(&self.wire);
            let active_resp_ref = Arc::clone(&self.active_response_id);
            let event_tx_init = event_tx.clone();
            ws_source = tokio::time::timeout(self.config.handshake_timeout, async move {
                while let Some(msg) = ws_source.next().await {
                    let msg = msg.map_err(|e| {
                        RealtimeError::Connection(format!(
                            "WebSocket closed during setup ({protocol_id}): {e}"
                        ))
                    })?;
                    let text = match msg {
                        Message::Text(text) => text.to_string(),
                        Message::Binary(bin) => String::from_utf8_lossy(&bin).into_owned(),
                        Message::Ping(_) | Message::Pong(_) => continue,
                        Message::Close(frame) => {
                            let reason = frame
                                .map(|f| f.reason.to_string())
                                .unwrap_or_else(|| "remote close".to_string());
                            return Err(RealtimeError::Connection(format!(
                                "server closed before setup complete: {reason}"
                            )));
                        }
                        _ => continue,
                    };
                    let parsed: serde_json::Value = match serde_json::from_str(&text) {
                        Ok(v) => v,
                        Err(e) => {
                            debug!(error = %e, "ignoring non-JSON frame during realtime setup");
                            continue;
                        }
                    };
                    let outcomes = wire_ref.lock().await.decode(parsed)?;
                    let mut ready = false;
                    for outcome in outcomes {
                        match outcome {
                            WireDecodeOutcome::SetupComplete => ready = true,
                            WireDecodeOutcome::ResponseStarted(id) => {
                                *active_resp_ref.lock().await = Some(id);
                            }
                            WireDecodeOutcome::Event(ev) => {
                                let _ = event_tx_init.send(ev).await;
                            }
                        }
                    }
                    if ready {
                        return Ok(ws_source);
                    }
                }
                Err(RealtimeError::Connection(
                    "WebSocket stream ended before setup completed".to_string(),
                ))
            })
            .await
            .map_err(|_| {
                RealtimeError::Timeout(format!(
                    "timed out waiting for realtime setup ack ({protocol_id})"
                ))
            })??;
        }

        let (outbound_tx, mut outbound_rx) = mpsc::channel::<OutboundControl>(128);
        self.outbound_tx = Some(outbound_tx);

        // Writer task
        let wire_writer = Arc::clone(&self.wire);
        let event_tx_writer = event_tx.clone();
        let writer_handle = tokio::spawn(async move {
            while let Some(cmd) = outbound_rx.recv().await {
                match cmd {
                    OutboundControl::Wire(outbound) => {
                        let frames = wire_writer.lock().await.encode(outbound);
                        for frame in frames {
                            let Ok(encoded) = serde_json::to_string(&frame) else {
                                continue;
                            };
                            if let Err(err) = ws_sink.send(Message::Text(encoded.into())).await {
                                let _ = event_tx_writer
                                    .send(LiveCortexEvent::Error {
                                        code: vibex_core::bot_live_codes::REALTIME_DISCONNECTED
                                            .to_string(),
                                        message: format!("realtime send failed: {err}"),
                                        fatal: true,
                                    })
                                    .await;
                                return;
                            }
                        }
                    }
                    OutboundControl::Close => {
                        let _ = ws_sink.send(Message::Close(None)).await;
                        return;
                    }
                }
            }
        });

        // Reader task
        let wire_reader = Arc::clone(&self.wire);
        let active_resp_reader = Arc::clone(&self.active_response_id);
        let reader_handle = tokio::spawn(async move {
            while let Some(msg) = ws_source.next().await {
                let msg = match msg {
                    Ok(m) => m,
                    Err(err) => {
                        let _ = event_tx
                            .send(LiveCortexEvent::Error {
                                code: vibex_core::bot_live_codes::REALTIME_DISCONNECTED.to_string(),
                                message: format!("realtime read failed: {err}"),
                                fatal: true,
                            })
                            .await;
                        return;
                    }
                };
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Close(_) => return,
                    _ => continue,
                };
                let parsed: serde_json::Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let outcomes = match wire_reader.lock().await.decode(parsed) {
                    Ok(o) => o,
                    Err(err) => {
                        let _ = event_tx
                            .send(LiveCortexEvent::Error {
                                code: err.code().to_string(),
                                message: err.to_string(),
                                fatal: false,
                            })
                            .await;
                        continue;
                    }
                };
                for outcome in outcomes {
                    match outcome {
                        WireDecodeOutcome::SetupComplete => {}
                        WireDecodeOutcome::ResponseStarted(id) => {
                            *active_resp_reader.lock().await = Some(id);
                        }
                        WireDecodeOutcome::Event(ev) => {
                            if matches!(
                                ev,
                                LiveCortexEvent::TurnComplete | LiveCortexEvent::Interrupted
                            ) {
                                *active_resp_reader.lock().await = None;
                            }
                            if event_tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        });

        self.io_tasks.push(writer_handle);
        self.io_tasks.push(reader_handle);
        Ok(LiveCortexEventStream::new(event_rx))
    }

    async fn send_audio_16k(&mut self, pcm: Vec<i16>) -> RealtimeResult<()> {
        self.enqueue(RealtimeOutbound::Audio16k(pcm)).await
    }

    async fn send_frame(&mut self, frame: EncodedVisualFrame) -> RealtimeResult<()> {
        self.enqueue(RealtimeOutbound::Frame(frame)).await
    }

    async fn send_text(&mut self, text: String) -> RealtimeResult<()> {
        self.enqueue(RealtimeOutbound::Text(text)).await
    }

    async fn send_tool_results(&mut self, results: Vec<LiveToolResult>) -> RealtimeResult<()> {
        self.enqueue(RealtimeOutbound::ToolResults(results)).await
    }

    async fn interrupt(&mut self) -> RealtimeResult<()> {
        let response_id = self.active_response_id.lock().await.take();
        self.enqueue(RealtimeOutbound::Interrupt { response_id })
            .await
    }

    async fn close(&mut self) -> RealtimeResult<()> {
        if let Some(tx) = self.outbound_tx.take() {
            let _ = tx.send(OutboundControl::Close).await;
        }
        for task in self.io_tasks.drain(..) {
            task.abort();
        }
        *self.active_response_id.lock().await = None;
        Ok(())
    }
}
