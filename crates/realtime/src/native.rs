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
/// Maximum automatic `SessionRotating` / `GoAway` reconnects per live session.
const MAX_SESSION_ROTATIONS: u32 = 16;
/// Maximum consecutive connect retries when rotating a live session.
const MAX_ROTATION_CONNECT_RETRIES: u32 = 3;
/// Continuity prompt injected right after a seamless upstream session rotation.
const SESSION_ROTATION_HANDOFF_NOTE: &str = "[Session rotated seamlessly after upstream GoAway; continue assisting the owner without re-introducing yourself or repeating prior steps.]";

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

        let (event_tx, event_rx) = mpsc::channel::<LiveCortexEvent>(256);
        let (ws_sink, ws_source) = connect_and_setup(
            &self.config,
            &self.wire,
            &self.active_response_id,
            &init,
            &event_tx,
        )
        .await?;

        let (outbound_tx, outbound_rx) = mpsc::channel::<OutboundControl>(128);
        self.outbound_tx = Some(outbound_tx);

        // Unified full-duplex supervisor task owning both WebSocket sink & source
        // so upstream `SessionRotating` / `GoAway` notices can transparently open
        // a replacement connection without dropping `outbound_tx` or `event_rx`.
        let config = self.config.clone();
        let wire_ref = Arc::clone(&self.wire);
        let active_resp_ref = Arc::clone(&self.active_response_id);
        let supervisor_handle = tokio::spawn(run_realtime_supervisor(
            config,
            wire_ref,
            active_resp_ref,
            init,
            ws_sink,
            ws_source,
            outbound_rx,
            event_tx,
        ));

        self.io_tasks.push(supervisor_handle);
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

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type WsSink = futures_util::stream::SplitSink<WsStream, Message>;
type WsSource = futures_util::stream::SplitStream<WsStream>;

fn build_ws_request(
    config: &NativeRealtimeConfig,
) -> RealtimeResult<tokio_tungstenite::tungstenite::http::Request<()>> {
    let parsed = url::Url::parse(&config.endpoint_url).map_err(|_| {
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

    let mut request = config
        .endpoint_url
        .as_str()
        .into_client_request()
        .map_err(|_| {
            RealtimeError::InvalidConfig(
                "could not construct WebSocket upgrade request".to_string(),
            )
        })?;

    let headers = request.headers_mut();
    if let Some(token) = config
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
    for (name, value) in &config.extra_headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| RealtimeError::InvalidConfig(format!("invalid header name `{name}`")))?;
        let header_value = HeaderValue::from_str(value).map_err(|_| {
            RealtimeError::InvalidConfig(format!("invalid header value for `{name}`"))
        })?;
        headers.insert(header_name, header_value);
    }
    Ok(request)
}

