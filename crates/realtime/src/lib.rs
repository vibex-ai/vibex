//! Vendor-agnostic Live Cortex runtime for Vibex Bot Live Co-Pilot.
//!
//! Exposes a single backend-neutral [`LiveCortexBackend`] trait backed by:
//! - **Tier 1 ([`NativeRealtimeBackend`])**: standard multimodal WebSocket
//!   adapters (`OpenAiCompatRealtimeWire` for cloud & self-hosted local
//!   `vLLM-Omni`/`SGLang-Omni`, `GeminiLiveWire`, `QwenOmniRealtimeWire`, and
//!   deterministic `MockWire`);
//! - **Tier 2 ([`ComposedStreamingBackend`])**: local VAD + pluggable cloud or
//!   loopback-only STT + any vision-capable model via Vibex `Model Gateway` or
//!   Provider Profiles + optional TTS.
//!
//! Also provides [`EchoGate`], change-gated [`FrameScheduler`] +
//! [`PointerCompositor`], three-state [`FloorController`],
//! [`DeicticPointerTracker`], [`SceneFence`], and anti-spoof [`ConfirmGate`].

pub mod audio;
pub mod audio_system;
pub mod backend;
pub mod composed;
pub mod demo;
pub mod error;
pub mod floor;
pub mod input_monitor;
pub mod native;
pub mod tools;
pub mod vision;
pub mod wire;

