//! Default [`LiveCortexBackend`] implementation backed directly by the Bot's
//! own configured `AgentManager` runtime (`bot.default_runtime` / direct-topic
//! runtime selection).
//!
//! This allows Live Co-Pilot to work out of the box with zero extra realtime or
//! gateway model configuration across every supported Agent (`antigravity`,
//! `claude`, `codex`, `opencode`, `gemini`, etc.) and every `RuntimeAuthSource`
//! (`AgentAccount`, `ProviderProfile`, `ModelRoute`).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use vibex_core::{
    BotId, BotWaitId, CreateAgentSessionRequest, MessageAttachment, MessageProvenance,
    SendAgentMessageRequest, SessionRuntimeSelection, TimelinePayload, UserMessageDelivery,
    VibexSessionId, WorkspaceMode, unix_timestamp_ms,
};
use vibex_desktop_model::SpeechAcceleration;
use vibex_realtime::{
    CAPTURE_SAMPLE_RATE_HZ, ComposedSttEndpoint, EchoGate, EncodedVisualFrame, LiveCortexBackend,
    LiveCortexEvent, LiveCortexEventStream, LiveCortexInit, LiveCortexTier, LiveToolCall,
    LiveToolDef, LiveToolResult, LocalVadConfig, RealtimeError, RealtimeResult,
    parse_instant_local_command, pcm16_rms, transcribe_utterance, validate_loopback_base_url,
};
use vibex_speech::{SpeechEvent, SpeechService, SpeechTranscriptionSource, find_speech_model};

use crate::BotHandle;

const LIVE_TOOLS_OPEN_TAG: &str = "<vibex_live_tools>";
const LIVE_TOOLS_CLOSE_TAG: &str = "</vibex_live_tools>";
const MAX_RETAINED_TEMP_FRAMES: usize = 4;
const SILERO_VAD_SPEECH_PROB_THRESHOLD: f32 = 0.45;

static FRAME_SEQ: AtomicU64 = AtomicU64::new(1);

/// Speech-to-text mode used by [`BotAgentLiveBackend`].
#[derive(Clone)]
pub(crate) enum BotAgentSttMode {
    Off,
    Builtin {
        speech: Arc<SpeechService>,
        model_id: String,
        language: Option<String>,
    },
    Http(ComposedSttEndpoint),
}

#[derive(Debug, Default)]
struct BotAgentLiveState {
    session_id: Option<VibexSessionId>,
    desired_runtime: Option<SessionRuntimeSelection>,
    home_dir: Option<PathBuf>,
    system_prompt: String,
    latest_frame: Option<EncodedVisualFrame>,
    temp_frame_paths: Vec<PathBuf>,
}

struct ActiveAgentTurn {
    handle: JoinHandle<()>,
}

/// [`LiveCortexBackend`] that delegates vision + reasoning turns directly to
/// the Bot's configured Vibex Agent runtime (`AgentManager`), attaching the
/// latest screen frame as a JPEG image and reusing optional global STT.
pub(crate) struct BotAgentLiveBackend {
    bots: BotHandle,
    bot_id: BotId,
    stt: BotAgentSttMode,
    vad: LocalVadConfig,
    echo_gate: EchoGate,
    speech_buffer: Vec<i16>,
    speech_chunks: usize,
    silence_chunks: usize,
    in_speech: bool,
    clock_ms: i64,
    event_tx: Option<mpsc::Sender<LiveCortexEvent>>,
    state: Arc<Mutex<BotAgentLiveState>>,
    in_flight_turn: Arc<std::sync::Mutex<Option<ActiveAgentTurn>>>,
    in_flight_stt: Option<JoinHandle<()>>,
    download_watcher_task: Option<JoinHandle<()>>,
}

impl BotAgentLiveBackend {
    pub(crate) fn new(
        bots: BotHandle,
        bot_id: BotId,
        stt: BotAgentSttMode,
        vad: LocalVadConfig,
    ) -> RealtimeResult<Self> {
        if let BotAgentSttMode::Http(stt_cfg) = &stt
            && stt_cfg.local_loopback_only
        {
            validate_loopback_base_url(&stt_cfg.base_url)?;
        }
        Ok(Self {
            bots,
            bot_id,
            stt,
            vad,
            echo_gate: EchoGate::default(),
            speech_buffer: Vec::new(),
            speech_chunks: 0,
            silence_chunks: 0,
            in_speech: false,
            clock_ms: 0,
            event_tx: None,
            state: Arc::new(Mutex::new(BotAgentLiveState::default())),
            in_flight_turn: Arc::new(std::sync::Mutex::new(None)),
            in_flight_stt: None,
            download_watcher_task: None,
        })
    }

    fn cancel_in_flight(&mut self) -> bool {
        if let Some(stt_handle) = self.in_flight_stt.take() {
            stt_handle.abort();
        }
        replace_active_turn(&self.in_flight_turn, None)
    }

