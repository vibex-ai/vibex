//! Deterministic offline [`MockWire`] and [`MockLiveCortexBackend`] for unit
//! tests, CI harnesses, and `--probe` contract verification without any network.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::backend::{
    EncodedVisualFrame, LiveCortexBackend, LiveCortexEvent, LiveCortexEventStream, LiveCortexInit,
    LiveCortexTier, LiveToolResult,
};
use crate::error::{RealtimeError, RealtimeResult};
use crate::wire::{RealtimeOutbound, RealtimeWire, WireDecodeOutcome};

/// Simple JSON echo/mock wire codec used with loopback WebSocket fixtures.
#[derive(Debug, Default)]
pub struct MockWire;

impl RealtimeWire for MockWire {
    fn protocol_id(&self) -> &'static str {
        "mock"
    }

    fn setup_messages(&mut self, init: &LiveCortexInit) -> Vec<Value> {
        vec![json!({
            "type": "mock.setup",
            "instructions_len": init.instructions.len(),
            "tool_count": init.tools.len(),
        })]
    }

    fn encode(&mut self, outbound: RealtimeOutbound) -> Vec<Value> {
        match outbound {
            RealtimeOutbound::Audio16k(pcm) => vec![json!({
                "type": "mock.audio",
                "samples": pcm.len(),
            })],
            RealtimeOutbound::Frame(frame) => vec![json!({
                "type": "mock.frame",
                "width": frame.width,
                "height": frame.height,
                "fingerprint": frame.fingerprint,
            })],
            RealtimeOutbound::Text(text) => vec![json!({
                "type": "mock.text",
                "text": text,
            })],
            RealtimeOutbound::ToolResults(results) => vec![json!({
                "type": "mock.tool_results",
                "count": results.len(),
            })],
            RealtimeOutbound::Interrupt { .. } => vec![json!({ "type": "mock.interrupt" })],
        }
    }

    fn decode(&mut self, frame: Value) -> RealtimeResult<Vec<WireDecodeOutcome>> {
        match frame.get("type").and_then(Value::as_str) {
            Some("mock.ready") => Ok(vec![WireDecodeOutcome::SetupComplete]),
            Some("mock.say") => Ok(vec![WireDecodeOutcome::Event(
                LiveCortexEvent::OutputTextDelta {
                    text: frame
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    is_final: true,
                },
            )]),
            Some("mock.done") => Ok(vec![WireDecodeOutcome::Event(
                LiveCortexEvent::TurnComplete,
            )]),
            _ => Ok(Vec::new()),
        }
    }

    fn cancel_response(&self, _response_id: Option<&str>) -> Option<Value> {
        Some(json!({ "type": "mock.interrupt" }))
    }
}

/// Scripted reaction emitted by [`MockLiveCortexBackend`].
#[derive(Debug, Clone)]
pub enum MockScriptedStep {
    /// Emitted immediately after `start()`.
    OnStart(Vec<LiveCortexEvent>),
    /// Emitted when `send_text()` receives a message.
    OnText(Vec<LiveCortexEvent>),
    /// Emitted when `send_tool_results()` is called.
    OnToolResults(Vec<LiveCortexEvent>),
}

#[derive(Debug, Default)]
pub struct MockBackendRecorder {
    pub init: Option<LiveCortexInit>,
    pub received_texts: Vec<String>,
    pub received_frames: usize,
    pub received_audio_samples: usize,
    pub received_tool_results: Vec<Vec<LiveToolResult>>,
    pub interrupt_count: usize,
    pub closed: bool,
}

/// In-memory deterministic [`LiveCortexBackend`] for offline runtime & Bot tests.
#[derive(Debug)]
pub struct MockLiveCortexBackend {
    tier: LiveCortexTier,
    on_start: Vec<LiveCortexEvent>,
    on_text: VecDeque<Vec<LiveCortexEvent>>,
    on_tool_results: VecDeque<Vec<LiveCortexEvent>>,
    tx: Option<mpsc::Sender<LiveCortexEvent>>,
    recorder: Arc<Mutex<MockBackendRecorder>>,
}

impl MockLiveCortexBackend {
    pub fn new(steps: Vec<MockScriptedStep>) -> Self {
        let mut on_start = Vec::new();
        let mut on_text = VecDeque::new();
        let mut on_tool_results = VecDeque::new();
        for step in steps {
            match step {
                MockScriptedStep::OnStart(events) => on_start.extend(events),
                MockScriptedStep::OnText(events) => on_text.push_back(events),
                MockScriptedStep::OnToolResults(events) => on_tool_results.push_back(events),
            }
        }
        Self {
            tier: LiveCortexTier::NativeFullDuplex,
            on_start,
            on_text,
            on_tool_results,
            tx: None,
            recorder: Arc::new(Mutex::new(MockBackendRecorder::default())),
        }
    }

    pub fn recorder(&self) -> Arc<Mutex<MockBackendRecorder>> {
        Arc::clone(&self.recorder)
    }

    async fn emit(&self, events: Vec<LiveCortexEvent>) -> RealtimeResult<()> {
        let Some(tx) = &self.tx else {
            return Err(RealtimeError::Closed(
                "mock backend not started".to_string(),
            ));
        };
        for event in events {
            let _ = tx.send(event).await;
        }
        Ok(())
    }
}

#[async_trait]
impl LiveCortexBackend for MockLiveCortexBackend {
    fn tier(&self) -> LiveCortexTier {
        self.tier
    }

    async fn start(&mut self, init: LiveCortexInit) -> RealtimeResult<LiveCortexEventStream> {
        let (tx, rx) = mpsc::channel(128);
        self.tx = Some(tx);
        if let Ok(mut rec) = self.recorder.lock() {
            rec.init = Some(init);
        }
        let initial = std::mem::take(&mut self.on_start);
        if !initial.is_empty() {
            self.emit(initial).await?;
        }
        Ok(LiveCortexEventStream::new(rx))
    }

    async fn send_audio_16k(&mut self, pcm: Vec<i16>) -> RealtimeResult<()> {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.received_audio_samples += pcm.len();
        }
        Ok(())
    }

    async fn send_frame(&mut self, _frame: EncodedVisualFrame) -> RealtimeResult<()> {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.received_frames += 1;
        }
        Ok(())
    }

    async fn send_text(&mut self, text: String) -> RealtimeResult<()> {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.received_texts.push(text.clone());
        }
        if let Some(events) = self.on_text.pop_front() {
            self.emit(events).await?;
        } else {
            self.emit(vec![
                LiveCortexEvent::OutputTextDelta {
                    text: format!("Mock reply: {text}"),
                    is_final: true,
                },
                LiveCortexEvent::TurnComplete,
            ])
            .await?;
        }
        Ok(())
    }

    async fn send_tool_results(&mut self, results: Vec<LiveToolResult>) -> RealtimeResult<()> {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.received_tool_results.push(results);
        }
        if let Some(events) = self.on_tool_results.pop_front() {
            self.emit(events).await?;
        } else {
            self.emit(vec![LiveCortexEvent::TurnComplete]).await?;
        }
        Ok(())
    }

    async fn interrupt(&mut self) -> RealtimeResult<()> {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.interrupt_count += 1;
        }
        self.emit(vec![LiveCortexEvent::Interrupted]).await
    }

    async fn close(&mut self) -> RealtimeResult<()> {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.closed = true;
        }
        self.tx = None;
        Ok(())
    }
}