async fn connect_and_setup(
    config: &NativeRealtimeConfig,
    wire_ref: &Arc<Mutex<Box<dyn RealtimeWire>>>,
    active_resp_ref: &Arc<Mutex<Option<String>>>,
    init: &LiveCortexInit,
    event_tx: &mpsc::Sender<LiveCortexEvent>,
) -> RealtimeResult<(WsSink, WsSource)> {
    let request = build_ws_request(config)?;
    let (ws_stream, _response) = tokio::time::timeout(
        config.handshake_timeout,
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
        let mut wire = wire_ref.lock().await;
        (
            wire.setup_messages(init),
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

    if expects_ack {
        let wire_ack = Arc::clone(wire_ref);
        let resp_ack = Arc::clone(active_resp_ref);
        let tx_ack = event_tx.clone();
        ws_source = tokio::time::timeout(config.handshake_timeout, async move {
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
                let outcomes = wire_ack.lock().await.decode(parsed)?;
                let mut ready = false;
                for outcome in outcomes {
                    match outcome {
                        WireDecodeOutcome::SetupComplete => ready = true,
                        WireDecodeOutcome::ResponseStarted(id) => {
                            *resp_ack.lock().await = Some(id);
                        }
                        WireDecodeOutcome::Event(ev) => {
                            let _ = tx_ack.send(ev).await;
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

    Ok((ws_sink, ws_source))
}

#[allow(clippy::too_many_arguments)]
async fn run_realtime_supervisor(
    config: NativeRealtimeConfig,
    wire_ref: Arc<Mutex<Box<dyn RealtimeWire>>>,
    active_resp_ref: Arc<Mutex<Option<String>>>,
    init: LiveCortexInit,
    mut ws_sink: WsSink,
    mut ws_source: WsSource,
    mut outbound_rx: mpsc::Receiver<OutboundControl>,
    event_tx: mpsc::Sender<LiveCortexEvent>,
) {
    let mut rotations_used: u32 = 0;
    let mut pending_rotation_delay_ms: Option<u64> = None;

    loop {
        let mut rotate_now = false;

        tokio::select! {
            cmd = outbound_rx.recv() => {
                match cmd {
                    Some(OutboundControl::Wire(outbound)) => {
                        let frames = wire_ref.lock().await.encode(outbound);
                        for frame in frames {
                            let Ok(encoded) = serde_json::to_string(&frame) else {
                                continue;
                            };
                            if let Err(err) = ws_sink.send(Message::Text(encoded.into())).await {
                                if pending_rotation_delay_ms.is_some() {
                                    rotate_now = true;
                                    break;
                                }
                                let _ = event_tx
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
                    Some(OutboundControl::Close) | None => {
                        let _ = ws_sink.send(Message::Close(None)).await;
                        return;
                    }
                }
            }
            incoming = ws_source.next() => {
                match incoming {
                    Some(Ok(msg)) => {
                        let text = match msg {
                            Message::Text(t) => t.to_string(),
                            Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                            Message::Ping(_) | Message::Pong(_) => continue,
                            Message::Close(_) => {
                                if pending_rotation_delay_ms.is_some()
                                    || wire_ref.lock().await.has_resumption_handle()
                                {
                                    rotate_now = true;
                                } else {
                                    return;
                                }
                                String::new()
                            }
                            _ => continue,
                        };
                        if !rotate_now {
                            let parsed: serde_json::Value = match serde_json::from_str(&text) {
                                Ok(v) => v,
                                Err(_) => continue,
                            };
                            let outcomes = match wire_ref.lock().await.decode(parsed) {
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
                                        *active_resp_ref.lock().await = Some(id);
                                    }
                                    WireDecodeOutcome::Event(ev) => {
                                        if matches!(ev, LiveCortexEvent::SessionRotating { .. }) {
                                            pending_rotation_delay_ms = Some(50);
                                            // If no response is mid-flight, rotate cleanly once
                                            // we forward this notice (or on immediate Close).
                                            if active_resp_ref.lock().await.is_none() {
                                                rotate_now = true;
                                            }
                                        } else if matches!(
                                            ev,
                                            LiveCortexEvent::TurnComplete
                                                | LiveCortexEvent::Interrupted
                                        ) {
                                            *active_resp_ref.lock().await = None;
                                            if pending_rotation_delay_ms.is_some() {
                                                rotate_now = true;
                                            }
                                        }
                                        if event_tx.send(ev).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Some(Err(err)) => {
                        if pending_rotation_delay_ms.is_some()
                            || wire_ref.lock().await.has_resumption_handle()
                        {
                            rotate_now = true;
                        } else {
                            let _ = event_tx
                                .send(LiveCortexEvent::Error {
                                    code: vibex_core::bot_live_codes::REALTIME_DISCONNECTED
                                        .to_string(),
                                    message: format!("realtime read failed: {err}"),
                                    fatal: true,
                                })
                                .await;
                            return;
                        }
                    }
                    None => {
                        if pending_rotation_delay_ms.is_some()
                            || wire_ref.lock().await.has_resumption_handle()
                        {
                            rotate_now = true;
                        } else {
                            return;
                        }
                    }
                }
            }
        }

        if rotate_now {
            let delay_ms = pending_rotation_delay_ms.take().unwrap_or(50);
            let _ = ws_sink.send(Message::Close(None)).await;
            *active_resp_ref.lock().await = None;

            if rotations_used >= MAX_SESSION_ROTATIONS {
                let _ = event_tx
                    .send(LiveCortexEvent::Error {
                        code: vibex_core::bot_live_codes::REALTIME_DISCONNECTED.to_string(),
                        message: "exceeded maximum upstream realtime session rotations".to_string(),
                        fatal: true,
                    })
                    .await;
                return;
            }
            rotations_used += 1;
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }

            let mut reconnected = None;
            let mut resumed_with_handle = false;
            let mut last_err = None;
            for attempt in 1..=MAX_ROTATION_CONNECT_RETRIES {
                let attempting_resume = wire_ref.lock().await.has_resumption_handle();
                match connect_and_setup(&config, &wire_ref, &active_resp_ref, &init, &event_tx)
                    .await
                {
                    Ok(pair) => {
                        reconnected = Some(pair);
                        resumed_with_handle = attempting_resume;
                        break;
                    }
                    Err(err) => {
                        if attempting_resume {
                            // Clear a potentially expired handle so the next retry
                            // falls back cleanly to a fresh session.
                            wire_ref.lock().await.clear_resumption_handle();
                        }
                        last_err = Some(err);
                        if attempt < MAX_ROTATION_CONNECT_RETRIES {
                            tokio::time::sleep(Duration::from_millis(200 * u64::from(attempt)))
                                .await;
                        }
                    }
                }
            }

            let Some((mut next_sink, next_source)) = reconnected else {
                let reason = last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "reconnect failed".to_string());
                let _ = event_tx
                    .send(LiveCortexEvent::Error {
                        code: vibex_core::bot_live_codes::REALTIME_DISCONNECTED.to_string(),
                        message: format!("realtime session rotation reconnect failed: {reason}"),
                        fatal: true,
                    })
                    .await;
                return;
            };

            // Inject a quiet continuity handoff note only on stateless rotations;
            // when the wire resumed state server-side via a resumption handle,
            // injecting a synthetic user turn would disturb the restored session.
            if !resumed_with_handle {
                let handoff_frames = wire_ref.lock().await.encode(RealtimeOutbound::Text(
                    SESSION_ROTATION_HANDOFF_NOTE.to_string(),
                ));
                for frame in handoff_frames {
                    if let Ok(encoded) = serde_json::to_string(&frame) {
                        let _ = next_sink.send(Message::Text(encoded.into())).await;
                    }
                }
            }
            ws_sink = next_sink;
            ws_source = next_source;
        }
    }
}