    fn spawn_agent_turn(&mut self, prompt_text: String, attach_frame: bool) -> RealtimeResult<()> {
        let Some(event_tx) = self.event_tx.clone() else {
            return Err(RealtimeError::Closed(
                "bot default live backend is not started".to_string(),
            ));
        };
        let _ = replace_active_turn(&self.in_flight_turn, None);

        let bots = self.bots.clone();
        let state = Arc::clone(&self.state);
        let handle = tokio::spawn(async move {
            if let Err(err) =
                execute_agent_turn(&bots, &state, prompt_text, attach_frame, &event_tx).await
            {
                let _ = event_tx
                    .send(LiveCortexEvent::Error {
                        code: err.code().to_string(),
                        message: err.to_string(),
                        fatal: false,
                    })
                    .await;
                let _ = event_tx.send(LiveCortexEvent::TurnComplete).await;
            }
        });
        let _ = replace_active_turn(&self.in_flight_turn, Some(ActiveAgentTurn { handle }));
        Ok(())
    }

    fn spawn_stt_then_agent(&mut self, utterance_pcm: Vec<i16>) -> RealtimeResult<()> {
        if matches!(self.stt, BotAgentSttMode::Off) {
            return Ok(());
        }
        // While the built-in offline speech model is still downloading in the
        // background, skip transcribing silently (the session already surfaced
        // a background-download notice on startup) instead of emitting repeated
        // errors on every spoken syllable. Once installation completes, the
        // very next utterance automatically transcribes without restarting.
        if let BotAgentSttMode::Builtin {
            speech, model_id, ..
        } = &self.stt
            && !speech.is_builtin_model_ready(model_id)
        {
            return Ok(());
        }
        let Some(event_tx) = self.event_tx.clone() else {
            return Err(RealtimeError::Closed(
                "bot default live backend is not started".to_string(),
            ));
        };
        // Only supersede any previous pending STT job — NEVER cancel an active
        // agent/tool turn until STT confirms non-empty meaningful speech, so
        // ambient noise, keystrokes, or breaths never silently kill tool turns.
        if let Some(prev_stt) = self.in_flight_stt.take() {
            prev_stt.abort();
        }

        let stt_mode = self.stt.clone();
        let bots = self.bots.clone();
        let state = Arc::clone(&self.state);
        let turn_slot = Arc::clone(&self.in_flight_turn);
        let handle = tokio::spawn(async move {
            let transcript_res = match stt_mode {
                BotAgentSttMode::Off => Ok(String::new()),
                BotAgentSttMode::Http(stt_cfg) => transcribe_utterance(&stt_cfg, &utterance_pcm)
                    .await
                    .map_err(|e| (e.code().to_string(), e.to_string())),
                BotAgentSttMode::Builtin {
                    speech,
                    model_id,
                    language,
                } => speech
                    .transcribe_pcm_16k(
                        &utterance_pcm,
                        &SpeechTranscriptionSource::Builtin {
                            model_id,
                            acceleration: SpeechAcceleration::Auto,
                            idle_unload_secs: SpeechService::default_idle_unload_secs(),
                            language,
                        },
                    )
                    .await
                    .map_err(|e| ("stt_unavailable".to_string(), e.to_string())),
            };

            match transcript_res {
                Ok(transcript) => {
                    let trimmed = transcript.trim().to_string();
                    if !has_meaningful_transcript(&trimmed) {
                        return;
                    }
                    let _ = event_tx
                        .send(LiveCortexEvent::InputTranscriptDelta {
                            text: trimmed.clone(),
                            is_final: true,
                        })
                        .await;
                    // Instant local commands (hard stop, clear overlay, scroll)
                    // are executed directly by the Live Co-Pilot event loop and
                    // do not need a redundant LLM turn.
                    if parse_instant_local_command(&trimmed).is_some() {
                        return;
                    }
                    // Confirmed real user speech supersedes any still-running
                    // earlier agent turn cleanly.
                    let had_running_turn = replace_active_turn(&turn_slot, None);
                    if had_running_turn && let Some(sid) = state.lock().await.session_id.clone() {
                        let _ = bots.agent_manager().interrupt(&sid).await;
                    }
                    let turn_bots = bots.clone();
                    let turn_state = Arc::clone(&state);
                    let turn_tx = event_tx.clone();
                    let turn_handle = tokio::spawn(async move {
                        if let Err(err) =
                            execute_agent_turn(&turn_bots, &turn_state, trimmed, true, &turn_tx)
                                .await
                        {
                            let _ = turn_tx
                                .send(LiveCortexEvent::Error {
                                    code: err.code().to_string(),
                                    message: err.to_string(),
                                    fatal: false,
                                })
                                .await;
                            let _ = turn_tx.send(LiveCortexEvent::TurnComplete).await;
                        }
                    });
                    let _ = replace_active_turn(
                        &turn_slot,
                        Some(ActiveAgentTurn {
                            handle: turn_handle,
                        }),
                    );
                }
                Err((code, message)) => {
                    let _ = event_tx
                        .send(LiveCortexEvent::Error {
                            code,
                            message,
                            fatal: false,
                        })
                        .await;
                }
            }
        });
        self.in_flight_stt = Some(handle);
        Ok(())
    }
}