pub use audio::{
    AudioBackend, AudioProcessor, CAPTURE_CHUNK_SAMPLES, CAPTURE_SAMPLE_RATE_HZ, EchoGate,
    EchoGateConfig, EchoGateDecision, NullAudioBackend, PLAYBACK_SAMPLE_RATE_HZ, PlaybackKey,
    VoiceDeviceState, decode_pcm16_wav_to_24k, encode_pcm16_wav, pcm16_mean_square_power,
    pcm16_rms, resample_pcm16_mono,
};
pub use audio_system::{
    AudioCommandSpec, SystemAudioBackend, SystemAudioProbe, compute_recovery_backoff,
    probe_system_audio,
};
pub use backend::{
    EncodedVisualFrame, LiveCortexBackend, LiveCortexEvent, LiveCortexEventStream, LiveCortexInit,
    LiveCortexTier, LiveCortexUsage, LiveToolCall, LiveToolDef, LiveToolResult,
};
pub use composed::{
    ComposedBackendConfig, ComposedBrainEndpoint, ComposedStreamingBackend, ComposedSttEndpoint,
    ComposedTtsEndpoint, LocalVadConfig, join_openai_v1_path, synthesize_system_native_tts_24k,
    transcribe_utterance, transcribe_wav, validate_loopback_base_url,
};
pub use demo::{DemoRecorder, DemoReplayStep};
pub use error::{RealtimeError, RealtimeResult};
pub use floor::{
    DeicticPointerTracker, FLOOR_POINTER_DEADBAND_PX, FloorController, FloorReaction,
    HARD_STOP_DOUBLE_ESC_WINDOW_MS, HostInputSignal, POINTER_DWELL_RADIUS_PX,
    POINTER_DWELL_THRESHOLD_MS, POINTER_HISTORY_WINDOW_MS,
};
pub use input_monitor::{
    CIRCLE_MIN_EDGE_PX, CircleGestureRecognizer, InputMonitor, InputMonitorEvent,
    MacosEventDispatcher, MacosRawEvent, NullInputMonitor, SYNTHETIC_ACTION_RADIUS_PX,
    SYNTHETIC_ACTION_WINDOW_MS, SimulatedInputHandle, SimulatedInputMonitor,
    SyntheticActionTracker, SystemInputMonitor, Win32EventDispatcher, normalized_circle_rect,
};
pub use native::{
    DEFAULT_REALTIME_HANDSHAKE_TIMEOUT, NativeRealtimeBackend, NativeRealtimeConfig,
    wire_for_protocol,
};
pub use tools::{
    ConfirmGate, InstantLocalCommand, SceneFence, is_spoken_hard_stop_phrase,
    live_copilot_tool_defs, parse_instant_local_command, parse_owner_confirm_phrase,
};
pub use vision::{
    ACTIVE_CADENCE_MS, CLICK_RIPPLE_WINDOW_MS, DEFAULT_DIFF_THRESHOLD, DEFAULT_JPEG_QUALITY,
    DEFAULT_MAX_FRAME_EDGE_PX, FrameScheduler, FrameSchedulerConfig, IDLE_CADENCE_MS,
    NullScreenFrameSource, POINTER_TRAIL_WINDOW_MS, PointerCompositor, PointerOverlayState,
    RawRgbFrame, ScreenFrameSource, SimulatedScreenFrameSource, decode_computer_screenshot,
};
pub use wire::{
    GeminiLiveWire, MockLiveCortexBackend, MockScriptedStep, MockWire, OpenAiCompatRealtimeWire,
    QwenOmniRealtimeWire, RealtimeAudioPolicy, RealtimeOutbound, RealtimeWire, WireDecodeOutcome,
};

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use axum::extract::ws::{Message as AxumWsMessage, WebSocket, WebSocketUpgrade};
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use vibex_core::BOT_LIVE_GATEWAY_AGENT;

    use super::*;

    fn sample_init() -> LiveCortexInit {
        LiveCortexInit {
            instructions: "You are a concise co-pilot.".to_string(),
            tools: live_copilot_tool_defs(),
            voice: Some("alloy".to_string()),
            speak_replies: true,
            language_hint: Some("zh".to_string()),
        }
    }

    fn sample_frame() -> EncodedVisualFrame {
        EncodedVisualFrame {
            jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
            width: 320,
            height: 180,
            captured_at_ms: 1_000,
            fingerprint: 42,
            crop_bounds: None,
        }
    }

    async fn spawn_ws_fixture<F, Fut>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
    where
        F: Fn(WebSocket, Arc<Mutex<Vec<String>>>) -> Fut + Send + Sync + Copy + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let auth_headers = Arc::new(Mutex::new(Vec::<String>::new()));
        let auth_clone = Arc::clone(&auth_headers);
        let app = Router::new().route(
            "/ws",
            get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
                let auth_log = Arc::clone(&auth_clone);
                if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
                    auth_log.lock().unwrap().push(auth.to_string());
                }
                async move { ws.on_upgrade(move |socket| handler(socket, auth_log)) }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("ws://{addr}/ws"), auth_headers)
    }

    #[tokio::test]
    async fn openai_compat_wire_works_over_loopback_for_both_cloud_and_keyless_local_omni() {
        let (ws_url, auth_headers) = spawn_ws_fixture(|mut socket, _| async move {
            // Read session.update and reply session.updated.
            if let Some(Ok(AxumWsMessage::Text(first))) = socket.recv().await {
                let parsed: Value = serde_json::from_str(&first).unwrap();
                assert_eq!(parsed["type"], "session.update");
                let _ = socket
                    .send(AxumWsMessage::Text(
                        json!({ "type": "session.updated" }).to_string().into(),
                    ))
                    .await;
            }
            // Read text + response.create, then emit a tool call + audio delta + turn done.
            while let Some(Ok(AxumWsMessage::Text(msg))) = socket.recv().await {
                let parsed: Value = serde_json::from_str(&msg).unwrap();
                if parsed["type"] == "response.create" {
                    let _ = socket
                        .send(AxumWsMessage::Text(
                            json!({
                                "type": "response.function_call_arguments.done",
                                "call_id": "call_1",
                                "name": "live_say",
                                "arguments": "{\"text\":\"Hello from local Omni\"}"
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                    let _ = socket
                        .send(AxumWsMessage::Text(
                            json!({ "type": "response.done" }).to_string().into(),
                        ))
                        .await;
                    break;
                }
            }
        })
        .await;

        // Keyless local vLLM-Omni / SGLang-Omni mode (no bearer token required).
        let mut backend = NativeRealtimeBackend::new(
            NativeRealtimeConfig::new(ws_url.clone()),
            wire_for_protocol("openai_realtime_compat", "MiniCPM-o-4.5").unwrap(),
        );
        let mut events = backend.start(sample_init()).await.unwrap();
        backend.send_text("Hi".to_string()).await.unwrap();

        let first = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(first, LiveCortexEvent::ToolCalls(calls) if calls[0].name == "live_say"));
        let second = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second, LiveCortexEvent::TurnComplete);
        backend.close().await.unwrap();
        assert!(auth_headers.lock().unwrap().is_empty());

        // Cloud bearer-auth mode sends Authorization header.
        let mut authed = NativeRealtimeBackend::new(
            NativeRealtimeConfig::new(ws_url).with_bearer("sk-test-token"),
            wire_for_protocol("openai_realtime_compat", "gpt-realtime").unwrap(),
        );
        let _stream = authed.start(sample_init()).await.unwrap();
        authed.close().await.unwrap();
        assert_eq!(
            auth_headers.lock().unwrap().as_slice(),
            &["Bearer sk-test-token".to_string()]
        );
    }

    #[tokio::test]
    async fn gemini_live_wire_decodes_setup_interrupted_tool_cancel_and_go_away() {
        let (ws_url, _) = spawn_ws_fixture(|mut socket, _| async move {
            if let Some(Ok(AxumWsMessage::Text(first))) = socket.recv().await {
                let parsed: Value = serde_json::from_str(&first).unwrap();
                assert!(parsed.get("setup").is_some());
                let _ = socket
                    .send(AxumWsMessage::Text(
                        json!({ "setupComplete": {} }).to_string().into(),
                    ))
                    .await;
                let _ = socket
                    .send(AxumWsMessage::Text(
                        json!({
                            "serverContent": { "interrupted": true },
                            "toolCallCancellation": { "ids": ["g1"] },
                            "goAway": { "timeLeft": "30s" }
                        })
                        .to_string()
                        .into(),
                    ))
                    .await;
            }
            let _ = socket.recv().await;
        })
        .await;

        let mut backend = NativeRealtimeBackend::new(
            NativeRealtimeConfig::new(ws_url),
            wire_for_protocol("gemini_live", "gemini-2.5-flash-live").unwrap(),
        );
        let mut events = backend.start(sample_init()).await.unwrap();
        let mut got = Vec::new();
        for _ in 0..3 {
            got.push(
                tokio::time::timeout(Duration::from_secs(3), events.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        assert!(
            got.iter()
                .any(|e| matches!(e, LiveCortexEvent::Interrupted))
        );
        assert!(got.iter().any(
            |e| matches!(e, LiveCortexEvent::ToolCallsCancelled { call_ids } if call_ids == &["g1"])
        ));
        assert!(
            got.iter()
                .any(|e| matches!(e, LiveCortexEvent::SessionRotating { .. }))
        );
        backend.close().await.unwrap();
    }

    #[tokio::test]
    async fn qwen_omni_wire_enforces_audio_before_image_ordering() {
        let observed_order = Arc::new(Mutex::new(Vec::<String>::new()));
        let observed_clone = Arc::clone(&observed_order);

        let app = Router::new().route(
            "/ws",
            get(move |ws: WebSocketUpgrade| {
                let log = Arc::clone(&observed_clone);
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        if let Some(Ok(AxumWsMessage::Text(_))) = socket.recv().await {
                            let _ = socket
                                .send(AxumWsMessage::Text(
                                    json!({ "type": "session.updated" }).to_string().into(),
                                ))
                                .await;
                        }
                        while let Some(Ok(AxumWsMessage::Text(msg))) = socket.recv().await {
                            let parsed: Value = serde_json::from_str(&msg).unwrap();
                            let kind = parsed["type"].as_str().unwrap_or_default().to_string();
                            log.lock().unwrap().push(kind.clone());
                            if kind == "input_image_buffer.append" {
                                let _ = socket
                                    .send(AxumWsMessage::Text(
                                        json!({ "type": "response.done" }).to_string().into(),
                                    ))
                                    .await;
                                break;
                            }
                        }
                    })
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut backend = NativeRealtimeBackend::new(
            NativeRealtimeConfig::new(format!("ws://{addr}/ws")),
            wire_for_protocol("qwen_omni_dashscope", "qwen-omni-turbo-realtime").unwrap(),
        );
        let mut events = backend.start(sample_init()).await.unwrap();

        // Send frame BEFORE audio — Qwen wire MUST defer image until first audio chunk!
        backend.send_frame(sample_frame()).await.unwrap();
        backend.send_audio_16k(vec![100i16; 320]).await.unwrap();

        let done = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done, LiveCortexEvent::TurnComplete);
        assert_eq!(
            observed_order.lock().unwrap().as_slice(),
            &[
                "input_audio_buffer.append".to_string(),
                "input_image_buffer.append".to_string(),
            ]
        );
        backend.close().await.unwrap();
    }

    #[tokio::test]
    async fn composed_backend_enforces_loopback_sends_gateway_header_and_supports_barge_in() {
        // Non-loopback URL in local_loopback_only STT is strictly rejected.
        assert!(validate_loopback_base_url("https://example.com").is_err());
        assert!(validate_loopback_base_url("http://127.0.0.1:8178").is_ok());

        let seen_agent_header = Arc::new(Mutex::new(None::<String>));
        let header_clone = Arc::clone(&seen_agent_header);

        let app = Router::new()
            .route(
                "/v1/audio/transcriptions",
                post(|| async { Json(json!({ "text": "点击提交按钮" })) }),
            )
            .route(
                "/v1/chat/completions",
                post(move |headers: HeaderMap, Json(body): Json<Value>| {
                    let h = Arc::clone(&header_clone);
                    async move {
                        if let Some(val) =
                            headers.get("x-vibex-agent").and_then(|v| v.to_str().ok())
                        {
                            *h.lock().unwrap() = Some(val.to_string());
                        }
                        assert_eq!(body["model"], "group/vision/claude-sonnet");
                        Json(json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": "好的，我看到提交按钮了。",
                                    "tool_calls": [{
                                        "id": "tc_1",
                                        "type": "function",
                                        "function": {
                                            "name": "live_find",
                                            "arguments": "{\"query\":\"Submit\"}"
                                        }
                                    }]
                                }
                            }],
                            "usage": { "prompt_tokens": 120, "completion_tokens": 24 }
                        }))
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let mut backend = ComposedStreamingBackend::new(ComposedBackendConfig {
            brain: ComposedBrainEndpoint {
                base_url: base.clone(),
                model: "group/vision/claude-sonnet".to_string(),
                bearer_token: None,
                via_model_gateway: true,
                timeout: Duration::from_secs(5),
            },
            stt: Some(ComposedSttEndpoint {
                base_url: base,
                model: "whisper-local".to_string(),
                language: Some("zh".to_string()),
                bearer_token: None,
                local_loopback_only: true,
                timeout: Duration::from_secs(5),
            }),
            tts: ComposedTtsEndpoint::Off,
            vad: LocalVadConfig {
                speech_rms_threshold: 0.05,
                silence_commit_chunks: 2,
                min_utterance_chunks: 2,
                max_utterance_chunks: 50,
            },
        })
        .unwrap();

        let mut events = backend.start(sample_init()).await.unwrap();
        backend.send_frame(sample_frame()).await.unwrap();

        // Feed 3 speech chunks + 2 silence chunks to commit utterance through local VAD -> STT -> Gateway.
        for _ in 0..3 {
            backend.send_audio_16k(vec![8_000i16; 320]).await.unwrap();
        }
        for _ in 0..2 {
            backend.send_audio_16k(vec![0i16; 320]).await.unwrap();
        }

        let mut saw_transcript = false;
        let mut saw_text = false;
        let mut saw_tool_call = false;
        for _ in 0..6 {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await
            {
                match ev {
                    LiveCortexEvent::InputTranscriptDelta { text, is_final } => {
                        assert!(is_final);
                        assert_eq!(text, "点击提交按钮");
                        saw_transcript = true;
                    }
                    LiveCortexEvent::OutputTextDelta { text, .. } => {
                        assert!(text.contains("提交按钮"));
                        saw_text = true;
                    }
                    LiveCortexEvent::ToolCalls(calls) => {
                        assert_eq!(calls[0].name, "live_find");
                        saw_tool_call = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_transcript);
        assert!(saw_text);
        assert!(saw_tool_call);
        assert_eq!(
            seen_agent_header.lock().unwrap().as_deref(),
            Some(BOT_LIVE_GATEWAY_AGENT)
        );

        // Explicit barge-in emits Interrupted cleanly.
        backend.interrupt().await.unwrap();
        let interrupted = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(interrupted, LiveCortexEvent::Interrupted);
        backend.close().await.unwrap();
    }

    #[tokio::test]
    async fn native_realtime_rotates_seamlessly_on_gemini_go_away_without_dropping_stream() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let connections = Arc::new(AtomicUsize::new(0));
        let received_after_rotate = Arc::new(Mutex::new(Vec::<String>::new()));
        let conn_srv = Arc::clone(&connections);
        let recv_srv = Arc::clone(&received_after_rotate);

        let app = Router::new().route(
            "/gemini-rotate",
            get(move |ws: WebSocketUpgrade| {
                let conn_srv = Arc::clone(&conn_srv);
                let recv_srv = Arc::clone(&recv_srv);
                async move {
                    ws.on_upgrade(move |mut socket: WebSocket| async move {
                        let conn_idx = conn_srv.fetch_add(1, Ordering::AcqRel);
                        // Wait for setup frame.
                        if let Some(Ok(AxumWsMessage::Text(_))) = socket.recv().await {
                            let _ = socket
                                .send(AxumWsMessage::Text(
                                    json!({ "setupComplete": {} }).to_string().into(),
                                ))
                                .await;
                        }
                        if conn_idx == 0 {
                            // First connection emits Gemini `goAway` and closes cleanly.
                            let _ = socket
                                .send(AxumWsMessage::Text(
                                    json!({ "goAway": { "timeLeft": "0s" } }).to_string().into(),
                                ))
                                .await;
                            let _ = socket.send(AxumWsMessage::Close(None)).await;
                            return;
                        }
                        // Second connection receives continuity handoff + caller's next turn.
                        while let Some(Ok(AxumWsMessage::Text(text))) = socket.recv().await {
                            let s = text.to_string();
                            recv_srv.lock().unwrap().push(s.clone());
                            if s.contains("after-rotation-ping") {
                                let _ = socket
                                    .send(AxumWsMessage::Text(
                                        json!({
                                            "serverContent": {
                                                "modelTurn": {
                                                    "parts": [{ "text": "rotated-pong" }]
                                                },
                                                "turnComplete": true
                                            }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await;
                                break;
                            }
                        }
                    })
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut backend = NativeRealtimeBackend::new(
            NativeRealtimeConfig::new(format!("ws://{addr}/gemini-rotate")),
            Box::new(GeminiLiveWire::new(vibex_core::DEFAULT_GEMINI_LIVE_MODEL)),
        );
        let mut events = backend.start(sample_init()).await.unwrap();

        // Wait for SessionRotating notice from connection #1.
        let rotated_ev = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            rotated_ev,
            LiveCortexEvent::SessionRotating { .. }
        ));

        // Wait until connection #2 completes setup automatically.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if connections.load(Ordering::Acquire) >= 2
                    && !received_after_rotate.lock().unwrap().is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("rotated second connection established with continuity handoff");

        // Send a new turn over the exact same backend & stream!
        backend
            .send_text("after-rotation-ping".to_string())
            .await
            .unwrap();
        let mut saw_pong = false;
        for _ in 0..4 {
            if let Ok(Some(LiveCortexEvent::OutputTextDelta { text, .. })) =
                tokio::time::timeout(Duration::from_secs(3), events.recv()).await
                && text.contains("rotated-pong")
            {
                saw_pong = true;
                break;
            }
        }
        assert!(saw_pong, "rotated session must continue serving turns");
        assert!(
            received_after_rotate
                .lock()
                .unwrap()
                .iter()
                .any(|m| m.contains("Session rotated seamlessly")),
            "continuity handoff prompt must be sent on rotated connection"
        );

        backend.close().await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn native_realtime_resumes_gemini_live_session_with_handle_and_api_key_header() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let connections = Arc::new(AtomicUsize::new(0));
        let setups = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let seen_headers = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
        let received_after_resume = Arc::new(Mutex::new(Vec::<String>::new()));

        let conn_srv = Arc::clone(&connections);
        let setups_srv = Arc::clone(&setups);
        let headers_srv = Arc::clone(&seen_headers);
        let recv_srv = Arc::clone(&received_after_resume);

        let app = Router::new().route(
            "/gemini-resume",
            get(
                move |headers: axum::http::HeaderMap, ws: WebSocketUpgrade| {
                    let conn_srv = Arc::clone(&conn_srv);
                    let setups_srv = Arc::clone(&setups_srv);
                    let headers_srv = Arc::clone(&headers_srv);
                    let recv_srv = Arc::clone(&recv_srv);
                    let api_key = headers
                        .get("x-goog-api-key")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    headers_srv.lock().unwrap().push((api_key, auth));
                    async move {
                        ws.on_upgrade(move |mut socket: WebSocket| async move {
                            let conn_idx = conn_srv.fetch_add(1, Ordering::AcqRel);
                            if let Some(Ok(AxumWsMessage::Text(setup_txt))) = socket.recv().await {
                                if let Ok(parsed) =
                                    serde_json::from_str::<serde_json::Value>(&setup_txt)
                                {
                                    setups_srv.lock().unwrap().push(parsed);
                                }
                                let _ = socket
                                    .send(AxumWsMessage::Text(
                                        json!({ "setupComplete": {} }).to_string().into(),
                                    ))
                                    .await;
                            }
                            if conn_idx == 0 {
                                let _ = socket
                                    .send(AxumWsMessage::Text(
                                        json!({
                                            "sessionResumptionUpdate": {
                                                "resumable": true,
                                                "newHandle": "resume_handle_99"
                                            }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await;
                                let _ = socket
                                    .send(AxumWsMessage::Text(
                                        json!({ "goAway": { "timeLeft": "0s" } })
                                            .to_string()
                                            .into(),
                                    ))
                                    .await;
                                let _ = socket.send(AxumWsMessage::Close(None)).await;
                                return;
                            }
                            while let Some(Ok(AxumWsMessage::Text(text))) = socket.recv().await {
                                let s = text.to_string();
                                recv_srv.lock().unwrap().push(s.clone());
                                if s.contains("resumed-ping") {
                                    let _ = socket
                                        .send(AxumWsMessage::Text(
                                            json!({
                                                "serverContent": {
                                                    "modelTurn": {
                                                        "parts": [{ "text": "resumed-pong" }]
                                                    },
                                                    "turnComplete": true
                                                }
                                            })
                                            .to_string()
                                            .into(),
                                        ))
                                        .await;
                                    break;
                                }
                            }
                        })
                    }
                },
            ),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = NativeRealtimeConfig::new(format!("ws://{addr}/gemini-resume"))
            .with_header("x-goog-api-key", "test-gemini-key");
        let mut backend = NativeRealtimeBackend::new(
            cfg,
            Box::new(GeminiLiveWire::new(vibex_core::DEFAULT_GEMINI_LIVE_MODEL)),
        );
        let mut events = backend.start(sample_init()).await.unwrap();

        let rotated_ev = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            rotated_ev,
            LiveCortexEvent::SessionRotating { .. }
        ));

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if connections.load(Ordering::Acquire) >= 2 && setups.lock().unwrap().len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("resumed connection completed setup");

        backend.send_text("resumed-ping".to_string()).await.unwrap();
        let mut saw_pong = false;
        for _ in 0..4 {
            if let Ok(Some(LiveCortexEvent::OutputTextDelta { text, .. })) =
                tokio::time::timeout(Duration::from_secs(3), events.recv()).await
                && text.contains("resumed-pong")
            {
                saw_pong = true;
                break;
            }
        }
        assert!(saw_pong);

        {
            let seen = seen_headers.lock().unwrap();
            assert!(seen.len() >= 2);
            for (api_key, auth) in seen.iter() {
                assert_eq!(api_key.as_deref(), Some("test-gemini-key"));
                assert_eq!(auth.as_deref(), None);
            }

            let captured_setups = setups.lock().unwrap();
            assert_eq!(
                captured_setups[0]["setup"]["contextWindowCompression"],
                json!({ "slidingWindow": {} })
            );
            assert_eq!(captured_setups[0]["setup"]["sessionResumption"], json!({}));
            assert_eq!(
                captured_setups[1]["setup"]["sessionResumption"],
                json!({ "handle": "resume_handle_99" })
            );
        }
        assert!(
            !received_after_resume
                .lock()
                .unwrap()
                .iter()
                .any(|m| m.contains("Session rotated seamlessly")),
            "server-side resumed session must not receive synthetic user handoff turn"
        );

        backend.close().await.unwrap();
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn composed_backend_synthesizes_system_native_tts_to_24k_pcm() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "vibex-system-tts-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("sample.wav");
        let sample_wav = encode_pcm16_wav(&vec![1_234i16; 320], 16_000);
        std::fs::write(&wav_path, &sample_wav).unwrap();

        let tts_script = dir.join("fake-native-tts.sh");
        std::fs::write(
            &tts_script,
            format!("#!/bin/sh\ncat '{}'\n", wav_path.display()),
        )
        .unwrap();
        std::fs::set_permissions(&tts_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                Json(json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": "Hello native voice." }
                    }]
                }))
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut backend = ComposedStreamingBackend::new(ComposedBackendConfig {
            brain: ComposedBrainEndpoint {
                base_url: format!("http://{addr}"),
                model: "test-vision".to_string(),
                bearer_token: None,
                via_model_gateway: true,
                timeout: Duration::from_secs(5),
            },
            stt: Some(ComposedSttEndpoint {
                base_url: format!("http://{addr}"),
                model: "whisper-1".to_string(),
                language: None,
                bearer_token: None,
                local_loopback_only: true,
                timeout: Duration::from_secs(5),
            }),
            tts: ComposedTtsEndpoint::SystemNative {
                voice: Some("default".to_string()),
                timeout: Duration::from_secs(5),
                command_override: Some((tts_script, Vec::new())),
            },
            vad: LocalVadConfig::default(),
        })
        .unwrap();

        let mut events = backend.start(sample_init()).await.unwrap();
        backend.send_text("Speak aloud".to_string()).await.unwrap();

        let mut audio_samples = 0usize;
        for _ in 0..5 {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await
            {
                match ev {
                    LiveCortexEvent::AudioOut24k(pcm) => {
                        audio_samples += pcm.len();
                        assert_eq!(pcm[0], 1_234);
                    }
                    LiveCortexEvent::TurnComplete => break,
                    _ => {}
                }
            }
        }
        assert_eq!(
            audio_samples, 480,
            "16k 320-sample WAV resamples to 480 samples at 24k"
        );

        backend.close().await.unwrap();
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn join_openai_v1_path_deduplicates_v1_suffix() {
        assert_eq!(
            join_openai_v1_path("http://127.0.0.1:45833", "chat/completions"),
            "http://127.0.0.1:45833/v1/chat/completions"
        );
        assert_eq!(
            join_openai_v1_path("http://127.0.0.1:3425/v1", "chat/completions"),
            "http://127.0.0.1:3425/v1/chat/completions"
        );
        assert_eq!(
            join_openai_v1_path("http://127.0.0.1:3425/v1/", "/v1/audio/transcriptions"),
            "http://127.0.0.1:3425/v1/audio/transcriptions"
        );
        assert_eq!(
            join_openai_v1_path("https://api.example.com/openai/V1/", "audio/speech"),
            "https://api.example.com/openai/V1/audio/speech"
        );
        assert_eq!(
            join_openai_v1_path("https://api.example.com/v10", "chat/completions"),
            "https://api.example.com/v10/v1/chat/completions"
        );
    }

    #[tokio::test]
    async fn composed_backend_accepts_v1_base_url_and_works_with_stt_disabled() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                Json(json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": "Text-only reply ok." }
                    }]
                }))
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // Base URL already carries `/v1` — must not double-append `/v1/v1/...`.
        let mut backend = ComposedStreamingBackend::new(ComposedBackendConfig {
            brain: ComposedBrainEndpoint {
                base_url: format!("http://{addr}/v1"),
                model: "vision-model".to_string(),
                bearer_token: None,
                via_model_gateway: false,
                timeout: Duration::from_secs(5),
            },
            stt: None,
            tts: ComposedTtsEndpoint::Off,
            vad: LocalVadConfig::default(),
        })
        .unwrap();

        let mut events = backend.start(sample_init()).await.unwrap();
        // Audio frames are silently ignored when STT is disabled.
        backend.send_audio_16k(vec![8_000i16; 320]).await.unwrap();
        backend.send_text("hello".to_string()).await.unwrap();

        let mut saw_reply = false;
        for _ in 0..4 {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await
            {
                match ev {
                    LiveCortexEvent::OutputTextDelta { text, .. } => {
                        assert_eq!(text, "Text-only reply ok.");
                        saw_reply = true;
                    }
                    LiveCortexEvent::TurnComplete => break,
                    _ => {}
                }
            }
        }
        assert!(saw_reply);
        backend.close().await.unwrap();
        server.abort();
    }
}