impl Drop for BotAgentLiveBackend {
    fn drop(&mut self) {
        self.cancel_in_flight();
        if let Some(watcher) = self.download_watcher_task.take() {
            watcher.abort();
        }
        if let Ok(mut st) = self.state.try_lock() {
            let sid = st.session_id.take();
            let paths = std::mem::take(&mut st.temp_frame_paths);
            cleanup_temp_frames_sync(&paths);
            if let Some(session_id) = sid {
                self.bots
                    .clear_ephemeral_live_session(&self.bot_id, &session_id);
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let manager = self.bots.agent_manager();
                    handle.spawn(async move {
                        let _ = manager.interrupt(&session_id).await;
                        let _ = manager.delete_session(&session_id).await;
                    });
                }
            }
        }
    }
}

#[async_trait]
impl LiveCortexBackend for BotAgentLiveBackend {
    fn tier(&self) -> LiveCortexTier {
        LiveCortexTier::ComposedStreaming
    }

    async fn start(&mut self, init: LiveCortexInit) -> RealtimeResult<LiveCortexEventStream> {
        self.cancel_in_flight();

        let (bot, desired_runtime, home_dir) = self
            .bots
            .resolve_live_copilot_agent_target(&self.bot_id)
            .await
            .map_err(|e| RealtimeError::Connection(e.to_string()))?;

        let manager = self.bots.agent_manager();
        let ephemeral = manager
            .create_session(CreateAgentSessionRequest {
                runtime: desired_runtime.clone(),
                workspace_root: home_dir.to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some(format!("{} Bot SayGo", bot.name)),
                safety: Some(bot.safety.clone()),
                session_id: None,
                defer_runtime_materialization: true,
                tools: bot.tools.clone(),
                side_chat_parent_session_id: None,
            })
            .await
            .map_err(|e| RealtimeError::Connection(e.to_string()))?;

        self.bots
            .link_ephemeral_live_session(&self.bot_id, &ephemeral.id);

        let system_prompt = build_agent_live_prompt(&init.instructions, &init.tools);

        let (tx, rx) = mpsc::channel(256);
        self.event_tx = Some(tx.clone());

        if let Some(prev) = self.download_watcher_task.take() {
            prev.abort();
        }
        if let BotAgentSttMode::Builtin {
            speech, model_id, ..
        } = &self.stt
            && !speech.is_builtin_model_ready(model_id)
        {
            let speech_dl = Arc::clone(speech);
            let mid = model_id.clone();
            let model_name = find_speech_model(&mid)
                .map(|m| m.name)
                .unwrap_or_else(|| mid.clone());
            let _ = speech_dl.start_model_download(mid.clone()).await;
            let _ = tx
                .send(LiveCortexEvent::Error {
                    code: "stt_downloading".to_string(),
                    message: format!(
                        "正在后台下载离线语音识别模型（{model_name}），下载安装完成后即可直接语音对话；下载期间可先通过文字输入协同。"
                    ),
                    fatal: false,
                })
                .await;

            let mut sub = speech_dl.subscribe_events();
            let tx_watch = tx;
            self.download_watcher_task = Some(tokio::spawn(async move {
                loop {
                    match sub.recv().await {
                        Ok(SpeechEvent::StatusChanged(snap)) => {
                            let installed = snap.runtime_installed
                                && snap.models.iter().any(|m| m.entry.id == mid && m.installed);
                            if installed && snap.download.is_none() {
                                speech_dl
                                    .prepare_model_if_installed(
                                        &mid,
                                        SpeechAcceleration::Auto,
                                        SpeechService::default_idle_unload_secs(),
                                    )
                                    .await;
                                let _ = tx_watch
                                    .send(LiveCortexEvent::Error {
                                        code: "stt_ready".to_string(),
                                        message: format!(
                                            "语音识别模型（{model_name}）下载安装完成，现在可以直接说话进行实时协同对话。"
                                        ),
                                        fatal: false,
                                    })
                                    .await;
                                break;
                            }
                            if snap.download.is_none()
                                && let Some(err) = snap.last_error
                            {
                                let _ = tx_watch
                                    .send(LiveCortexEvent::Error {
                                        code: "stt_download_failed".to_string(),
                                        message: format!("离线语音模型下载失败：{err}"),
                                        fatal: false,
                                    })
                                    .await;
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if speech_dl.is_builtin_model_ready(&mid) {
                                speech_dl
                                    .prepare_model_if_installed(
                                        &mid,
                                        SpeechAcceleration::Auto,
                                        SpeechService::default_idle_unload_secs(),
                                    )
                                    .await;
                                let _ = tx_watch
                                    .send(LiveCortexEvent::Error {
                                        code: "stt_ready".to_string(),
                                        message: format!(
                                            "语音识别模型（{model_name}）下载安装完成，现在可以直接说话进行实时协同对话。"
                                        ),
                                        fatal: false,
                                    })
                                    .await;
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }));
        }

        let mut st = self.state.lock().await;
        st.session_id = Some(ephemeral.id);
        st.desired_runtime = Some(desired_runtime);
        st.home_dir = Some(home_dir);
        st.system_prompt = system_prompt;
        st.latest_frame = None;
        st.temp_frame_paths.clear();

        Ok(LiveCortexEventStream::new(rx))
    }

    async fn send_audio_16k(&mut self, pcm: Vec<i16>) -> RealtimeResult<()> {
        if self.event_tx.is_none() {
            return Err(RealtimeError::Closed(
                "bot default live backend is not started".to_string(),
            ));
        }
        if pcm.is_empty() || matches!(self.stt, BotAgentSttMode::Off) {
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

        // Prefer Silero VAD speech probability when the built-in worker has VAD loaded,
        // falling back gracefully to local RMS energy thresholding otherwise.
        let is_speech_chunk = match &self.stt {
            BotAgentSttMode::Builtin { speech, .. } => {
                match speech.score_live_vad_chunk(&pcm).await {
                    Some(probs) if !probs.is_empty() => probs
                        .into_iter()
                        .any(|p| p >= SILERO_VAD_SPEECH_PROB_THRESHOLD),
                    _ => pcm16_rms(&pcm) >= self.vad.speech_rms_threshold,
                }
            }
            _ => pcm16_rms(&pcm) >= self.vad.speech_rms_threshold,
        };

        if is_speech_chunk {
            if !self.in_speech {
                // Buffer candidate speech first without aborting in-flight tool
                // turns or bumping scene_generation; cancellation only happens
                // after STT confirms real spoken text (or on active TTS barge-in
                // handled above by EchoGate).
                self.in_speech = true;
                self.speech_chunks = 0;
                self.silence_chunks = 0;
                self.speech_buffer.clear();
            }
            self.speech_chunks += 1;
            self.silence_chunks = 0;
            self.speech_buffer.extend_from_slice(&pcm);
            if self.speech_chunks >= self.vad.max_utterance_chunks {
                let utterance = std::mem::take(&mut self.speech_buffer);
                self.in_speech = false;
                self.speech_chunks = 0;
                self.silence_chunks = 0;
                self.spawn_stt_then_agent(utterance)?;
            }
        } else if self.in_speech {
            self.silence_chunks += 1;
            self.speech_buffer.extend_from_slice(&pcm);
            if self.silence_chunks >= self.vad.silence_commit_chunks {
                let utterance = std::mem::take(&mut self.speech_buffer);
                let enough = self.speech_chunks >= self.vad.min_utterance_chunks;
                self.in_speech = false;
                self.speech_chunks = 0;
                self.silence_chunks = 0;
                if enough {
                    self.spawn_stt_then_agent(utterance)?;
                }
            }
        }
        Ok(())
    }

    async fn send_frame(&mut self, frame: EncodedVisualFrame) -> RealtimeResult<()> {
        if self.event_tx.is_none() {
            return Err(RealtimeError::Closed(
                "bot default live backend is not started".to_string(),
            ));
        }
        self.state.lock().await.latest_frame = Some(frame);
        Ok(())
    }

    async fn send_text(&mut self, text: String) -> RealtimeResult<()> {
        self.spawn_agent_turn(text, true)
    }

    async fn send_tool_results(&mut self, results: Vec<LiveToolResult>) -> RealtimeResult<()> {
        let encoded: Vec<Value> = results
            .into_iter()
            .map(|r| {
                json!({
                    "call_id": r.call_id,
                    "name": r.name,
                    "ok": !r.is_error,
                    "output": r.output,
                })
            })
            .collect();
        let summary_json = serde_json::to_string(&encoded).unwrap_or_else(|_| "[]".to_string());
        let prompt = format!(
            "<vibex_live_tool_results>\n{summary_json}\n</vibex_live_tool_results>\nRespond concisely to the user based on the tool outcome."
        );
        self.spawn_agent_turn(prompt, true)
    }

    async fn interrupt(&mut self) -> RealtimeResult<()> {
        self.echo_gate.flush_playback();
        self.cancel_in_flight();
        self.speech_buffer.clear();
        self.in_speech = false;
        self.speech_chunks = 0;
        self.silence_chunks = 0;
        if let BotAgentSttMode::Builtin { speech, .. } = &self.stt {
            speech.reset_live_vad().await;
        }
        let sid = self.state.lock().await.session_id.clone();
        if let Some(session_id) = sid {
            let manager = self.bots.agent_manager();
            tokio::spawn(async move {
                let _ = manager.interrupt(&session_id).await;
            });
        }
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(LiveCortexEvent::Interrupted).await;
        }
        Ok(())
    }

    async fn close(&mut self) -> RealtimeResult<()> {
        self.cancel_in_flight();
        self.event_tx = None;
        if let BotAgentSttMode::Builtin { speech, .. } = &self.stt {
            speech.reset_live_vad().await;
        }
        let (sid, paths) = {
            let mut st = self.state.lock().await;
            (
                st.session_id.take(),
                std::mem::take(&mut st.temp_frame_paths),
            )
        };
        cleanup_temp_frames_sync(&paths);
        if let Some(session_id) = sid {
            let manager = self.bots.agent_manager();
            let _ = manager.interrupt(&session_id).await;
            let _ = manager.delete_session(&session_id).await;
        }
        Ok(())
    }
}

fn replace_active_turn(
    slot: &std::sync::Mutex<Option<ActiveAgentTurn>>,
    next: Option<ActiveAgentTurn>,
) -> bool {
    let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
    let prev = std::mem::replace(&mut *guard, next);
    if let Some(prev_turn) = prev {
        let was_running = !prev_turn.handle.is_finished();
        prev_turn.handle.abort();
        was_running
    } else {
        false
    }
}

/// Returns `true` when an STT transcript contains at least one letter or digit
/// (Unicode-aware, including CJK), filtering out blank or punctuation-only
/// noise bursts produced by keystrokes, clicks, or breathing.
fn has_meaningful_transcript(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

fn build_agent_live_prompt(base_instructions: &str, tools: &[LiveToolDef]) -> String {
    let tool_specs = if tools.is_empty() {
        "- `live_find`, `live_act`, `live_draw`, `live_check`, `live_delegate_work`, `live_memory_save`, `live_say`"
            .to_string()
    } else {
        tools
            .iter()
            .map(|t| {
                let schema =
                    serde_json::to_string(&t.parameters).unwrap_or_else(|_| "{}".to_string());
                format!("- `{}`: {} | parameters: `{schema}`", t.name, t.description)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!(
        "{base_instructions}\n\n\
         <vibex_live_tools_protocol>\n\
         You are running inside Vibex Bot SayGo using the Bot's default Agent runtime.\n\
         - Keep replies concise, grounded in the attached screenshot when present, and direct (1-3 sentences).\n\
         - Desktop inspection and GUI control MUST go exclusively through the `<vibex_live_tools>` tools below. NEVER run `cua-driver`, `xdotool`, `ydotool`, `wtype`, or other desktop-automation CLI commands in bash/terminal during SayGo (Vibex manages its desktop helper internally; standalone `cua-driver` daemons are not running).\n\
         - Standard desktop workflow: call `live_find` first (omit `app_id` to list running apps, or pass canonical `app_id` to inspect windows and `element_ref` controls), then call `live_act` with `app_id` and `steps` (prefer `element_ref` from `live_find`, or grounded `x`/`y` screen coordinates with `foreground: true` for cross-window clicks or drags).\n\
         - Available Bot SayGo tools & exact JSON argument schemas:\n\
         {tool_specs}\n\
         - To invoke one or more Bot SayGo tools, append ONE XML block at the very end of your message:\n\
         {LIVE_TOOLS_OPEN_TAG}\n\
         [{{\"name\":\"live_find\",\"arguments\":{{\"app_id\":\"google-chrome\",\"query\":\"tab bar\"}}}}]\n\
         {LIVE_TOOLS_CLOSE_TAG}\n\
         - Example desktop action batch:\n\
         {LIVE_TOOLS_OPEN_TAG}\n\
         [{{\"name\":\"live_act\",\"arguments\":{{\"app_id\":\"google-chrome\",\"foreground\":true,\"steps\":[{{\"kind\":\"click\",\"element_ref\":\"c1-12\"}},{{\"kind\":\"press_key\",\"key\":\"Enter\"}}]}}}}]\n\
         {LIVE_TOOLS_CLOSE_TAG}\n\
         - Omit {LIVE_TOOLS_OPEN_TAG} when no Bot SayGo tool call is needed.\n\
         </vibex_live_tools_protocol>"
    )
}

async fn execute_agent_turn(
    bots: &BotHandle,
    state: &Arc<Mutex<BotAgentLiveState>>,
    prompt_text: String,
    attach_frame: bool,
    event_tx: &mpsc::Sender<LiveCortexEvent>,
) -> RealtimeResult<()> {
    let (session_id, desired_runtime, system_prompt, attachments) = {
        let mut st = state.lock().await;
        let session_id = st.session_id.clone().ok_or_else(|| {
            RealtimeError::Closed("live agent session not initialized".to_string())
        })?;
        let desired_runtime = st.desired_runtime.clone().ok_or_else(|| {
            RealtimeError::Closed("live agent runtime not initialized".to_string())
        })?;
        let system_prompt = st.system_prompt.clone();

        let mut attachments = Vec::new();
        if attach_frame
            && let Some(home_dir) = st.home_dir.clone()
            && let Some(frame) = st.latest_frame.clone()
            && !frame.jpeg_bytes.is_empty()
            && let Ok(frame_path) = write_temp_live_frame(&home_dir, &frame.jpeg_bytes)
        {
            let uri = url::Url::from_file_path(&frame_path)
                .map(|u| u.to_string())
                .unwrap_or_else(|_| format!("file://{}", frame_path.display()));
            attachments.push(MessageAttachment {
                label: if frame.crop_bounds.is_some() {
                    "live-circle-crop.jpg".to_string()
                } else {
                    "live-screen.jpg".to_string()
                },
                mime_type: Some("image/jpeg".to_string()),
                uri: Some(uri),
                inline_text_offset: None,
            });
            st.temp_frame_paths.push(frame_path);
            if st.temp_frame_paths.len() > MAX_RETAINED_TEMP_FRAMES {
                let overflow = st.temp_frame_paths.len() - MAX_RETAINED_TEMP_FRAMES;
                let stale: Vec<PathBuf> = st.temp_frame_paths.drain(0..overflow).collect();
                cleanup_temp_frames_sync(&stale);
            }
        }
        (session_id, desired_runtime, system_prompt, attachments)
    };

    let manager = bots.agent_manager();
    let mut live_rx = manager.subscribe();
    let stream_sid = session_id.clone();
    let stream_tx = event_tx.clone();
    let streamed_raw_buf = Arc::new(Mutex::new(String::new()));
    let streamed_raw_clone = Arc::clone(&streamed_raw_buf);

    // Stream visible prose chunks to the floating pill while holding back the
    // trailing `<vibex_live_tools>` tag prefix so raw JSON never flashes on screen.
    let forwarder = tokio::spawn(async move {
        let mut raw = String::new();
        let mut emitted_bytes = 0usize;
        let mut tools_started = false;
        let holdback = LIVE_TOOLS_OPEN_TAG.len();

        loop {
            match live_rx.recv().await {
                Ok(ev) => {
                    if ev.session_id != stream_sid {
                        continue;
                    }
                    if let TimelinePayload::AgentMessageDelta(delta) = ev.item.payload {
                        if delta.text_delta.is_empty() {
                            continue;
                        }
                        raw.push_str(&delta.text_delta);
                        *streamed_raw_clone.lock().await = raw.clone();

                        if tools_started {
                            continue;
                        }
                        if let Some(tag_pos) = raw.find(LIVE_TOOLS_OPEN_TAG) {
                            tools_started = true;
                            if tag_pos > emitted_bytes {
                                let chunk = raw[emitted_bytes..tag_pos].to_string();
                                emitted_bytes = tag_pos;
                                if !chunk.is_empty() {
                                    let _ = stream_tx
                                        .send(LiveCortexEvent::OutputTextDelta {
                                            text: chunk,
                                            is_final: false,
                                        })
                                        .await;
                                }
                            }
                            continue;
                        }
                        let mut safe_end = raw.len().saturating_sub(holdback);
                        while safe_end > emitted_bytes && !raw.is_char_boundary(safe_end) {
                            safe_end -= 1;
                        }
                        if safe_end > emitted_bytes {
                            let chunk = raw[emitted_bytes..safe_end].to_string();
                            emitted_bytes = safe_end;
                            if !chunk.is_empty() {
                                let _ = stream_tx
                                    .send(LiveCortexEvent::OutputTextDelta {
                                        text: chunk,
                                        is_final: false,
                                    })
                                    .await;
                            }
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let reasoning_effort = desired_runtime.reasoning_effort.clone();
    let send_res = manager
        .send_message(SendAgentMessageRequest {
            session_id,
            message_idempotency_key: format!("bot-live-{}", BotWaitId::new().as_str()),
            desired_runtime,
            text: prompt_text,
            attachments,
            mentions: Vec::new(),
            reasoning_effort,
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: Some(system_prompt),
            provenance: MessageProvenance::human_input(),
        })
        .await;

    forwarder.abort();

    let items = send_res.map_err(|e| RealtimeError::Connection(e.to_string()))?;
    let final_raw = items
        .iter()
        .rev()
        .find_map(|item| match &item.payload {
            TimelinePayload::AgentMessage(msg) if !msg.text.trim().is_empty() => {
                Some(msg.text.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            streamed_raw_buf
                .try_lock()
                .map(|g| g.clone())
                .unwrap_or_default()
        });

    let (visible_text, tool_calls) = parse_live_tool_blocks(&final_raw);
    if !visible_text.is_empty() {
        let _ = event_tx
            .send(LiveCortexEvent::OutputTextDelta {
                text: visible_text,
                is_final: true,
            })
            .await;
    }

    if !tool_calls.is_empty() {
        let _ = event_tx.send(LiveCortexEvent::ToolCalls(tool_calls)).await;
    } else {
        let _ = event_tx.send(LiveCortexEvent::TurnComplete).await;
    }

    Ok(())
}

fn write_temp_live_frame(home_dir: &Path, jpeg_bytes: &[u8]) -> std::io::Result<PathBuf> {
    write_temp_live_frame_at_ts(home_dir, jpeg_bytes, unix_timestamp_ms())
}

fn write_temp_live_frame_at_ts(
    home_dir: &Path,
    jpeg_bytes: &[u8],
    ts_ms: i64,
) -> std::io::Result<PathBuf> {
    let dir = home_dir.join(".vibex-live");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(&dir)?;
    }

    let pid = std::process::id();
    for _ in 0..64 {
        let seq = FRAME_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("frame-{ts_ms}-{pid}-{seq}.jpg"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&path);
                        return Err(error);
                    }
                }
                if let Err(error) = file.write_all(jpeg_bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique live frame file in {}",
            dir.display()
        ),
    ))
}

fn cleanup_temp_frames_sync(paths: &[PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

/// Extracts structured `<vibex_live_tools>...</vibex_live_tools>` JSON tool calls
/// from an Agent reply and returns `(clean_visible_prose, tool_calls)`.
pub(crate) fn parse_live_tool_blocks(raw: &str) -> (String, Vec<LiveToolCall>) {
    let mut visible = String::with_capacity(raw.len());
    let mut calls = Vec::new();
    let mut cursor = raw;
    let mut seq = 1usize;

    while let Some(start) = cursor.find(LIVE_TOOLS_OPEN_TAG) {
        visible.push_str(&cursor[..start]);
        let after_open = &cursor[start + LIVE_TOOLS_OPEN_TAG.len()..];
        let Some(end) = after_open.find(LIVE_TOOLS_CLOSE_TAG) else {
            // Unclosed tag — keep remaining text only if it does not look like raw JSON.
            let remainder = after_open.trim();
            if !remainder.starts_with('[') && !remainder.starts_with('{') {
                visible.push_str(&cursor[start..]);
            }
            cursor = "";
            break;
        };
        let inner = strip_code_fences(after_open[..end].trim());
        if let Ok(parsed) = serde_json::from_str::<Value>(inner) {
            let items: Vec<Value> = match parsed {
                Value::Array(arr) => arr,
                obj @ Value::Object(_) => vec![obj],
                _ => Vec::new(),
            };
            for item in items {
                if let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let call_id = item
                        .get("call_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("agent_live_tc_{seq}"));
                    seq += 1;
                    let arguments = item.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    calls.push(LiveToolCall {
                        call_id,
                        name: name.to_string(),
                        arguments,
                    });
                }
            }
        }
        cursor = &after_open[end + LIVE_TOOLS_CLOSE_TAG.len()..];
    }

    visible.push_str(cursor);
    (visible.trim().to_string(), calls)
}

fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let after_lang = rest.find('\n').map(|idx| &rest[idx + 1..]).unwrap_or(rest);
    after_lang
        .trim()
        .strip_suffix("```")
        .map(str::trim)
        .unwrap_or(after_lang.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_live_tool_blocks_handles_prose_only_array_object_and_fences() {
        let (text, calls) = parse_live_tool_blocks("I see the Submit button on the right.");
        assert_eq!(text, "I see the Submit button on the right.");
        assert!(calls.is_empty());

        let (text, calls) = parse_live_tool_blocks(
            "Pointing to the Save button now.\n<vibex_live_tools>\n[{\"name\":\"live_draw\",\"arguments\":{\"shapes\":[{\"kind\":\"label\",\"point\":[10,20],\"text\":\"Save\"}]}}]\n</vibex_live_tools>",
        );
        assert_eq!(text, "Pointing to the Save button now.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "live_draw");
        assert_eq!(calls[0].call_id, "agent_live_tc_1");

        let (text, calls) = parse_live_tool_blocks(
            "Done.\n<vibex_live_tools>\n```json\n{\"name\":\"live_memory_save\",\"arguments\":{\"scope\":\"long_term\",\"text\":\"Prefers dark mode\"}}\n```\n</vibex_live_tools>",
        );
        assert_eq!(text, "Done.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "live_memory_save");

        let (text, calls) = parse_live_tool_blocks(
            "Safe fallback.<vibex_live_tools>not valid json</vibex_live_tools>",
        );
        assert_eq!(text, "Safe fallback.");
        assert!(calls.is_empty());
    }

    #[test]
    fn build_agent_live_prompt_embeds_tool_schemas_and_forbids_cua_cli_fallback() {
        let defs = vibex_realtime::live_copilot_tool_defs();
        let prompt = build_agent_live_prompt("base rules", &defs);
        assert!(prompt.contains("\"app_id\""));
        assert!(prompt.contains("\"steps\""));
        assert!(prompt.contains("\"element_ref\""));
        assert!(prompt.contains("NEVER run `cua-driver`"));
        assert!(prompt.contains("live_find"));
        assert!(prompt.contains("live_act"));
    }

    #[test]
    fn has_meaningful_transcript_filters_empty_and_punctuation_noise() {
        assert!(!has_meaningful_transcript(""));
        assert!(!has_meaningful_transcript("   \n\t "));
        assert!(!has_meaningful_transcript("..."));
        assert!(!has_meaningful_transcript("。！？"));
        assert!(has_meaningful_transcript("好"));
        assert!(has_meaningful_transcript("把两个浏览器合并"));
        assert!(has_meaningful_transcript("ok"));
        assert!(has_meaningful_transcript("123"));
    }

    #[tokio::test]
    async fn replace_active_turn_only_reports_cancellation_for_live_turns() {
        let slot = std::sync::Mutex::new(None);
        assert!(!replace_active_turn(&slot, None));

        let pending = tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        });
        assert!(!replace_active_turn(
            &slot,
            Some(ActiveAgentTurn { handle: pending })
        ));
        assert!(replace_active_turn(&slot, None));
        assert!(!replace_active_turn(&slot, None));
    }

    #[test]
    fn write_temp_live_frame_enforces_0700_dir_0600_file_and_cleans_up() {
        let home = tempfile::tempdir().expect("tempdir");
        let jpeg = b"\xff\xd8\xff\xe0live-frame-bytes\xff\xd9";

        let frame_path = write_temp_live_frame(home.path(), jpeg).expect("write live frame");
        let live_dir = home.path().join(".vibex-live");
        assert_eq!(frame_path.parent(), Some(live_dir.as_path()));
        let file_name = frame_path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("frame file name");
        let pid_segment = format!("-{}-", std::process::id());
        assert!(
            file_name.starts_with("frame-")
                && file_name.contains(&pid_segment)
                && file_name.ends_with(".jpg"),
            "unexpected frame file name: {file_name}"
        );
        assert_eq!(std::fs::read(&frame_path).expect("read frame"), jpeg);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let dir_mode = std::fs::metadata(&live_dir)
                .expect("live dir metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, ".vibex-live directory must be 0700");

            let file_mode = std::fs::metadata(&frame_path)
                .expect("frame metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600, "live frame file must be 0600");

            // Pre-existing overly permissive .vibex-live must be tightened back to 0700.
            std::fs::set_permissions(&live_dir, std::fs::Permissions::from_mode(0o755))
                .expect("loosen live dir permissions");
            let second_frame =
                write_temp_live_frame(home.path(), b"second-frame").expect("write second frame");
            let tightened_mode = std::fs::metadata(&live_dir)
                .expect("tightened live dir metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(tightened_mode, 0o700, ".vibex-live must tighten to 0700");
            cleanup_temp_frames_sync(std::slice::from_ref(&second_frame));
            assert!(!second_frame.exists());
        }

        cleanup_temp_frames_sync(std::slice::from_ref(&frame_path));
        assert!(
            !frame_path.exists(),
            "cleanup_temp_frames_sync must remove frame file"
        );
    }

    #[test]
    fn write_temp_live_frame_retries_past_collisions_and_symlinks() {
        let home = tempfile::tempdir().expect("tempdir");
        let live_dir = home.path().join(".vibex-live");
        std::fs::create_dir_all(&live_dir).expect("create live dir");

        let sentinel = home.path().join("sentinel.jpg");
        std::fs::write(&sentinel, b"sentinel-frame").expect("write sentinel");

        let pid = std::process::id();
        let fixed_ts = 1_700_000_000_000i64;
        let base_seq = FRAME_SEQ.load(Ordering::Relaxed);
        let mut seeded = Vec::new();
        for offset in 0..8u64 {
            let seq = base_seq + offset;
            let candidate = live_dir.join(format!("frame-{fixed_ts}-{pid}-{seq}.jpg"));
            if offset % 2 == 0 {
                std::fs::write(&candidate, b"pre-existing-frame").expect("seed regular collision");
            } else {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&sentinel, &candidate)
                        .expect("seed symlink collision");
                }
                #[cfg(not(unix))]
                {
                    std::fs::write(&candidate, b"pre-existing-frame")
                        .expect("seed regular collision");
                }
            }
            seeded.push(candidate);
        }

        let created = write_temp_live_frame_at_ts(home.path(), b"fresh-jpeg", fixed_ts)
            .expect("must skip colliding regular files and symlinks");
        assert!(
            !seeded.contains(&created),
            "created frame must not overwrite any colliding path"
        );
        assert_eq!(
            std::fs::read(&created).expect("read created"),
            b"fresh-jpeg"
        );
        assert_eq!(
            std::fs::read(&sentinel).expect("read sentinel"),
            b"sentinel-frame",
            "symlink target must remain untouched"
        );
        assert_eq!(
            std::fs::read(&seeded[0]).expect("read seeded regular file"),
            b"pre-existing-frame",
            "pre-existing colliding frame must remain untouched"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let meta = std::fs::symlink_metadata(&created).expect("created metadata");
            assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        cleanup_temp_frames_sync(std::slice::from_ref(&created));
        assert!(!created.exists());

        // Exhausting all 64 retry attempts must fail with AlreadyExists.
        let exhausted_ts = 1_700_000_000_999i64;
        let exhausted_base = FRAME_SEQ.load(Ordering::Relaxed);
        for offset in 0..70u64 {
            let candidate = live_dir.join(format!(
                "frame-{exhausted_ts}-{pid}-{}.jpg",
                exhausted_base + offset
            ));
            std::fs::write(&candidate, b"occupied").expect("seed exhaustion collision");
        }
        let err = write_temp_live_frame_at_ts(home.path(), b"cannot-fit", exhausted_ts)
            .expect_err("exhausting 64 collisions must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    }
}
