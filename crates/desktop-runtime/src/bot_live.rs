//! Authoritative Bot Live Co-Pilot runtime owned by [`crate::DesktopRuntime`].
//!
//! Enforces:
//! - **Single-Bot Desktop Write Lease** (atomic mutual exclusion & handover);
//! - **Vendor-Agnostic `LiveCortexBackend` Resolution** (Tier 1 native realtime
//!   WebSockets including keyless local Omni servers + Tier 2 Model Gateway
//!   composed streaming + deterministic offline `MockLiveCortexBackend`);
//! - **Unified Safety Boundary** routing every desktop action through
//!   [`vibex_computer::ComputerService`] with `FloorController`, `SceneFence`,
//!   and anti-spoof `ConfirmGate`;
//! - **Dual-Cortex Integration** (`BotPromptBuilder::assemble_live_copilot`,
//!   Worker → Live Voice `authority=info_only` notifications, and redacted
//!   home-timeline archival on session end).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, oneshot};
use tokio::task::JoinHandle;
use vibex_bot::{BotPromptBuilder, BotPromptContext, LiveCoPilotPromptOptions, MemorySaveRequest};
use vibex_computer::driver::detect_platform;
use vibex_computer::error::codes as computer_codes;
use vibex_computer::tools::names as computer_tools;
use vibex_computer::{
    ComputerService, ComputerToolContext, EngineAgentCursorCommand, EngineDelivery,
    EngineDiffRequest, EngineDrag, EngineVerifyElementExpectation, EngineVerifyElementSelector,
    EngineVerifyPredicate, EngineVerifyRequest,
};
use vibex_config_switch::{ProviderConfigService, secrets};
use vibex_core::{
    BOT_LIVE_DEFAULT_IDLE_TIMEOUT_SECS, BOT_LIVE_MAX_IDLE_TIMEOUT_SECS,
    BOT_LIVE_MAX_OVERLAY_SHAPES, BOT_LIVE_MAX_SUMMARY_BULLETS, BOT_LIVE_MIN_IDLE_TIMEOUT_SECS,
    BOT_LIVE_SUMMARY_CORRELATION_PREFIX, BotAutonomyPreset, BotEvent, BotId, BotInputAuthority,
    BotItemId, BotItemStatus, BotLiveBackendSelection, BotLiveBrainSource,
    BotLiveCapabilitySupport, BotLiveCaptureScope, BotLiveCoPilotEvent, BotLiveCoPilotEventKind,
    BotLiveCoPilotMode, BotLiveCoPilotPhase, BotLiveCoPilotSnapshot, BotLiveConfirmResolution,
    BotLiveConfirmSource, BotLiveExpressionHint, BotLiveOverlayShape, BotLivePlatformCapabilities,
    BotLivePointerGesture, BotLiveSessionId, BotLiveSttConfig, BotLiveSummary,
    BotLiveTranscriptRole, BotLiveTtsConfig, BotMemoryScope, ComputerPlatform, ComputerRect,
    ComputerRiskClass, ComputerSessionId, ComputerToolTier, DeicticPointerContext,
    ModelProviderEndpointKind, ModelProviderProfile, ModelProviderProfileId,
    ModelProviderProfileStatus, StartBotLiveCoPilotRequest, SystemNoticeLevel, SystemNoticePayload,
    TimelinePayload, TimelineRedactionState, TimelineSource, VibexError, VibexResult,
    VibexSessionId, bot_live_codes, encode_live_summary_notice, unix_timestamp_ms,
};
#[cfg(test)]
use vibex_db::open_database;
use vibex_db::{DbConnectionPool, TimelineRepository};
use vibex_model_gateway::ModelGatewayService;
use vibex_realtime::{
    ACTIVE_CADENCE_MS, AudioBackend, ComposedBackendConfig, ComposedBrainEndpoint,
    ComposedStreamingBackend, ComposedSttEndpoint, ComposedTtsEndpoint, ConfirmGate,
    DeicticPointerTracker, DemoRecorder, EchoGate, EncodedVisualFrame, FloorController,
    FloorReaction, FrameScheduler, HostInputSignal, InputMonitor, InputMonitorEvent,
    InstantLocalCommand, LiveCortexBackend, LiveCortexEvent, LiveCortexInit, LiveToolCall,
    LiveToolResult, LocalVadConfig, MockLiveCortexBackend, NativeRealtimeBackend,
    NativeRealtimeConfig, NullAudioBackend, NullInputMonitor, NullScreenFrameSource,
    PLAYBACK_SAMPLE_RATE_HZ, PlaybackKey, PointerOverlayState, RawRgbFrame, SceneFence,
    ScreenFrameSource, SyntheticActionTracker, SystemInputMonitor, decode_computer_screenshot,
    is_spoken_hard_stop_phrase, live_copilot_tool_defs, parse_instant_local_command,
    probe_system_audio, wire_for_protocol,
};

use crate::{BotHandle, ComputerRuntime, ProviderHandle};

const AX_HIT_TEST_TIMEOUT: Duration = Duration::from_millis(150);
const DEFAULT_HTTP_TURN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_QUEUED_WORKER_NOTICES: usize = 8;
const DEFAULT_FRAME_PUMP_POLL: Duration = Duration::from_millis(ACTIVE_CADENCE_MS as u64);
const MAX_FRAME_PUMP_BACKOFF: Duration = Duration::from_secs(5);
const DEFAULT_ACTION_PREVIEW_MS: u64 = 200;
const CONFIRM_EXPIRY_POLL: Duration = Duration::from_millis(100);
const INSTANT_SCROLL_DELTA_PX: f64 = 360.0;

/// Production [`ScreenFrameSource`] backed by [`ComputerRuntime`]'s `cua-driver` engine.
struct ComputerScreenFrameSource {
    computer: Arc<ComputerRuntime>,
}

impl ComputerScreenFrameSource {
    fn new(computer: Arc<ComputerRuntime>) -> Self {
        Self { computer }
    }
}

#[async_trait::async_trait]
impl ScreenFrameSource for ComputerScreenFrameSource {
    async fn capture_frame(
        &self,
        scope: BotLiveCaptureScope,
        active_app: Option<&str>,
        active_window: Option<&str>,
    ) -> vibex_realtime::RealtimeResult<Option<RawRgbFrame>> {
        let (app_arg, win_arg) = match scope {
            BotLiveCaptureScope::ActiveWindow => (
                active_app.filter(|s| !s.trim().is_empty()),
                active_window.filter(|s| !s.trim().is_empty()),
            ),
            BotLiveCaptureScope::Display | BotLiveCaptureScope::VirtualDesktop => (None, None),
        };
        let shot = self
            .computer
            .service()
            .capture_raw_screenshot(app_arg, win_arg)
            .await
            .map_err(|e| vibex_realtime::RealtimeError::Internal(e.to_string()))?;
        match shot {
            Some(s) => decode_computer_screenshot(&s, unix_timestamp_ms()).map(Some),
            None => Ok(None),
        }
    }
}

/// Shared mutable state for the single active Live Co-Pilot session.
struct LiveSessionState {
    session_id: BotLiveSessionId,
    bot_id: BotId,
    bot_name: String,
    autonomy_preset: BotAutonomyPreset,
    home_session_id: Option<VibexSessionId>,
    ephemeral_agent_session_id: Option<VibexSessionId>,
    computer_session_id: ComputerSessionId,
    capture_scope: BotLiveCaptureScope,
    floor: FloorController,
    pointer: DeicticPointerTracker,
    confirm_gate: ConfirmGate,
    pending_confirm_waiter: Option<oneshot::Sender<BotLiveConfirmResolution>>,
    active_tool_task: Option<JoinHandle<()>>,
    speaking: bool,
    muted: bool,
    speak_replies: bool,
    stt_model_downloading: bool,
    stt_download_percent: Option<u8>,
    pointer_copilot_enabled: bool,
    active_app_id: Option<String>,
    active_window_id: Option<String>,
    latest_frame_fingerprint: Option<u64>,
    latest_raw_frame: Option<RawRgbFrame>,
    overlay_shapes: Vec<BotLiveOverlayShape>,
    demo_recorder: Option<DemoRecorder>,
    created_item_ids: Vec<BotItemId>,
    linked_worker_sessions: Vec<VibexSessionId>,
    memory_journal_ids: Vec<String>,
    action_count: u32,
    summary_bullets: Vec<String>,
    queued_worker_notices: VecDeque<String>,
    capabilities: BotLivePlatformCapabilities,
    synthetic: Arc<SyntheticActionTracker>,
    idle_timeout_ms: i64,
    preview_lead_ms: u64,
    started_at_ms: i64,
    last_activity_at_ms: i64,
}

impl LiveSessionState {
    fn snapshot(&self, seq: u64) -> BotLiveCoPilotSnapshot {
        let phase = self.floor.phase();
        BotLiveCoPilotSnapshot {
            seq,
            session_id: self.session_id.clone(),
            bot_id: self.bot_id.clone(),
            bot_name: self.bot_name.clone(),
            mode: self.floor.mode(),
            capture_scope: self.capture_scope,
            phase,
            expression_hint: BotLiveExpressionHint::from_phase(phase, self.speaking),
            speaking: self.speaking,
            muted: self.muted,
            speak_replies: self.speak_replies,
            stt_model_downloading: self.stt_model_downloading,
            stt_download_percent: self.stt_download_percent,
            scene_generation: self.floor.scene_generation(),
            latest_pointer: self.pointer.latest_context().cloned(),
            pending_confirm: self.confirm_gate.pending().cloned(),
            overlay_shapes: self.overlay_shapes.clone(),
            demo_recording: self.demo_recorder.as_ref().map(DemoRecorder::snapshot),
            linked_worker_sessions: self.linked_worker_sessions.clone(),
            computer_session_id: Some(self.computer_session_id.clone()),
            ephemeral_agent_session_id: self.ephemeral_agent_session_id.clone(),
            capabilities: self.capabilities.clone(),
            started_at_ms: self.started_at_ms,
            last_activity_at_ms: self.last_activity_at_ms,
        }
    }

    fn current_fence(&self) -> SceneFence {
        SceneFence {
            scene_generation: self.floor.scene_generation(),
            active_window_id: self.active_window_id.clone(),
            frame_fingerprint: self.latest_frame_fingerprint,
        }
    }

    fn push_bullet(&mut self, bullet: impl Into<String>) {
        let text = bullet.into();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.summary_bullets.len() >= BOT_LIVE_MAX_SUMMARY_BULLETS {
            self.summary_bullets.remove(0);
        }
        self.summary_bullets.push(trimmed.to_string());
    }

    fn build_summary(&self, end_reason: &str, now_ms: i64) -> BotLiveSummary {
        let duration_ms = now_ms.saturating_sub(self.started_at_ms).max(0) as u64;
        let bullets = if self.summary_bullets.is_empty() {
            vec![format!(
                "Completed {} Bot SayGo session ({} actions).",
                mode_slug(self.floor.mode()),
                self.action_count
            )]
        } else {
            self.summary_bullets.clone()
        };
        BotLiveSummary {
            session_id: self.session_id.clone(),
            bot_id: self.bot_id.clone(),
            mode: self.floor.mode(),
            capture_scope: self.capture_scope,
            duration_ms,
            action_count: self.action_count,
            bullets,
            created_item_ids: self.created_item_ids.clone(),
            linked_worker_sessions: self.linked_worker_sessions.clone(),
            memory_journal_ids: self.memory_journal_ids.clone(),
            end_reason: end_reason.to_string(),
        }
    }
}

struct ActiveLiveLease {
    state: Arc<Mutex<LiveSessionState>>,
    backend: Arc<Mutex<Box<dyn LiveCortexBackend>>>,
    audio: Arc<Mutex<Box<dyn AudioBackend>>>,
    input_monitor: Arc<Mutex<Box<dyn InputMonitor>>>,
    frame_source: Arc<dyn ScreenFrameSource>,
    echo_gate: Arc<Mutex<EchoGate>>,
    tasks: Vec<JoinHandle<()>>,
}

/// Authoritative coordinator for Bot Live Co-Pilot inside `DesktopRuntime`.
pub struct BotLiveCoPilotRuntime {
    db_pool: DbConnectionPool,
    bots: BotHandle,
    computer: Arc<ComputerRuntime>,
    model_gateway: Arc<ModelGatewayService>,
    providers: ProviderHandle,
    speech: Arc<vibex_speech::SpeechService>,
    active: Arc<Mutex<Option<ActiveLiveLease>>>,
    seq: Arc<AtomicU64>,
    events: broadcast::Sender<BotLiveCoPilotEvent>,
}

impl BotLiveCoPilotRuntime {
    pub fn new(
        db_path: PathBuf,
        bots: BotHandle,
        computer: Arc<ComputerRuntime>,
        model_gateway: Arc<ModelGatewayService>,
        providers: ProviderHandle,
        speech: Arc<vibex_speech::SpeechService>,
    ) -> Arc<Self> {
        let db_pool = if model_gateway.database_path() == db_path {
            model_gateway.database_pool().clone()
        } else {
            DbConnectionPool::new(&db_path)
        };
        let (events, _) = broadcast::channel(256);
        Arc::new(Self {
            db_pool,
            bots,
            computer,
            model_gateway,
            providers,
            speech,
            active: Arc::new(Mutex::new(None)),
            seq: Arc::new(AtomicU64::new(1)),
            events,
        })
    }

    /// Subscribes to the bounded live co-pilot JSON event stream (no binary audio).
    pub fn subscribe_events(&self) -> broadcast::Receiver<BotLiveCoPilotEvent> {
        self.events.subscribe()
    }

    /// Returns the authoritative snapshot of the currently active live session, if any.
    pub async fn snapshot(&self) -> Option<BotLiveCoPilotSnapshot> {
        let lease = self.active.lock().await;
        let active = lease.as_ref()?;
        let state = active.state.lock().await;
        Some(state.snapshot(self.seq.load(Ordering::Acquire)))
    }

    /// Conservatively probes host display server, `cua-driver 0.79.x` capabilities,
    /// and honest per-platform feature support (Spec §8).
    pub async fn probe_capabilities(&self) -> BotLivePlatformCapabilities {
        let platform = detect_platform();
        let driver_caps = self.computer.service().capabilities().await;
        let meets_floor = driver_caps.meets_live_copilot_floor();

        let (physical_input, overlay, hud_exclusion, virtual_desktop, mut notes) = match platform {
            ComputerPlatform::Macos => (
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Unavailable,
                Vec::new(),
            ),
            ComputerPlatform::Windows => (
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                Vec::new(),
            ),
            ComputerPlatform::LinuxX11 => (
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                BotLiveCapabilitySupport::Full,
                Vec::new(),
            ),
            ComputerPlatform::LinuxWayland => (
                BotLiveCapabilitySupport::Degraded,
                BotLiveCapabilitySupport::Degraded,
                BotLiveCapabilitySupport::Degraded,
                BotLiveCapabilitySupport::Full,
                vec![
                    "Wayland restricts global physical input monitoring; use Companion Pill / hotkeys or VirtualDesktop (Xvfb) for full parity.".to_string(),
                ],
            ),
            ComputerPlatform::Unknown => (
                BotLiveCapabilitySupport::Unavailable,
                BotLiveCapabilitySupport::Unavailable,
                BotLiveCapabilitySupport::Unavailable,
                BotLiveCapabilitySupport::Unavailable,
                vec!["No active desktop session detected on this host.".to_string()],
            ),
        };

        if !meets_floor {
            notes.push(match &driver_caps.driver_version {
                Some(ver) => format!(
                    "Installed cua-driver ({ver}) is below recommended Bot SayGo floor 0.79.3."
                ),
                None => {
                    "cua-driver version could not be probed; live features may degrade.".to_string()
                }
            });
        }

        let (has_system_capture, has_system_playback, cpal_available) =
            tokio::task::spawn_blocking(|| {
                let audio_probe = probe_system_audio();
                let cpal_probe = vibex_speech::probe_cpal_input();
                (
                    audio_probe.has_capture(),
                    audio_probe.has_playback(),
                    cpal_probe.available,
                )
            })
            .await
            .unwrap_or((false, false, false));
        let audio_capture = if cpal_available || has_system_capture {
            BotLiveCapabilitySupport::Full
        } else {
            notes.push(
                "No host microphone capture device found; voice input degraded to text mode."
                    .to_string(),
            );
            BotLiveCapabilitySupport::Degraded
        };
        let audio_playback = if has_system_playback {
            BotLiveCapabilitySupport::Full
        } else {
            BotLiveCapabilitySupport::Degraded
        };

        BotLivePlatformCapabilities {
            display_server: platform,
            audio_capture,
            audio_playback,
            cua_driver_version: driver_caps.driver_version,
            cua_driver_meets_floor: meets_floor,
            cua_persistent_transport: driver_caps.persistent_transport,
            cua_agent_cursor: driver_caps.agent_cursor,
            cua_diff_observation: driver_caps.diff_observation,
            physical_input_monitor: physical_input,
            click_through_overlay: overlay,
            capture_hud_exclusion: hud_exclusion,
            virtual_desktop_fallback: virtual_desktop,
            notes,
        }
    }

    /// Starts a Live Co-Pilot session for `request.bot_id`, resolving the configured
    /// [`BotLiveBackendSelection`] (defaulting to [`BotLiveBackendSelection::BotDefault`]
    /// so the Bot's own configured Agent/Provider runtime works with zero extra setup).
    pub async fn start_session(
        self: &Arc<Self>,
        request: StartBotLiveCoPilotRequest,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        let selection = request
            .backend
            .clone()
            .unwrap_or(BotLiveBackendSelection::BotDefault {
                stt: BotLiveSttConfig::Off,
            });
        let pending_stt_model_id = match &selection {
            BotLiveBackendSelection::BotDefault {
                stt: BotLiveSttConfig::Builtin { model_id, .. },
            }
            | BotLiveBackendSelection::Composed {
                stt: BotLiveSttConfig::Builtin { model_id, .. },
                ..
            } => {
                let resolved_id = if model_id.trim().is_empty() {
                    vibex_speech::DEFAULT_MODEL_ID
                } else {
                    model_id.trim()
                };
                (!self.speech.is_builtin_model_ready(resolved_id)).then(|| resolved_id.to_string())
            }
            _ => None,
        };
        let backend = self.resolve_backend(&request.bot_id, &selection)?;
        let mut acquired_mic_lease = false;
        let (audio, input_monitor, frame_source): (
            Box<dyn AudioBackend>,
            Box<dyn InputMonitor>,
            Arc<dyn ScreenFrameSource>,
        ) = match &selection {
            BotLiveBackendSelection::NativeRealtime { protocol, .. }
                if protocol.eq_ignore_ascii_case("mock") =>
            {
                (
                    Box::new(NullAudioBackend::default()),
                    Box::new(NullInputMonitor),
                    Arc::new(NullScreenFrameSource),
                )
            }
            _ => {
                let needs_audio = match &selection {
                    BotLiveBackendSelection::NativeRealtime { .. } => true,
                    BotLiveBackendSelection::BotDefault { stt } => {
                        !matches!(stt, BotLiveSttConfig::Off)
                    }
                    BotLiveBackendSelection::Composed { stt, tts, .. } => {
                        !matches!(stt, BotLiveSttConfig::Off)
                            || !matches!(tts, BotLiveTtsConfig::Off)
                    }
                };
                let audio: Box<dyn AudioBackend> = if needs_audio {
                    self.speech.acquire_live_mic_lease().await.map_err(|e| {
                        VibexError::conflict("speech_microphone_busy", e.to_string())
                    })?;
                    acquired_mic_lease = true;
                    Box::new(vibex_speech::CpalAudioBackend::new())
                } else {
                    Box::new(NullAudioBackend::default())
                };
                (
                    audio,
                    Box::new(SystemInputMonitor::new()),
                    Arc::new(ComputerScreenFrameSource::new(Arc::clone(&self.computer))),
                )
            }
        };
        let result = self
            .start_session_with_frame_source_inner(
                request,
                backend,
                audio,
                input_monitor,
                frame_source,
                DEFAULT_FRAME_PUMP_POLL,
                pending_stt_model_id,
                true,
                None,
            )
            .await;
        if acquired_mic_lease && result.is_err() && self.active.lock().await.is_none() {
            self.speech.release_live_mic_lease().await;
        }
        result
    }

    /// Starts a Live Co-Pilot session using an explicit [`LiveCortexBackend`]
    /// and offline no-op audio + input monitors (ideal for automated tests).
    pub async fn start_session_with_backend(
        self: &Arc<Self>,
        request: StartBotLiveCoPilotRequest,
        backend: Box<dyn LiveCortexBackend>,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        self.start_session_with_parts(
            request,
            backend,
            Box::new(NullAudioBackend::default()),
            Box::new(NullInputMonitor),
        )
        .await
    }

    /// Starts a Live Co-Pilot session using explicit [`LiveCortexBackend`] and
    /// [`AudioBackend`] instances with a no-op input monitor.
    pub async fn start_session_with_backend_and_audio(
        self: &Arc<Self>,
        request: StartBotLiveCoPilotRequest,
        backend: Box<dyn LiveCortexBackend>,
        audio: Box<dyn AudioBackend>,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        self.start_session_with_parts(request, backend, audio, Box::new(NullInputMonitor))
            .await
    }

    /// Starts a Live Co-Pilot session with explicit backend, audio, and global
    /// physical input monitor components using a no-op screen capture source.
    pub async fn start_session_with_parts(
        self: &Arc<Self>,
        request: StartBotLiveCoPilotRequest,
        backend: Box<dyn LiveCortexBackend>,
        audio: Box<dyn AudioBackend>,
        input_monitor: Box<dyn InputMonitor>,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        self.start_session_with_frame_source(
            request,
            backend,
            audio,
            input_monitor,
            Arc::new(NullScreenFrameSource),
            DEFAULT_FRAME_PUMP_POLL,
        )
        .await
    }

    /// Starts a Live Co-Pilot session with full pluggable backend, audio,
    /// global physical input monitor, and change-gated screen capture source.
    pub async fn start_session_with_frame_source(
        self: &Arc<Self>,
        request: StartBotLiveCoPilotRequest,
        backend: Box<dyn LiveCortexBackend>,
        audio: Box<dyn AudioBackend>,
        input_monitor: Box<dyn InputMonitor>,
        frame_source: Arc<dyn ScreenFrameSource>,
        frame_poll_interval: Duration,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        self.start_session_with_frame_source_inner(
            request,
            backend,
            audio,
            input_monitor,
            frame_source,
            frame_poll_interval,
            None,
            false,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_session_with_frame_source_inner(
        self: &Arc<Self>,
        request: StartBotLiveCoPilotRequest,
        mut backend: Box<dyn LiveCortexBackend>,
        mut audio: Box<dyn AudioBackend>,
        mut input_monitor: Box<dyn InputMonitor>,
        frame_source: Arc<dyn ScreenFrameSource>,
        frame_poll_interval: Duration,
        pending_stt_model_id: Option<String>,
        ensure_stt_download: bool,
        speech_rx_override: Option<broadcast::Receiver<vibex_speech::SpeechEvent>>,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        let bot = self.bots.get_bot(&request.bot_id)?;
        let mode = request
            .mode
            .unwrap_or_else(|| BotLiveCoPilotMode::default_for_autonomy(bot.autonomy_preset));
        let capture_scope = request.capture_scope.unwrap_or_default();

        // 1. Atomic Single-Bot Desktop Write Lease check / handover.
        let displaced = {
            let mut active_slot = self.active.lock().await;
            if let Some(existing) = active_slot.as_ref() {
                let st = existing.state.lock().await;
                if !request.force_handover {
                    return Err(VibexError::conflict(
                        bot_live_codes::ALREADY_ACTIVE,
                        format!(
                            "Bot `{}` already holds the active Bot SayGo desktop lease",
                            st.bot_name
                        ),
                    )
                    .with_diagnostic("holder_bot_id", st.bot_id.as_str().to_string())
                    .with_diagnostic("holder_bot_name", st.bot_name.clone()));
                }
                drop(st);
                active_slot.take()
            } else {
                None
            }
        };
        if let Some(prev) = displaced {
            let _ = self.finalize_lease(prev, "handover").await;
        }

        // 2. Assemble shared Bot persona + Live Co-Pilot rules.
        let capabilities = self.probe_capabilities().await;
        let open_items = self.bots.list_items(&bot.id, false).unwrap_or_default();
        let home_paths = self.bots.home_fs().paths_for_slug(&bot.slug);
        let session_anchor = bot
            .home_session_id
            .clone()
            .unwrap_or_else(VibexSessionId::new);
        let speak_replies = request.speak_replies.unwrap_or(false);
        let pointer_copilot_enabled = request.pointer_copilot_enabled.unwrap_or(true);
        let capabilities_note =
            (!capabilities.notes.is_empty()).then(|| capabilities.notes.join(" "));
        let assembled = BotPromptBuilder::assemble_live_copilot(
            &BotPromptContext {
                bot: &bot,
                paths: &home_paths,
                session_id: &session_anchor,
                open_items: &open_items,
                active_workers: &[],
                memory_deltas: &[],
                allowed_project_labels: &[],
                authorized_forge_repos: &[],
                today_iso: None,
            },
            &LiveCoPilotPromptOptions {
                mode,
                capture_scope,
                speak_replies,
                pointer_copilot_enabled,
                capabilities_note,
            },
        );

        let init = LiveCortexInit {
            instructions: assembled.full,
            tools: live_copilot_tool_defs(),
            voice: None,
            speak_replies,
            language_hint: None,
        };
        let mut event_stream = backend.start(init).await.map_err(VibexError::from)?;
        let ephemeral_agent_session_id = self.bots.ephemeral_live_session_for(&bot.id);

        // Subscribe to speech events *before* re-checking installation status so
        // no completion event can be missed between the check and the watcher loop.
        let deferred_stt_rx = pending_stt_model_id
            .as_ref()
            .map(|_| speech_rx_override.unwrap_or_else(|| self.speech.subscribe_events()));
        if ensure_stt_download
            && let Some(mid) = pending_stt_model_id.as_deref()
            && !self.speech.is_builtin_model_ready(mid)
        {
            let _ = self.speech.start_model_download(mid.to_string()).await;
        }
        let pending_stt_model_id =
            pending_stt_model_id.filter(|mid| !self.speech.is_builtin_model_ready(mid));
        let stt_model_downloading = pending_stt_model_id.is_some();
        let initial_stt_download_percent = if let Some(mid) = pending_stt_model_id.as_deref() {
            self.speech
                .current_download_progress()
                .await
                .filter(|d| d.model_id == mid)
                .map(|d| speech_download_percent(&d))
        } else {
            None
        };

        let now_ms = unix_timestamp_ms();
        let idle_timeout_secs = request
            .idle_timeout_secs
            .unwrap_or(BOT_LIVE_DEFAULT_IDLE_TIMEOUT_SECS)
            .clamp(
                BOT_LIVE_MIN_IDLE_TIMEOUT_SECS,
                BOT_LIVE_MAX_IDLE_TIMEOUT_SECS,
            );
        let idle_timeout_ms = i64::from(idle_timeout_secs) * 1_000;
        let session_id = BotLiveSessionId::new();
        let computer_session_id = ComputerSessionId::new();
        // Prove owner presence to ComputerService immediately so the 15s
        // disconnect guard does not trip when the Computer Panel is closed.
        self.computer.note_heartbeat();
        let synthetic = Arc::new(SyntheticActionTracker::new());
        let state = Arc::new(Mutex::new(LiveSessionState {
            session_id: session_id.clone(),
            bot_id: bot.id.clone(),
            bot_name: bot.name.clone(),
            autonomy_preset: bot.autonomy_preset,
            home_session_id: bot.home_session_id.clone(),
            ephemeral_agent_session_id,
            computer_session_id,
            capture_scope,
            floor: FloorController::new(mode),
            pointer: DeicticPointerTracker::new(),
            confirm_gate: ConfirmGate::new(),
            pending_confirm_waiter: None,
            active_tool_task: None,
            speaking: false,
            muted: false,
            speak_replies,
            stt_model_downloading,
            stt_download_percent: initial_stt_download_percent,
            pointer_copilot_enabled,
            active_app_id: None,
            active_window_id: None,
            latest_frame_fingerprint: None,
            latest_raw_frame: None,
            overlay_shapes: Vec::new(),
            demo_recorder: (mode == BotLiveCoPilotMode::Demonstrate)
                .then(|| DemoRecorder::new(format!("{} demo", bot.name), now_ms)),
            created_item_ids: Vec::new(),
            linked_worker_sessions: Vec::new(),
            memory_journal_ids: Vec::new(),
            action_count: 0,
            summary_bullets: Vec::new(),
            queued_worker_notices: VecDeque::new(),
            capabilities,
            synthetic: Arc::clone(&synthetic),
            idle_timeout_ms,
            preview_lead_ms: DEFAULT_ACTION_PREVIEW_MS,
            started_at_ms: now_ms,
            last_activity_at_ms: now_ms,
        }));
        let backend_arc = Arc::new(Mutex::new(backend));
        // Defer microphone capture until the built-in offline STT model finishes
        // downloading so we do not open the mic or pretend to record prematurely.
        let capture_rx = if stt_model_downloading {
            None
        } else {
            audio.start_capture_16k().await.ok()
        };
        let audio_arc = Arc::new(Mutex::new(audio));
        let input_rx = input_monitor.start(Arc::clone(&synthetic)).ok();
        let input_monitor_arc = Arc::new(Mutex::new(input_monitor));
        let echo_gate_arc = Arc::new(Mutex::new(EchoGate::default()));

        // 3. Spawn Live Cortex event pump + LiveToolBridge + 24 kHz audio playback task.
        let runtime_ref = Arc::clone(self);
        let state_loop = Arc::clone(&state);
        let backend_loop = Arc::clone(&backend_arc);
        let audio_loop = Arc::clone(&audio_arc);
        let echo_loop = Arc::clone(&echo_gate_arc);
        let driver_task = tokio::spawn(async move {
            let mut playback_seq = 1u64;
            while let Some(ev) = event_stream.recv().await {
                runtime_ref
                    .handle_cortex_event(
                        &state_loop,
                        &backend_loop,
                        &audio_loop,
                        &echo_loop,
                        &mut playback_seq,
                        ev,
                    )
                    .await;
            }
        });

        // 3b. Spawn 16 kHz microphone capture -> EchoGate -> LiveCortexBackend pump
        //     (or defer until the built-in offline STT model finishes installing).
        let mut spawned_tasks = vec![driver_task];
        if let (Some(model_id), Some(speech_rx)) = (pending_stt_model_id, deferred_stt_rx) {
            let runtime_dl = Arc::clone(self);
            let state_dl = Arc::clone(&state);
            let backend_dl = Arc::clone(&backend_arc);
            let audio_dl = Arc::clone(&audio_arc);
            let echo_dl = Arc::clone(&echo_gate_arc);
            let deferred_mic_task = tokio::spawn(async move {
                runtime_dl
                    .wait_for_stt_model_and_start_capture(
                        model_id, speech_rx, state_dl, backend_dl, audio_dl, echo_dl,
                    )
                    .await;
            });
            spawned_tasks.push(deferred_mic_task);
        } else if let Some(mic_rx) = capture_rx {
            let runtime_mic = Arc::clone(self);
            let state_mic = Arc::clone(&state);
            let backend_mic = Arc::clone(&backend_arc);
            let audio_mic = Arc::clone(&audio_arc);
            let echo_mic = Arc::clone(&echo_gate_arc);
            let mic_task = tokio::spawn(async move {
                runtime_mic
                    .run_mic_capture_pump(mic_rx, state_mic, backend_mic, audio_mic, echo_mic)
                    .await;
            });
            spawned_tasks.push(mic_task);
        }

        // 3c. Spawn global physical input monitor -> FloorController / CircleRegion pump.
        if let Some(mut monitor_rx) = input_rx {
            let runtime_input = Arc::clone(self);
            let state_input = Arc::clone(&state);
            let input_task = tokio::spawn(async move {
                let mut last_preview_emit_ms: i64 = 0;
                while let Some(ev) = monitor_rx.recv().await {
                    match ev {
                        InputMonitorEvent::HostSignal(signal) => {
                            let _ = runtime_input.ingest_host_input(signal).await;
                        }
                        InputMonitorEvent::CircleModifierChanged { alt_held, .. } => {
                            let meta = {
                                let st = state_input.lock().await;
                                let active = alt_held
                                    && st.pointer_copilot_enabled
                                    && !matches!(
                                        st.floor.phase(),
                                        BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
                                    );
                                (st.session_id.clone(), st.bot_id.clone(), active)
                            };
                            runtime_input.emit_event(
                                &meta.0,
                                &meta.1,
                                BotLiveCoPilotEventKind::CircleModifierChanged { active: meta.2 },
                            );
                            if !meta.2 {
                                runtime_input.emit_event(
                                    &meta.0,
                                    &meta.1,
                                    BotLiveCoPilotEventKind::CircleDragPreview { rect: None },
                                );
                            }
                        }
                        InputMonitorEvent::CircleDragProgress { rect, timestamp_ms } => {
                            if timestamp_ms.saturating_sub(last_preview_emit_ms) < 33 {
                                continue;
                            }
                            let meta = {
                                let st = state_input.lock().await;
                                (
                                    st.pointer_copilot_enabled
                                        && !matches!(
                                            st.floor.phase(),
                                            BotLiveCoPilotPhase::Paused
                                                | BotLiveCoPilotPhase::Stopped
                                        ),
                                    st.session_id.clone(),
                                    st.bot_id.clone(),
                                )
                            };
                            if meta.0 {
                                last_preview_emit_ms = timestamp_ms;
                                runtime_input.emit_event(
                                    &meta.1,
                                    &meta.2,
                                    BotLiveCoPilotEventKind::CircleDragPreview { rect: Some(rect) },
                                );
                            }
                        }
                        InputMonitorEvent::CircleDragFinished { rect, timestamp_ms } => {
                            let (enabled, sid, bid) = {
                                let st = state_input.lock().await;
                                (
                                    st.pointer_copilot_enabled,
                                    st.session_id.clone(),
                                    st.bot_id.clone(),
                                )
                            };
                            runtime_input.emit_event(
                                &sid,
                                &bid,
                                BotLiveCoPilotEventKind::CircleDragPreview { rect: None },
                            );
                            if enabled {
                                let _ =
                                    runtime_input.ingest_circle_region(rect, timestamp_ms).await;
                            }
                        }
                        InputMonitorEvent::MonitorDegraded { reason } => {
                            let (sid, bid, updated_caps) = {
                                let mut st = state_input.lock().await;
                                st.capabilities.physical_input_monitor =
                                    BotLiveCapabilitySupport::Degraded;
                                if !st.capabilities.notes.iter().any(|n| n == &reason) {
                                    st.capabilities.notes.push(reason.clone());
                                }
                                (
                                    st.session_id.clone(),
                                    st.bot_id.clone(),
                                    st.capabilities.clone(),
                                )
                            };
                            runtime_input.emit_event(
                                &sid,
                                &bid,
                                BotLiveCoPilotEventKind::CapabilitiesDegraded {
                                    reason,
                                    capabilities: updated_caps,
                                },
                            );
                        }
                    }
                }
            });
            spawned_tasks.push(input_task);
        }

        // 3d. Spawn change-gated visual frame pump with pointer trail/ripple compositing.
        {
            let state_vision = Arc::clone(&state);
            let backend_vision = Arc::clone(&backend_arc);
            let source_vision = Arc::clone(&frame_source);
            let base_poll = frame_poll_interval.max(Duration::from_millis(15));
            let vision_task = tokio::spawn(async move {
                let mut scheduler = FrameScheduler::default();
                let mut delay = base_poll;
                loop {
                    tokio::time::sleep(delay).await;
                    let now_ms = unix_timestamp_ms();
                    let capture_ctx = {
                        let st = state_vision.lock().await;
                        if matches!(
                            st.floor.phase(),
                            BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
                        ) {
                            None
                        } else {
                            let active_interaction = st.speaking
                                || st.floor.phase() == BotLiveCoPilotPhase::Acting
                                || (st.pointer_copilot_enabled
                                    && st.pointer.is_recently_active(now_ms, 2_000));
                            let overlay = if st.pointer_copilot_enabled {
                                st.pointer.overlay_state(now_ms)
                            } else {
                                PointerOverlayState::default()
                            };
                            Some((
                                st.capture_scope,
                                st.active_app_id.clone(),
                                st.active_window_id.clone(),
                                overlay,
                                active_interaction,
                            ))
                        }
                    };
                    let Some((scope, app_id, window_id, overlay, active_interaction)) = capture_ctx
                    else {
                        delay = base_poll;
                        continue;
                    };

                    match source_vision
                        .capture_frame(scope, app_id.as_deref(), window_id.as_deref())
                        .await
                    {
                        Ok(Some(raw)) => {
                            delay = base_poll;
                            {
                                let mut st = state_vision.lock().await;
                                st.latest_raw_frame = Some(raw.clone());
                            }
                            if let Ok(Some(encoded)) = scheduler.maybe_prepare_frame(
                                &raw,
                                &overlay,
                                active_interaction,
                                false,
                            ) {
                                {
                                    let mut st = state_vision.lock().await;
                                    st.latest_frame_fingerprint = Some(encoded.fingerprint);
                                }
                                if backend_vision
                                    .lock()
                                    .await
                                    .send_frame(encoded)
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        Ok(None) => {
                            delay = base_poll;
                        }
                        Err(_) => {
                            delay = delay
                                .saturating_mul(2)
                                .clamp(base_poll, MAX_FRAME_PUMP_BACKOFF);
                        }
                    }
                }
            });
            spawned_tasks.push(vision_task);
        }

        // 3e. Spawn inactivity watchdog enforcing `idle_timeout_secs` automatic cutoff.
        {
            let runtime_idle = Arc::clone(self);
            let state_idle = Arc::clone(&state);
            let watchdog_session_id = session_id.clone();
            let idle_task = tokio::spawn(async move {
                loop {
                    let (timeout_ms, last_activity_ms, phase, stt_downloading) = {
                        let st = state_idle.lock().await;
                        (
                            st.idle_timeout_ms,
                            st.last_activity_at_ms,
                            st.floor.phase(),
                            st.stt_model_downloading,
                        )
                    };
                    // Refresh ComputerService's client heartbeat while SayGo is
                    // live and active so real-screen SayGo does not get paused
                    // offline when the standalone Computer Panel is not open.
                    if !matches!(
                        phase,
                        BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
                    ) {
                        runtime_idle.computer.note_heartbeat();
                    }
                    if timeout_ms > 0
                        && phase != BotLiveCoPilotPhase::AwaitingConfirm
                        && !stt_downloading
                        && unix_timestamp_ms().saturating_sub(last_activity_ms) >= timeout_ms
                    {
                        // Spawn on a detached task because `finalize_lease` aborts all
                        // handles in `lease.tasks` (including this watchdog task).
                        let runtime_stop = Arc::clone(&runtime_idle);
                        let sid_stop = watchdog_session_id.clone();
                        tokio::spawn(async move {
                            let _ = runtime_stop
                                .stop_session_if_matching(&sid_stop, bot_live_codes::IDLE_TIMEOUT)
                                .await;
                        });
                        break;
                    }
                    let poll_ms = if timeout_ms > 0 {
                        (timeout_ms / 4).clamp(20, 1_000) as u64
                    } else {
                        500
                    };
                    tokio::time::sleep(Duration::from_millis(poll_ms)).await;
                }
            });
            spawned_tasks.push(idle_task);
        }

        // 4. Spawn bidirectional Worker -> Live Voice notification bridge.
        let runtime_worker = Arc::clone(self);
        let state_worker = Arc::clone(&state);
        let backend_worker = Arc::clone(&backend_arc);
        let target_bot_id = bot.id.clone();
        let mut bot_events = self.bots.subscribe_events();
        let worker_task = tokio::spawn(async move {
            loop {
                match bot_events.recv().await {
                    Ok(bot_event) => {
                        if let Some((notice, linked_session)) =
                            format_worker_notice(&target_bot_id, &bot_event)
                        {
                            runtime_worker
                                .enqueue_worker_notice(
                                    &state_worker,
                                    &backend_worker,
                                    notice,
                                    linked_session,
                                )
                                .await;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        spawned_tasks.push(worker_task);

        // 5. Commit lease under mutex (verify nobody raced us during async connect).
        let snapshot = {
            let mut active_slot = self.active.lock().await;
            if active_slot.is_some() {
                for task in spawned_tasks.drain(..) {
                    task.abort();
                }
                input_monitor_arc.lock().await.stop();
                let _ = audio_arc.lock().await.flush_playback().await;
                let _ = backend_arc.lock().await.close().await;
                return Err(VibexError::conflict(
                    bot_live_codes::ALREADY_ACTIVE,
                    "another Bot SayGo session claimed the desktop lease concurrently",
                ));
            }
            let st = state.lock().await;
            let initial_seq = self.next_seq();
            let snap = st.snapshot(initial_seq);
            drop(st);
            *active_slot = Some(ActiveLiveLease {
                state: Arc::clone(&state),
                backend: backend_arc,
                audio: audio_arc,
                input_monitor: input_monitor_arc,
                frame_source,
                echo_gate: echo_gate_arc,
                tasks: spawned_tasks,
            });
            snap
        };

        self.emit_event(
            &snapshot.session_id,
            &snapshot.bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: snapshot.phase,
                expression_hint: snapshot.expression_hint,
                scene_generation: snapshot.scene_generation,
            },
        );
        Ok(snapshot)
    }

    /// Overrides the active session's inactivity timeout in milliseconds (primarily
    /// for deterministic automated tests and policy tuning).
    pub async fn set_idle_timeout_ms(&self, timeout_ms: i64) -> VibexResult<()> {
        let (state_arc, _) = self.require_active().await?;
        state_arc.lock().await.idle_timeout_ms = timeout_ms.max(0);
        Ok(())
    }

    /// Overrides the pre-action target preview lead time in milliseconds (default 200 ms).
    pub async fn set_preview_lead_ms(&self, preview_lead_ms: u64) -> VibexResult<()> {
        let (state_arc, _) = self.require_active().await?;
        state_arc.lock().await.preview_lead_ms = preview_lead_ms.min(2_000);
        Ok(())
    }

    /// Sends a user text utterance (or local transcript) to the active live session.
    ///
    /// Locally intercepts `< 30 ms` high-frequency instant commands (hard stop,
    /// clear overlay, quick scroll) and pending anti-spoof voice confirmations
    /// before forwarding to the Live Cortex.
    pub async fn send_user_text(&self, text: String) -> VibexResult<()> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let now_ms = unix_timestamp_ms();

        if is_spoken_hard_stop_phrase(trimmed) {
            let _ = self.hard_stop("owner spoken stop").await?;
            return Ok(());
        }

        let (state_arc, backend_arc) = self.require_active().await?;
        if let Some(cmd) = parse_instant_local_command(trimmed) {
            match cmd {
                InstantLocalCommand::HardStop => {
                    let _ = self.hard_stop("owner spoken stop").await?;
                    return Ok(());
                }
                InstantLocalCommand::ClearOverlay => {
                    self.handle_instant_clear_overlay(&state_arc, trimmed, now_ms)
                        .await;
                    return Ok(());
                }
                InstantLocalCommand::ScrollDown => {
                    self.handle_instant_scroll(
                        &state_arc,
                        trimmed,
                        -INSTANT_SCROLL_DELTA_PX,
                        now_ms,
                    )
                    .await;
                    return Ok(());
                }
                InstantLocalCommand::ScrollUp => {
                    self.handle_instant_scroll(
                        &state_arc,
                        trimmed,
                        INSTANT_SCROLL_DELTA_PX,
                        now_ms,
                    )
                    .await;
                    return Ok(());
                }
            }
        }

        let voice_confirm = {
            let mut st = state_arc.lock().await;
            st.last_activity_at_ms = now_ms;
            if let Some(resolution) = st.confirm_gate.try_resolve_owner_voice(trimmed, now_ms) {
                let waiter = st.pending_confirm_waiter.take();
                st.floor.exit_confirm();
                Some((
                    st.session_id.clone(),
                    st.bot_id.clone(),
                    st.floor.phase(),
                    st.floor.scene_generation(),
                    st.speaking,
                    resolution,
                    waiter,
                ))
            } else {
                // New owner utterance resumes from yielded Watching -> Listening.
                let resumed = st.floor.on_owner_continue();
                if resumed {
                    self.emit_event(
                        &st.session_id,
                        &st.bot_id,
                        BotLiveCoPilotEventKind::PhaseChanged {
                            phase: st.floor.phase(),
                            expression_hint: BotLiveExpressionHint::from_phase(
                                st.floor.phase(),
                                st.speaking,
                            ),
                            scene_generation: st.floor.scene_generation(),
                        },
                    );
                }
                None
            }
        };

        if let Some((session_id, bot_id, phase, scene_gen, speaking, resolution, waiter)) =
            voice_confirm
        {
            if let Some(tx) = waiter {
                let _ = tx.send(resolution.clone());
            }
            self.emit_event(
                &session_id,
                &bot_id,
                BotLiveCoPilotEventKind::ConfirmResolved { resolution },
            );
            self.emit_event(
                &session_id,
                &bot_id,
                BotLiveCoPilotEventKind::PhaseChanged {
                    phase,
                    expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                    scene_generation: scene_gen,
                },
            );
            return Ok(());
        }

        {
            let st = state_arc.lock().await;
            self.emit_event(
                &st.session_id,
                &st.bot_id,
                BotLiveCoPilotEventKind::TranscriptDelta {
                    role: BotLiveTranscriptRole::User,
                    text: trimmed.to_string(),
                    is_final: true,
                },
            );
        }

        backend_arc
            .lock()
            .await
            .send_text(trimmed.to_string())
            .await
            .map_err(VibexError::from)
    }

    /// Streams a 16 kHz mono PCM16 audio chunk into the active backend (no-op when muted).
    pub async fn send_audio_16k(&self, pcm: Vec<i16>) -> VibexResult<()> {
        let (state_arc, backend_arc) = self.require_active().await?;
        let muted = {
            let mut st = state_arc.lock().await;
            if st.muted || st.floor.is_hard_stopped() {
                true
            } else {
                st.last_activity_at_ms = unix_timestamp_ms();
                false
            }
        };
        if muted {
            return Ok(());
        }
        backend_arc
            .lock()
            .await
            .send_audio_16k(pcm)
            .await
            .map_err(VibexError::from)
    }

    /// Streams an encoded visual frame into the active backend and updates scene fingerprint.
    pub async fn send_frame(&self, frame: EncodedVisualFrame) -> VibexResult<()> {
        let (state_arc, backend_arc) = self.require_active().await?;
        {
            let mut st = state_arc.lock().await;
            st.latest_frame_fingerprint = Some(frame.fingerprint);
        }
        backend_arc
            .lock()
            .await
            .send_frame(frame)
            .await
            .map_err(VibexError::from)
    }

    /// Convenience entry point for preview surfaces (VirtualDesktop / Remote v2)
    /// forwarding a physical human click coordinate without depending on `vibex-realtime`.
    pub async fn ingest_pointer_click(
        &self,
        point: (f64, f64),
        timestamp_ms: i64,
    ) -> VibexResult<FloorReaction> {
        self.ingest_host_input(HostInputSignal::PointerClick {
            point,
            timestamp_ms,
            is_synthetic: false,
        })
        .await
    }

    /// Feeds a physical or synthetic OS input signal into [`FloorController`] and
    /// [`DeicticPointerTracker`], running bounded `ax_hit_test` on dwell/click.
    pub async fn ingest_host_input(&self, signal: HostInputSignal) -> VibexResult<FloorReaction> {
        let (state_arc, backend_arc) = self.require_active().await?;

        let (reaction, hit_probe_request, phase_event, demo_key_event) = {
            let mut st = state_arc.lock().await;
            let reaction = st.floor.on_host_input(signal);
            let hit_probe = if st.pointer_copilot_enabled {
                match signal {
                    HostInputSignal::PointerMove {
                        point,
                        timestamp_ms,
                        is_synthetic: false,
                    } => st
                        .pointer
                        .record_move(point, timestamp_ms)
                        .map(|pt| (BotLivePointerGesture::Dwell, pt, timestamp_ms)),
                    HostInputSignal::PointerClick {
                        point,
                        timestamp_ms,
                        is_synthetic: false,
                    } => {
                        st.pointer.record_click(point, timestamp_ms);
                        Some((BotLivePointerGesture::Click, point, timestamp_ms))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let demo_key = match signal {
                HostInputSignal::KeyPress {
                    is_escape: false,
                    timestamp_ms,
                    is_synthetic: false,
                } if st.floor.mode() == BotLiveCoPilotMode::Demonstrate => {
                    let app = st.active_app_id.clone();
                    let win = st.active_window_id.clone();
                    let bot_name = st.bot_name.clone();
                    let sid = st.session_id.clone();
                    let bid = st.bot_id.clone();
                    let rec = st.demo_recorder.get_or_insert_with(|| {
                        DemoRecorder::new(format!("{bot_name} demo"), timestamp_ms)
                    });
                    rec.record_key_activity(app, win, timestamp_ms)
                        .then(|| (sid, bid, rec.snapshot()))
                }
                _ => None,
            };
            let phase_ev = match reaction {
                FloorReaction::YieldedToHuman { new_generation }
                | FloorReaction::HardStopped { new_generation } => Some((
                    st.session_id.clone(),
                    st.bot_id.clone(),
                    st.floor.phase(),
                    st.speaking,
                    new_generation,
                )),
                FloorReaction::None => None,
            };
            if matches!(reaction, FloorReaction::HardStopped { .. }) {
                st.overlay_shapes.clear();
                st.confirm_gate.clear();
                let _ = st.pending_confirm_waiter.take();
                if let Some(task) = st.active_tool_task.take() {
                    task.abort();
                }
                st.speaking = false;
            }
            (reaction, hit_probe, phase_ev, demo_key)
        };

        if let Some((session_id, bot_id, recording)) = demo_key_event {
            self.emit_event(
                &session_id,
                &bot_id,
                BotLiveCoPilotEventKind::DemoRecordingUpdated {
                    recording: Some(recording),
                },
            );
        }

        if let Some((session_id, bot_id, phase, speaking, scene_gen)) = phase_event {
            if matches!(reaction, FloorReaction::HardStopped { .. }) {
                let _ = self.computer.service().stop("Bot SayGo hard stop").await;
                let _ = backend_arc.lock().await.interrupt().await;
                self.emit_event(
                    &session_id,
                    &bot_id,
                    BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes: Vec::new() },
                );
            }
            self.emit_event(
                &session_id,
                &bot_id,
                BotLiveCoPilotEventKind::PhaseChanged {
                    phase,
                    expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                    scene_generation: scene_gen,
                },
            );
        }

        if let Some((gesture, point, timestamp_ms)) = hit_probe_request {
            let ctx = self
                .ground_pointer(gesture, point, None, timestamp_ms)
                .await;
            let (session_id, bot_id, sanitized, demo_snapshot) = {
                let mut st = state_arc.lock().await;
                if let Some(app) = ctx.app_id.as_ref().filter(|s| !s.trim().is_empty()) {
                    st.active_app_id = Some(app.clone());
                }
                if let Some(win) = ctx.window_id.as_ref().filter(|s| !s.trim().is_empty()) {
                    st.active_window_id = Some(win.clone());
                }
                let sanitized = st.pointer.set_grounded_context(ctx);
                let demo_snap = if st.floor.mode() == BotLiveCoPilotMode::Demonstrate {
                    let bot_name = st.bot_name.clone();
                    let rec = st.demo_recorder.get_or_insert_with(|| {
                        DemoRecorder::new(format!("{bot_name} demo"), timestamp_ms)
                    });
                    rec.record_pointer_context(&sanitized)
                        .then(|| rec.snapshot())
                } else {
                    None
                };
                (
                    st.session_id.clone(),
                    st.bot_id.clone(),
                    sanitized,
                    demo_snap,
                )
            };
            self.emit_event(
                &session_id,
                &bot_id,
                BotLiveCoPilotEventKind::PointerAnchorUpdated { context: sanitized },
            );
            if let Some(recording) = demo_snapshot {
                self.emit_event(
                    &session_id,
                    &bot_id,
                    BotLiveCoPilotEventKind::DemoRecordingUpdated {
                        recording: Some(recording),
                    },
                );
            }
        }

        Ok(reaction)
    }

    /// Records a user-circled (`Alt/Option` drag) region, grounds its center via
    /// bounded `ax_hit_test`, streams a crisp cropped JPEG fast-path if a frame
    /// is available, and injects the redacted context into the Live Cortex.
    pub async fn ingest_circle_region(
        &self,
        rect: ComputerRect,
        timestamp_ms: i64,
    ) -> VibexResult<DeicticPointerContext> {
        let (state_arc, backend_arc, frame_source) = {
            let active = self.active.lock().await;
            let lease = active.as_ref().ok_or_else(|| {
                VibexError::conflict(bot_live_codes::NOT_ACTIVE, "no active Bot SayGo session")
            })?;
            (
                Arc::clone(&lease.state),
                Arc::clone(&lease.backend),
                Arc::clone(&lease.frame_source),
            )
        };
        let center = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
        let ctx = self
            .ground_pointer(
                BotLivePointerGesture::CircleRegion,
                center,
                Some(rect),
                timestamp_ms,
            )
            .await;

        let (session_id, bot_id, sanitized, cached_frame, scope, app_id, win_id, demo_snapshot) = {
            let mut st = state_arc.lock().await;
            if let Some(app) = ctx.app_id.as_ref().filter(|s| !s.trim().is_empty()) {
                st.active_app_id = Some(app.clone());
            }
            if let Some(win) = ctx.window_id.as_ref().filter(|s| !s.trim().is_empty()) {
                st.active_window_id = Some(win.clone());
            }
            st.pointer.record_circle(rect, timestamp_ms);
            let sanitized = st.pointer.set_grounded_context(ctx);
            let demo_snap = if st.floor.mode() == BotLiveCoPilotMode::Demonstrate {
                let bot_name = st.bot_name.clone();
                let rec = st.demo_recorder.get_or_insert_with(|| {
                    DemoRecorder::new(format!("{bot_name} demo"), timestamp_ms)
                });
                rec.record_pointer_context(&sanitized)
                    .then(|| rec.snapshot())
            } else {
                None
            };
            (
                st.session_id.clone(),
                st.bot_id.clone(),
                sanitized,
                st.latest_raw_frame.clone(),
                st.capture_scope,
                st.active_app_id.clone(),
                st.active_window_id.clone(),
                demo_snap,
            )
        };
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::PointerAnchorUpdated {
                context: sanitized.clone(),
            },
        );
        if let Some(recording) = demo_snapshot {
            self.emit_event(
                &session_id,
                &bot_id,
                BotLiveCoPilotEventKind::DemoRecordingUpdated {
                    recording: Some(recording),
                },
            );
        }

        // Fast-path: send a crisp cropped JPEG of the circled region to Live Cortex.
        let source_frame = match cached_frame {
            Some(frame) => Some(frame),
            None => frame_source
                .capture_frame(scope, app_id.as_deref(), win_id.as_deref())
                .await
                .ok()
                .flatten(),
        };
        if let Some(raw) = source_frame
            && let Ok(cropped) = FrameScheduler::default().prepare_region_crop(&raw, rect)
        {
            let _ = backend_arc.lock().await.send_frame(cropped).await;
        }

        let context_note = format!(
            "[DeicticPointerContext · circle_region · app={} · element={} · redacted={}]",
            sanitized.app_id.as_deref().unwrap_or("unknown"),
            sanitized.ax_name.as_deref().unwrap_or("unlabeled"),
            sanitized.redacted
        );
        let _ = backend_arc.lock().await.send_text(context_note).await;
        Ok(sanitized)
    }

    pub async fn set_mode(&self, mode: BotLiveCoPilotMode) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let mut st = state_arc.lock().await;
        if !st.floor.set_mode(mode) {
            return Err(VibexError::conflict(
                bot_live_codes::HARD_STOPPED,
                "resume from hard stop before changing Bot SayGo mode",
            ));
        }
        let demo_initialized =
            if mode == BotLiveCoPilotMode::Demonstrate && st.demo_recorder.is_none() {
                let now_ms = unix_timestamp_ms();
                let bot_name = st.bot_name.clone();
                let rec = DemoRecorder::new(format!("{bot_name} demo"), now_ms);
                let snap = rec.snapshot();
                st.demo_recorder = Some(rec);
                Some(snap)
            } else {
                None
            };
        let seq = self.next_seq();
        let snap = st.snapshot(seq);
        self.emit_event_with_seq(
            seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: snap.phase,
                expression_hint: snap.expression_hint,
                scene_generation: snap.scene_generation,
            },
        );
        if let Some(recording) = demo_initialized {
            self.emit_event(
                &snap.session_id,
                &snap.bot_id,
                BotLiveCoPilotEventKind::DemoRecordingUpdated {
                    recording: Some(recording),
                },
            );
        }
        Ok(snap)
    }

    /// Updates the outbound visual capture scope for the active live session.
    pub async fn set_capture_scope(
        &self,
        capture_scope: BotLiveCaptureScope,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let mut st = state_arc.lock().await;
        st.capture_scope = capture_scope;
        let seq = self.next_seq();
        let snap = st.snapshot(seq);
        self.emit_event_with_seq(
            seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::CaptureScopeChanged { capture_scope },
        );
        Ok(snap)
    }

    /// Clears recorded `Demonstrate` steps while keeping the live session open.
    pub async fn clear_demo_recording(&self) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let now_ms = unix_timestamp_ms();
        let mut st = state_arc.lock().await;
        let updated_rec = if let Some(rec) = st.demo_recorder.as_mut() {
            rec.clear(now_ms);
            Some(rec.snapshot())
        } else {
            None
        };
        let seq = self.next_seq();
        let snap = st.snapshot(seq);
        self.emit_event_with_seq(
            seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::DemoRecordingUpdated {
                recording: updated_rec,
            },
        );
        Ok(snap)
    }

    /// Replays non-redacted semantic steps from the active `Demonstrate`
    /// recording via `ComputerService` (AX `element_ref` first, logical
    /// coordinates fallback), enforcing `FloorController`, `SceneFence`, and
    /// `SyntheticActionTracker` anti-loop on every single step.
    pub async fn replay_demo_recording(&self) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let now_ms = unix_timestamp_ms();

        let (replay_steps, captured_fence, synthetic_tracker, prev_mode, session_id, bot_id) = {
            let mut st = state_arc.lock().await;
            if st.floor.is_hard_stopped() {
                return Err(VibexError::conflict(
                    bot_live_codes::HARD_STOPPED,
                    "resume from hard stop before replaying demonstrated steps",
                ));
            }
            let steps = st
                .demo_recorder
                .as_ref()
                .map(DemoRecorder::to_replay_steps)
                .unwrap_or_default();
            if steps.is_empty() {
                return Err(VibexError::validation(
                    "bot_live_demo_empty",
                    "record at least one non-sensitive click step before replaying",
                ));
            }
            let prev_mode = st.floor.mode();
            st.floor.set_mode(BotLiveCoPilotMode::CoOp);
            st.floor.mark_fresh_observation();
            let cursor = st.pointer.latest_cursor();
            if let Err(reason) = st.floor.begin_action(true, cursor) {
                let _ = st.floor.set_mode(prev_mode);
                return Err(VibexError::conflict(bot_live_codes::SCENE_DRIFTED, reason));
            }
            if let Some(rec) = st.demo_recorder.as_mut() {
                rec.set_replay_running(true, now_ms);
            }
            let fence = st.current_fence();
            let rec_snap = st.demo_recorder.as_ref().map(DemoRecorder::snapshot);
            let sid = st.session_id.clone();
            let bid = st.bot_id.clone();
            let phase = st.floor.phase();
            let speaking = st.speaking;
            let scene_gen = st.floor.scene_generation();
            let synth = Arc::clone(&st.synthetic);
            drop(st);

            self.emit_event(
                &sid,
                &bid,
                BotLiveCoPilotEventKind::PhaseChanged {
                    phase,
                    expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                    scene_generation: scene_gen,
                },
            );
            self.emit_event(
                &sid,
                &bid,
                BotLiveCoPilotEventKind::DemoRecordingUpdated {
                    recording: rec_snap,
                },
            );
            (steps, fence, synth, prev_mode, sid, bid)
        };

        let computer_ctx = self.computer_tool_context(&state_arc).await;
        let service = self.computer.service();
        let total = replay_steps.len();
        let mut succeeded = 0usize;
        let mut stopped_reason: Option<String> = None;

        for step in &replay_steps {
            {
                let st = state_arc.lock().await;
                if let Err(err) = captured_fence.verify(&st.current_fence()) {
                    stopped_reason = Some(err.to_string());
                    break;
                }
            }
            // Refresh live AX observation so recorded semantic targets bind to
            // a fresh generation-scoped `element` reference (falling back to
            // logical coordinates only when no semantic match exists).
            let mut effective_payload = step.payload.clone();
            if !step.app_id.is_empty()
                && (step.ax_role.is_some() || step.ax_name.is_some())
                && service
                    .call_tool_checked(
                        &computer_ctx,
                        computer_tools::GET_APP_STATE,
                        &json!({
                            "app": step.app_id,
                            "window_id": step.window_id,
                            "include_screenshot": false,
                        }),
                    )
                    .await
                    .is_ok()
            {
                if let Some(fresh_ref) = service
                    .find_cached_element_reference(
                        &computer_ctx.session_id,
                        step.ax_role.as_deref(),
                        step.ax_name.as_deref(),
                    )
                    .await
                {
                    effective_payload["element_ref"] = json!(fresh_ref);
                } else if let Some((x, y)) = step.point
                    && let Some(obj) = effective_payload.as_object_mut()
                {
                    obj.remove("element_ref");
                    obj.insert("x".to_string(), json!(x));
                    obj.insert("y".to_string(), json!(y));
                }
            } else if let Some((x, y)) = step.point
                && let Some(obj) = effective_payload.as_object_mut()
            {
                obj.remove("element_ref");
                obj.insert("x".to_string(), json!(x));
                obj.insert("y".to_string(), json!(y));
            }

            record_synthetic_step(
                &synthetic_tracker,
                step.kind,
                &effective_payload,
                unix_timestamp_ms(),
            );
            let res = execute_computer_step(
                service,
                &computer_ctx,
                step.kind,
                &effective_payload,
                &step.app_id,
                step.window_id.as_deref(),
                false,
            )
            .await;
            record_synthetic_step(
                &synthetic_tracker,
                step.kind,
                &effective_payload,
                unix_timestamp_ms(),
            );
            match res {
                Ok(_) => {
                    succeeded += 1;
                    let mut st = state_arc.lock().await;
                    st.action_count += 1;
                    st.last_activity_at_ms = unix_timestamp_ms();
                }
                Err(err) => {
                    stopped_reason = Some(err.message);
                    break;
                }
            }
        }

        let summary = match stopped_reason {
            Some(reason) => format!("Replayed {succeeded}/{total} steps (stopped: {reason})"),
            None => format!("Replayed {succeeded}/{total} demonstrated steps"),
        };

        let (snap, rec_snap) = {
            let end_ms = unix_timestamp_ms();
            let mut st = state_arc.lock().await;
            st.floor.finish_action();
            if !st.floor.is_hard_stopped() && st.floor.phase() != BotLiveCoPilotPhase::Watching {
                let _ = st.floor.set_mode(prev_mode);
            }
            if let Some(rec) = st.demo_recorder.as_mut() {
                rec.set_replay_running(false, end_ms);
                rec.set_last_replay_summary(summary.clone(), end_ms);
            }
            st.push_bullet(summary);
            let seq = self.next_seq();
            (
                st.snapshot(seq),
                st.demo_recorder.as_ref().map(DemoRecorder::snapshot),
            )
        };

        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::DemoRecordingUpdated {
                recording: rec_snap,
            },
        );
        self.emit_event_with_seq(
            snap.seq,
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: snap.phase,
                expression_hint: snap.expression_hint,
                scene_generation: snap.scene_generation,
            },
        );
        Ok(snap)
    }

    /// Saves the compiled `Demonstrate` workflow Markdown into the Bot's
    /// persistent memory (`MEMORY.md` or `memory/<topic>.md`) with Undo journal.
    pub async fn save_demo_recording_to_memory(
        &self,
        topic: Option<String>,
    ) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let (bot_id, home_session_id, content) = {
            let st = state_arc.lock().await;
            let Some(rec) = st.demo_recorder.as_ref().filter(|r| !r.is_empty()) else {
                return Err(VibexError::validation(
                    "bot_live_demo_empty",
                    "record at least one demonstrated step before saving to memory",
                ));
            };
            (
                st.bot_id.clone(),
                st.home_session_id.clone(),
                rec.to_memory_markdown(),
            )
        };

        let clean_topic = topic
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let scope = if clean_topic.is_some() {
            BotMemoryScope::Topic
        } else {
            BotMemoryScope::Global
        };

        let entry = self.bots.save_memory(
            &bot_id,
            MemorySaveRequest {
                scope,
                session_id: home_session_id,
                topic: clean_topic,
                section: Some("Demonstrated Workflows".to_string()),
                content,
                until: None,
            },
            BotInputAuthority::Owner,
        )?;

        let (snap, rec_snap) = {
            let now_ms = unix_timestamp_ms();
            let mut st = state_arc.lock().await;
            st.memory_journal_ids.push(entry.id.clone());
            if let Some(rec) = st.demo_recorder.as_mut() {
                rec.set_saved_memory_journal_id(entry.id, now_ms);
            }
            st.push_bullet("Saved demonstrated workflow to Bot memory.".to_string());
            let seq = self.next_seq();
            (
                st.snapshot(seq),
                st.demo_recorder.as_ref().map(DemoRecorder::snapshot),
            )
        };
        self.emit_event_with_seq(
            snap.seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::DemoRecordingUpdated {
                recording: rec_snap,
            },
        );
        Ok(snap)
    }

    pub async fn set_muted(&self, muted: bool) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let mut st = state_arc.lock().await;
        st.muted = muted;
        Ok(st.snapshot(self.seq.load(Ordering::Acquire)))
    }

    pub async fn pause(&self) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, backend_arc, audio_arc, echo_arc) = self.require_active_full().await?;
        echo_arc.lock().await.flush_playback();
        let _ = audio_arc.lock().await.flush_playback().await;
        let _ = backend_arc.lock().await.interrupt().await;
        let mut st = state_arc.lock().await;
        st.floor.pause();
        st.speaking = false;
        let seq = self.next_seq();
        let snap = st.snapshot(seq);
        self.emit_event_with_seq(
            seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: snap.phase,
                expression_hint: snap.expression_hint,
                scene_generation: snap.scene_generation,
            },
        );
        Ok(snap)
    }

    /// Explicit human-only resume from `Paused` or `HardStopped`.
    pub async fn resume(&self) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, _) = self.require_active().await?;
        let mut st = state_arc.lock().await;
        st.floor.human_resume();
        let _ = self
            .computer
            .service()
            .resume(&st.computer_session_id)
            .await;
        let seq = self.next_seq();
        let snap = st.snapshot(seq);
        self.emit_event_with_seq(
            seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: snap.phase,
                expression_hint: snap.expression_hint,
                scene_generation: snap.scene_generation,
            },
        );
        Ok(snap)
    }

    /// Emergency hard stop (`Esc × 2`, spoken stop, or Companion stop button).
    pub async fn hard_stop(&self, reason: &str) -> VibexResult<BotLiveCoPilotSnapshot> {
        let (state_arc, backend_arc, audio_arc, echo_arc) = self.require_active_full().await?;
        let _ = self.computer.service().stop(reason).await;
        echo_arc.lock().await.flush_playback();
        let _ = audio_arc.lock().await.flush_playback().await;
        let _ = backend_arc.lock().await.interrupt().await;

        let snap = {
            let mut st = state_arc.lock().await;
            st.floor.trigger_hard_stop();
            st.speaking = false;
            st.overlay_shapes.clear();
            st.confirm_gate.clear();
            let _ = st.pending_confirm_waiter.take();
            if let Some(task) = st.active_tool_task.take() {
                task.abort();
            }
            st.push_bullet(format!("Hard-stopped ({reason})."));
            let seq = self.next_seq();
            st.snapshot(seq)
        };
        self.emit_event(
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes: Vec::new() },
        );
        self.emit_event_with_seq(
            snap.seq,
            &snap.session_id,
            &snap.bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: snap.phase,
                expression_hint: snap.expression_hint,
                scene_generation: snap.scene_generation,
            },
        );
        Ok(snap)
    }

    /// Resolves a pending single-use Target-Anchored confirmation strictly validating provenance.
    pub async fn resolve_confirm(
        &self,
        request_id: &str,
        approved: bool,
        source: BotLiveConfirmSource,
        is_synthetic: bool,
    ) -> VibexResult<BotLiveConfirmResolution> {
        let (state_arc, _) = self.require_active().await?;
        let now_ms = unix_timestamp_ms();
        let mut st = state_arc.lock().await;
        let resolution = st
            .confirm_gate
            .resolve(request_id, approved, source, is_synthetic, now_ms)
            .map_err(VibexError::from)?;
        let waiter = st.pending_confirm_waiter.take();
        st.floor.exit_confirm();
        let session_id = st.session_id.clone();
        let bot_id = st.bot_id.clone();
        let phase = st.floor.phase();
        let speaking = st.speaking;
        let scene_gen = st.floor.scene_generation();
        drop(st);

        if let Some(tx) = waiter {
            let _ = tx.send(resolution.clone());
        }

        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::ConfirmResolved {
                resolution: resolution.clone(),
            },
        );
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase,
                expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                scene_generation: scene_gen,
            },
        );
        Ok(resolution)
    }

    /// Pauses or resumes the active Target-Anchored confirmation TTL clock while
    /// the owner's physical pointer hovers over the Confirm Pill.
    pub async fn set_confirm_hover_paused(&self, hovered: bool) -> VibexResult<()> {
        let (state_arc, _) = self.require_active().await?;
        let now_ms = unix_timestamp_ms();
        let mut st = state_arc.lock().await;
        st.confirm_gate.set_hover_paused(hovered, now_ms);
        st.last_activity_at_ms = now_ms;
        Ok(())
    }

    /// Cleanly stops the active Live Co-Pilot session, releases the single-Bot lease,
    /// and archives one bounded redacted summary into the Bot's home session timeline.
    pub async fn stop_session(&self, reason: &str) -> VibexResult<Option<BotLiveSummary>> {
        let lease = self.active.lock().await.take();
        match lease {
            Some(active) => Ok(Some(self.finalize_lease(active, reason).await)),
            None => Ok(None),
        }
    }

    async fn stop_session_if_matching(
        &self,
        session_id: &BotLiveSessionId,
        reason: &str,
    ) -> Option<BotLiveSummary> {
        let lease = {
            let mut active = self.active.lock().await;
            let matches = match active.as_ref() {
                Some(lease) => lease.state.lock().await.session_id == *session_id,
                None => false,
            };
            if matches { active.take() } else { None }
        };
        match lease {
            Some(active) => Some(self.finalize_lease(active, reason).await),
            None => None,
        }
    }

    /// Called by [`crate::DesktopRuntime::shutdown_inner`] before stopping gateway/computer.
    pub async fn shutdown(&self) {
        let _ = self.stop_session("runtime_shutdown").await;
    }

    /// Executes a Remote v2 `RemoteBotAction::LiveCoPilot*` RPC against this host authority.
    pub async fn execute_remote_action(
        self: &Arc<Self>,
        action: vibex_core::RemoteBotAction,
    ) -> VibexResult<Value> {
        use vibex_core::RemoteBotAction;
        let encode = |res: Result<Value, serde_json::Error>| {
            res.map_err(|err| {
                VibexError::storage(
                    "bot_live_rpc_encode_failed",
                    format!("failed to encode Bot Live Co-Pilot RPC response: {err}"),
                )
            })
        };
        match action {
            RemoteBotAction::LiveCoPilotProbeCapabilities => {
                encode(serde_json::to_value(self.probe_capabilities().await))
            }
            RemoteBotAction::LiveCoPilotGetSnapshot => {
                encode(serde_json::to_value(self.snapshot().await))
            }
            RemoteBotAction::LiveCoPilotStart(req) => {
                encode(serde_json::to_value(self.start_session(*req).await?))
            }
            RemoteBotAction::LiveCoPilotStop { reason } => {
                let reason = reason.as_deref().unwrap_or("remote_closed");
                encode(serde_json::to_value(self.stop_session(reason).await?))
            }
            RemoteBotAction::LiveCoPilotSendText { text } => {
                self.send_user_text(text).await?;
                Ok(Value::Null)
            }
            RemoteBotAction::LiveCoPilotSetMode { mode } => {
                encode(serde_json::to_value(self.set_mode(mode).await?))
            }
            RemoteBotAction::LiveCoPilotSetCaptureScope { capture_scope } => encode(
                serde_json::to_value(self.set_capture_scope(capture_scope).await?),
            ),
            RemoteBotAction::LiveCoPilotSetMuted { muted } => {
                encode(serde_json::to_value(self.set_muted(muted).await?))
            }
            RemoteBotAction::LiveCoPilotPause => encode(serde_json::to_value(self.pause().await?)),
            RemoteBotAction::LiveCoPilotResume => {
                encode(serde_json::to_value(self.resume().await?))
            }
            RemoteBotAction::LiveCoPilotHardStop { reason } => {
                let reason = reason.as_deref().unwrap_or("remote_hard_stop");
                encode(serde_json::to_value(self.hard_stop(reason).await?))
            }
            RemoteBotAction::LiveCoPilotResolveConfirm {
                request_id,
                approved,
                source,
            } => encode(serde_json::to_value(
                self.resolve_confirm(&request_id, approved, source, false)
                    .await?,
            )),
            RemoteBotAction::LiveCoPilotSetConfirmHover { hovered } => {
                self.set_confirm_hover_paused(hovered).await?;
                Ok(Value::Null)
            }
            RemoteBotAction::LiveCoPilotIngestPointerClick { x, y } => {
                let _ = self
                    .ingest_host_input(HostInputSignal::PointerClick {
                        point: (x, y),
                        timestamp_ms: unix_timestamp_ms(),
                        is_synthetic: false,
                    })
                    .await?;
                Ok(Value::Null)
            }
            RemoteBotAction::LiveCoPilotIngestCircleRegion { rect } => encode(
                serde_json::to_value(self.ingest_circle_region(rect, unix_timestamp_ms()).await?),
            ),
            RemoteBotAction::LiveCoPilotReplayDemo => {
                encode(serde_json::to_value(self.replay_demo_recording().await?))
            }
            RemoteBotAction::LiveCoPilotSaveDemo { topic } => encode(serde_json::to_value(
                self.save_demo_recording_to_memory(topic).await?,
            )),
            RemoteBotAction::LiveCoPilotClearDemo => {
                encode(serde_json::to_value(self.clear_demo_recording().await?))
            }
            other => Err(VibexError::validation(
                "bot_live_invalid_rpc_action",
                format!("unexpected non-live Bot RPC routed to BotLiveCoPilotRuntime: {other:?}"),
            )),
        }
    }

    async fn finalize_lease(&self, mut lease: ActiveLiveLease, reason: &str) -> BotLiveSummary {
        for handle in lease.tasks.drain(..) {
            handle.abort();
        }
        lease.input_monitor.lock().await.stop();
        lease.echo_gate.lock().await.flush_playback();
        let _ = lease.audio.lock().await.flush_playback().await;
        // Drop the audio backend handle before releasing the speech microphone
        // lease so `CpalAudioBackend` / `SystemAudioBackend` stops capture first.
        drop(lease.audio);
        self.speech.release_live_mic_lease().await;
        let _ = lease.backend.lock().await.close().await;
        let _ = self
            .computer
            .service()
            .set_agent_cursor(EngineAgentCursorCommand::SetEnabled { enabled: false })
            .await;

        let now_ms = unix_timestamp_ms();
        let (summary, home_session_id) = {
            let mut st = lease.state.lock().await;
            st.overlay_shapes.clear();
            st.confirm_gate.clear();
            let _ = st.pending_confirm_waiter.take();
            if let Some(task) = st.active_tool_task.take() {
                task.abort();
            }
            st.speaking = false;
            (st.build_summary(reason, now_ms), st.home_session_id.clone())
        };

        if let Some(home_session_id) = home_session_id.as_ref() {
            let _ = self.archive_summary_to_home_timeline(home_session_id, &summary);
        }

        self.emit_event(
            &summary.session_id,
            &summary.bot_id,
            BotLiveCoPilotEventKind::SessionEnded {
                summary: summary.clone(),
            },
        );
        summary
    }

    fn archive_summary_to_home_timeline(
        &self,
        home_session_id: &VibexSessionId,
        summary: &BotLiveSummary,
    ) -> VibexResult<()> {
        let mut conn = self.db_pool.open()?;
        let correlation = format!(
            "{BOT_LIVE_SUMMARY_CORRELATION_PREFIX}{}",
            summary.session_id.as_str()
        );
        let message = encode_live_summary_notice(summary);
        TimelineRepository::append(
            &mut conn,
            home_session_id,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message,
            }),
            None,
            Some(&correlation),
            TimelineRedactionState::Redacted,
        )?;
        Ok(())
    }

    async fn require_active(
        &self,
    ) -> VibexResult<(
        Arc<Mutex<LiveSessionState>>,
        Arc<Mutex<Box<dyn LiveCortexBackend>>>,
    )> {
        let (state, backend, _, _) = self.require_active_full().await?;
        Ok((state, backend))
    }

    async fn require_active_full(
        &self,
    ) -> VibexResult<(
        Arc<Mutex<LiveSessionState>>,
        Arc<Mutex<Box<dyn LiveCortexBackend>>>,
        Arc<Mutex<Box<dyn AudioBackend>>>,
        Arc<Mutex<EchoGate>>,
    )> {
        let active = self.active.lock().await;
        let Some(lease) = active.as_ref() else {
            return Err(VibexError::conflict(
                bot_live_codes::NOT_ACTIVE,
                "no active Bot SayGo session",
            ));
        };
        Ok((
            Arc::clone(&lease.state),
            Arc::clone(&lease.backend),
            Arc::clone(&lease.audio),
            Arc::clone(&lease.echo_gate),
        ))
    }

    async fn ground_pointer(
        &self,
        gesture: BotLivePointerGesture,
        point: (f64, f64),
        circle_bounds: Option<ComputerRect>,
        timestamp_ms: i64,
    ) -> DeicticPointerContext {
        let hit = tokio::time::timeout(
            AX_HIT_TEST_TIMEOUT,
            self.computer.service().ax_hit_test(point),
        )
        .await
        .ok()
        .and_then(Result::ok);

        let mut ctx = match hit {
            Some(hit) => DeicticPointerContext {
                gesture,
                captured_at_ms: timestamp_ms,
                point,
                bounds: circle_bounds.or_else(|| hit.element.as_ref().and_then(|e| e.bounds)),
                app_id: hit.app.as_ref().map(|a| a.app_id.clone()),
                window_id: hit.window_id,
                ax_role: hit.element.as_ref().map(|e| e.role.clone()),
                ax_name: hit
                    .element
                    .as_ref()
                    .and_then(|e| (!e.name.trim().is_empty()).then(|| e.name.clone())),
                element_ref: None,
                selected_text_excerpt: None,
                redacted: hit.redacted,
            },
            None => DeicticPointerContext {
                gesture,
                captured_at_ms: timestamp_ms,
                point,
                bounds: circle_bounds,
                app_id: None,
                window_id: None,
                ax_role: None,
                ax_name: None,
                element_ref: None,
                selected_text_excerpt: None,
                redacted: false,
            },
        };
        ctx.sanitize();
        ctx
    }

    async fn handle_instant_clear_overlay(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        utterance: &str,
        now_ms: i64,
    ) {
        let (session_id, bot_id) = {
            let mut st = state_arc.lock().await;
            st.last_activity_at_ms = now_ms;
            st.overlay_shapes.clear();
            (st.session_id.clone(), st.bot_id.clone())
        };
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::TranscriptDelta {
                role: BotLiveTranscriptRole::User,
                text: utterance.to_string(),
                is_final: true,
            },
        );
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes: Vec::new() },
        );
    }

    async fn handle_instant_scroll(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        utterance: &str,
        delta_y: f64,
        now_ms: i64,
    ) {
        let (session_id, bot_id, can_scroll, app, window, synthetic_tracker) = {
            let mut st = state_arc.lock().await;
            st.last_activity_at_ms = now_ms;
            let allowed = !st.floor.is_hard_stopped()
                && st.floor.phase() != BotLiveCoPilotPhase::Paused
                && st.floor.phase() != BotLiveCoPilotPhase::AwaitingConfirm
                && st.floor.mode().allows_desktop_input();
            let app = st
                .active_app_id
                .clone()
                .or_else(|| {
                    st.pointer
                        .latest_context()
                        .and_then(|ctx| ctx.app_id.clone())
                })
                .unwrap_or_default();
            let window = st.active_window_id.clone();
            (
                st.session_id.clone(),
                st.bot_id.clone(),
                allowed,
                app,
                window,
                Arc::clone(&st.synthetic),
            )
        };
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::TranscriptDelta {
                role: BotLiveTranscriptRole::User,
                text: utterance.to_string(),
                is_final: true,
            },
        );
        if !can_scroll {
            return;
        }
        let computer_ctx = self.computer_tool_context(state_arc).await;
        let mut args = json!({
            "app": app,
            "delta_y": delta_y,
        });
        if let Some(win) = window {
            args["window_id"] = json!(win);
        }
        synthetic_tracker.record_pointer_action(None, now_ms);
        if self
            .computer
            .service()
            .call_tool_checked(&computer_ctx, computer_tools::SCROLL, &args)
            .await
            .is_ok()
        {
            let mut st = state_arc.lock().await;
            st.action_count += 1;
            st.last_activity_at_ms = unix_timestamp_ms();
        }
        synthetic_tracker.record_pointer_action(None, unix_timestamp_ms());
    }

    async fn handle_cortex_event(
        self: &Arc<Self>,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        backend_arc: &Arc<Mutex<Box<dyn LiveCortexBackend>>>,
        audio_arc: &Arc<Mutex<Box<dyn AudioBackend>>>,
        echo_arc: &Arc<Mutex<EchoGate>>,
        playback_seq: &mut u64,
        event: LiveCortexEvent,
    ) {
        let now_ms = unix_timestamp_ms();
        match event {
            LiveCortexEvent::SpeechStarted => {
                echo_arc.lock().await.flush_playback();
                let _ = audio_arc.lock().await.flush_playback().await;
                let mut st = state_arc.lock().await;
                st.last_activity_at_ms = now_ms;
                st.speaking = false;
                let scene_gen = st.floor.on_barge_in();
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::PhaseChanged {
                        phase: st.floor.phase(),
                        expression_hint: BotLiveExpressionHint::from_phase(st.floor.phase(), false),
                        scene_generation: scene_gen,
                    },
                );
            }
            LiveCortexEvent::InputTranscriptDelta { text, is_final } => {
                if is_final {
                    if let Some(cmd) = parse_instant_local_command(&text) {
                        match cmd {
                            InstantLocalCommand::HardStop => {
                                let _ = self.hard_stop("owner spoken stop").await;
                                return;
                            }
                            InstantLocalCommand::ClearOverlay => {
                                self.handle_instant_clear_overlay(state_arc, &text, now_ms)
                                    .await;
                                return;
                            }
                            InstantLocalCommand::ScrollDown => {
                                self.handle_instant_scroll(
                                    state_arc,
                                    &text,
                                    -INSTANT_SCROLL_DELTA_PX,
                                    now_ms,
                                )
                                .await;
                                return;
                            }
                            InstantLocalCommand::ScrollUp => {
                                self.handle_instant_scroll(
                                    state_arc,
                                    &text,
                                    INSTANT_SCROLL_DELTA_PX,
                                    now_ms,
                                )
                                .await;
                                return;
                            }
                        }
                    }

                    let voice_confirm = {
                        let mut st = state_arc.lock().await;
                        st.last_activity_at_ms = now_ms;
                        if let Some(resolution) =
                            st.confirm_gate.try_resolve_owner_voice(&text, now_ms)
                        {
                            let waiter = st.pending_confirm_waiter.take();
                            st.floor.exit_confirm();
                            Some((
                                st.session_id.clone(),
                                st.bot_id.clone(),
                                st.floor.phase(),
                                st.floor.scene_generation(),
                                st.speaking,
                                resolution,
                                waiter,
                            ))
                        } else {
                            None
                        }
                    };
                    if let Some((
                        session_id,
                        bot_id,
                        phase,
                        scene_gen,
                        speaking,
                        resolution,
                        waiter,
                    )) = voice_confirm
                    {
                        if let Some(tx) = waiter {
                            let _ = tx.send(resolution.clone());
                        }
                        self.emit_event(
                            &session_id,
                            &bot_id,
                            BotLiveCoPilotEventKind::TranscriptDelta {
                                role: BotLiveTranscriptRole::User,
                                text,
                                is_final: true,
                            },
                        );
                        self.emit_event(
                            &session_id,
                            &bot_id,
                            BotLiveCoPilotEventKind::ConfirmResolved { resolution },
                        );
                        self.emit_event(
                            &session_id,
                            &bot_id,
                            BotLiveCoPilotEventKind::PhaseChanged {
                                phase,
                                expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                                scene_generation: scene_gen,
                            },
                        );
                        return;
                    }
                }
                let mut st = state_arc.lock().await;
                st.last_activity_at_ms = now_ms;
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::TranscriptDelta {
                        role: BotLiveTranscriptRole::User,
                        text,
                        is_final,
                    },
                );
            }
            LiveCortexEvent::OutputTextDelta { text, is_final } => {
                let mut st = state_arc.lock().await;
                st.last_activity_at_ms = now_ms;
                if !is_final {
                    st.speaking = true;
                }
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::TranscriptDelta {
                        role: BotLiveTranscriptRole::Bot,
                        text,
                        is_final,
                    },
                );
            }
            LiveCortexEvent::AudioOut24k(pcm) => {
                let should_play = {
                    let mut st = state_arc.lock().await;
                    st.last_activity_at_ms = now_ms;
                    if st.speak_replies && !st.floor.is_hard_stopped() {
                        st.speaking = true;
                        true
                    } else {
                        false
                    }
                };
                if should_play && !pcm.is_empty() {
                    echo_arc.lock().await.record_playback_chunk(
                        &pcm,
                        PLAYBACK_SAMPLE_RATE_HZ,
                        now_ms,
                    );
                    let _ = audio_arc
                        .lock()
                        .await
                        .play_24k(PlaybackKey(*playback_seq), pcm)
                        .await;
                }
            }
            LiveCortexEvent::Interrupted => {
                echo_arc.lock().await.flush_playback();
                let _ = audio_arc.lock().await.flush_playback().await;
                *playback_seq = playback_seq.wrapping_add(1);
                let mut st = state_arc.lock().await;
                st.speaking = false;
                let _ = st.pending_confirm_waiter.take();
                if let Some(task) = st.active_tool_task.take() {
                    task.abort();
                }
                let scene_gen = st.floor.on_barge_in();
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::PhaseChanged {
                        phase: st.floor.phase(),
                        expression_hint: BotLiveExpressionHint::from_phase(st.floor.phase(), false),
                        scene_generation: scene_gen,
                    },
                );
            }
            LiveCortexEvent::ToolCallsCancelled { .. } => {
                let mut st = state_arc.lock().await;
                st.confirm_gate.clear();
                let _ = st.pending_confirm_waiter.take();
                if let Some(task) = st.active_tool_task.take() {
                    task.abort();
                }
                let _ = st.floor.on_barge_in();
            }
            LiveCortexEvent::ToolCalls(calls) => {
                // Run tool execution on a child task so the Cortex event pump stays
                // responsive to voice barge-in, spoken hard-stop, and spoken confirm
                // resolutions while `live_act` is suspended on `ConfirmGate`.
                let runtime_tools = Arc::clone(self);
                let state_tools = Arc::clone(state_arc);
                let backend_tools = Arc::clone(backend_arc);
                let handle = tokio::spawn(async move {
                    let mut results = Vec::with_capacity(calls.len());
                    for call in calls {
                        let result = runtime_tools.execute_live_tool(&state_tools, call).await;
                        results.push(result);
                    }
                    let _ = backend_tools.lock().await.send_tool_results(results).await;
                });
                let mut st = state_arc.lock().await;
                if let Some(prev) = st.active_tool_task.replace(handle) {
                    prev.abort();
                }
            }
            LiveCortexEvent::TurnComplete => {
                *playback_seq = playback_seq.wrapping_add(1);
                let pending_notice = {
                    let mut st = state_arc.lock().await;
                    st.speaking = false;
                    st.queued_worker_notices.pop_front()
                };
                if let Some(notice) = pending_notice {
                    let _ = backend_arc.lock().await.send_text(notice).await;
                }
            }
            LiveCortexEvent::Error { message, .. } => {
                let st = state_arc.lock().await;
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::TranscriptDelta {
                        role: BotLiveTranscriptRole::System,
                        text: message,
                        is_final: true,
                    },
                );
            }
            LiveCortexEvent::SessionRotating { reason, .. } => {
                let mut st = state_arc.lock().await;
                st.last_activity_at_ms = now_ms;
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::TranscriptDelta {
                        role: BotLiveTranscriptRole::System,
                        text: format!(
                            "Refreshing live session connection ({reason}); context preserved."
                        ),
                        is_final: true,
                    },
                );
            }
            LiveCortexEvent::Usage(_) => {}
        }
    }

    async fn enqueue_worker_notice(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        backend_arc: &Arc<Mutex<Box<dyn LiveCortexBackend>>>,
        notice: String,
        linked_session: Option<VibexSessionId>,
    ) {
        let deliver_now = {
            let mut st = state_arc.lock().await;
            if let Some(ref sid) = linked_session {
                if !st.linked_worker_sessions.contains(sid) {
                    st.linked_worker_sessions.push(sid.clone());
                }
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::WorkerStatusLinked {
                        worker_session_id: sid.clone(),
                        summary: notice.clone(),
                    },
                );
            }
            let busy = st.speaking || st.floor.phase() == BotLiveCoPilotPhase::Acting;
            if busy {
                if st.queued_worker_notices.len() >= MAX_QUEUED_WORKER_NOTICES {
                    st.queued_worker_notices.pop_front();
                }
                st.queued_worker_notices.push_back(notice.clone());
                false
            } else {
                true
            }
        };
        if deliver_now {
            let _ = backend_arc.lock().await.send_text(notice).await;
        }
    }

    async fn execute_live_tool(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: LiveToolCall,
    ) -> LiveToolResult {
        let captured_fence = state_arc.lock().await.current_fence();
        match call.name.as_str() {
            "live_find" => self.tool_live_find(state_arc, &call).await,
            "live_act" => self.tool_live_act(state_arc, &call, &captured_fence).await,
            "live_draw" => self.tool_live_draw(state_arc, &call).await,
            "live_delegate_work" => self.tool_live_delegate_work(state_arc, &call).await,
            "live_memory_save" => self.tool_live_memory_save(state_arc, &call).await,
            "live_check" => self.tool_live_check(state_arc, &call).await,
            "live_say" => self.tool_live_say(state_arc, &call).await,
            other => {
                let msg = format!("unknown live tool `{other}`");
                LiveToolResult {
                    call_id: call.call_id,
                    name: call.name,
                    output: json!({ "error": msg }),
                    is_error: true,
                }
            }
        }
    }

    async fn tool_live_find(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
    ) -> LiveToolResult {
        let near_pointer = call
            .arguments
            .get("near_pointer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let app_id = arg_app_id(&call.arguments);
        let window_id = arg_window_id(&call.arguments);
        let query = call
            .arguments
            .get("query")
            .and_then(Value::as_str)
            .map(str::to_string);

        let computer_ctx = self.computer_tool_context(state_arc).await;
        let service = self.computer.service();

        if near_pointer {
            let point = {
                let st = state_arc.lock().await;
                st.pointer.latest_cursor()
            };
            let point = match point {
                Some(p) => Some(p),
                None => service.cursor_position().await.ok().flatten(),
            };
            if let Some(pt) = point {
                let hit = self
                    .ground_pointer(BotLivePointerGesture::Dwell, pt, None, unix_timestamp_ms())
                    .await;
                let mut st = state_arc.lock().await;
                st.floor.mark_fresh_observation();
                let sanitized = st.pointer.set_grounded_context(hit);
                return LiveToolResult {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    output: serde_json::to_value(sanitized).unwrap_or_else(|_| json!({})),
                    is_error: false,
                };
            }
        }

        if let Some(app_id) = app_id {
            let outcome = service
                .call_tool_checked(
                    &computer_ctx,
                    computer_tools::GET_APP_STATE,
                    &json!({
                        "app": app_id,
                        "window_id": window_id,
                        "include_screenshot": false,
                    }),
                )
                .await;
            match outcome {
                Ok(res) => {
                    let mut st = state_arc.lock().await;
                    st.floor.mark_fresh_observation();
                    st.active_app_id = Some(app_id);
                    if window_id.is_some() {
                        st.active_window_id = window_id;
                    }
                    return LiveToolResult {
                        call_id: call.call_id.clone(),
                        name: call.name.clone(),
                        output: json!({
                            "text": res.text,
                            "query": query,
                        }),
                        is_error: res.is_error,
                    };
                }
                Err(err) => {
                    // Never bypass explicit stop/pause/policy errors with raw engine diff.
                    if matches!(
                        err.code.as_str(),
                        computer_codes::STOPPED_BY_USER
                            | computer_codes::PAUSED_BY_USER
                            | computer_codes::PAUSED_OFFLINE
                            | computer_codes::SELF_TARGET
                            | computer_codes::CREDENTIAL_TARGET
                    ) {
                        return LiveToolResult {
                            call_id: call.call_id.clone(),
                            name: call.name.clone(),
                            output: json!({ "error": err.to_string(), "code": err.code }),
                            is_error: true,
                        };
                    }
                    // Fallback to `observe_diff` when structured observation needs diff support.
                    let diff = service
                        .observe_diff(EngineDiffRequest {
                            app_id: app_id.clone(),
                            window_id: window_id.clone(),
                            since: None,
                            query,
                            max_elements: vibex_core::COMPUTER_OBSERVE_DEFAULT_MAX_ELEMENTS,
                            screenshot: false,
                        })
                        .await;
                    return match diff {
                        Ok(obs) => {
                            let mut st = state_arc.lock().await;
                            st.floor.mark_fresh_observation();
                            st.active_app_id = Some(app_id);
                            if let Some(ref wid) = obs.state.window_id {
                                st.active_window_id = Some(wid.clone());
                            }
                            let elements: Vec<Value> = obs
                                .state
                                .elements
                                .iter()
                                .take(40)
                                .map(|el| {
                                    json!({
                                        "index": el.index,
                                        "role": el.role,
                                        "name": el.name,
                                        "bounds": el.bounds,
                                        "enabled": !el.disabled,
                                    })
                                })
                                .collect();
                            LiveToolResult {
                                call_id: call.call_id.clone(),
                                name: call.name.clone(),
                                output: json!({
                                    "window_id": obs.state.window_id,
                                    "element_count": obs.state.elements.len(),
                                    "elements": elements,
                                    "snapshot_id": obs.snapshot_id,
                                }),
                                is_error: false,
                            }
                        }
                        Err(_) => LiveToolResult {
                            call_id: call.call_id.clone(),
                            name: call.name.clone(),
                            output: json!({ "error": err.to_string(), "code": err.code }),
                            is_error: true,
                        },
                    };
                }
            }
        }

        match service
            .call_tool_checked(&computer_ctx, computer_tools::LIST_APPS, &json!({}))
            .await
        {
            Ok(res) => {
                state_arc.lock().await.floor.mark_fresh_observation();
                LiveToolResult {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    output: json!({ "text": res.text }),
                    is_error: res.is_error,
                }
            }
            Err(err) => LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": err.to_string(), "code": err.code }),
                is_error: true,
            },
        }
    }

    async fn await_live_confirm(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        spec: LiveConfirmSpec,
        foreground: bool,
        captured_fence: &SceneFence,
    ) -> Result<(), (&'static str, String)> {
        let now_ms = unix_timestamp_ms();
        let (tx, mut rx) = oneshot::channel();
        let (session_id, bot_id, request, phase, speaking, scene_gen) = {
            let mut st = state_arc.lock().await;
            let req = st.confirm_gate.open(
                spec.summary,
                spec.target_app,
                spec.target_bounds,
                spec.risk_class,
                captured_fence.scene_generation,
                now_ms,
            );
            st.floor.enter_confirm();
            st.pending_confirm_waiter = Some(tx);
            (
                st.session_id.clone(),
                st.bot_id.clone(),
                req,
                st.floor.phase(),
                st.speaking,
                st.floor.scene_generation(),
            )
        };

        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::ConfirmRequested { request },
        );
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase,
                expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                scene_generation: scene_gen,
            },
        );

        let resolution = loop {
            tokio::select! {
                res = &mut rx => {
                    match res {
                        Ok(resolution) => break resolution,
                        Err(_) => {
                            return Err((
                                bot_live_codes::HARD_STOPPED,
                                "pending desktop confirmation was cancelled".to_string(),
                            ));
                        }
                    }
                }
                _ = tokio::time::sleep(CONFIRM_EXPIRY_POLL) => {
                    let expired = {
                        let mut st = state_arc.lock().await;
                        if let Some(req) = st.confirm_gate.expire_if_due(unix_timestamp_ms()) {
                            let _ = st.pending_confirm_waiter.take();
                            st.floor.exit_confirm();
                            Some((
                                req.request_id,
                                st.floor.phase(),
                                st.speaking,
                                st.floor.scene_generation(),
                            ))
                        } else {
                            None
                        }
                    };
                    if let Some((request_id, phase, speaking, scene_gen)) = expired {
                        self.emit_event(
                            &session_id,
                            &bot_id,
                            BotLiveCoPilotEventKind::ConfirmResolved {
                                resolution: BotLiveConfirmResolution {
                                    request_id,
                                    approved: false,
                                    source: BotLiveConfirmSource::PhysicalKeyboard,
                                    resolved_at_ms: unix_timestamp_ms(),
                                },
                            },
                        );
                        self.emit_event(
                            &session_id,
                            &bot_id,
                            BotLiveCoPilotEventKind::PhaseChanged {
                                phase,
                                expression_hint: BotLiveExpressionHint::from_phase(phase, speaking),
                                scene_generation: scene_gen,
                            },
                        );
                        return Err((
                            bot_live_codes::CONFIRM_INVALID,
                            "desktop action confirmation timed out".to_string(),
                        ));
                    }
                }
            }
        };

        if !resolution.approved {
            return Err((
                bot_live_codes::CONFIRM_INVALID,
                "owner denied desktop action".to_string(),
            ));
        }

        // Re-verify SceneFence & re-enter Acting cleanly after owner approval.
        let mut st = state_arc.lock().await;
        if let Err(err) = captured_fence.verify(&st.current_fence()) {
            return Err((bot_live_codes::SCENE_DRIFTED, err.to_string()));
        }
        let cursor = st.pointer.latest_cursor();
        if let Err(reason) = st.floor.begin_action(foreground, cursor) {
            return Err((bot_live_codes::SCENE_DRIFTED, reason.to_string()));
        }
        st.last_activity_at_ms = unix_timestamp_ms();
        self.emit_event(
            &st.session_id,
            &st.bot_id,
            BotLiveCoPilotEventKind::PhaseChanged {
                phase: st.floor.phase(),
                expression_hint: BotLiveExpressionHint::from_phase(st.floor.phase(), st.speaking),
                scene_generation: st.floor.scene_generation(),
            },
        );
        Ok(())
    }

    async fn tool_live_act(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
        captured_fence: &SceneFence,
    ) -> LiveToolResult {
        let foreground = call
            .arguments
            .get("foreground")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (fallback_app, fallback_window) = {
            let st = state_arc.lock().await;
            (st.active_app_id.clone(), st.active_window_id.clone())
        };
        let default_app = arg_app_id(&call.arguments)
            .or(fallback_app)
            .unwrap_or_default();
        let default_window = arg_window_id(&call.arguments).or(fallback_window);
        let steps = call
            .arguments
            .get("steps")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if steps.is_empty() {
            return LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": "live_act requires at least one step" }),
                is_error: true,
            };
        }

        // Enforce scene fence and floor control before dispatching any desktop input.
        let (autonomy_preset, preview_lead_ms, synthetic_tracker) = {
            let mut st = state_arc.lock().await;
            if let Err(err) = captured_fence.verify(&st.current_fence()) {
                return LiveToolResult {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    output: json!({ "code": err.code(), "error": err.to_string() }),
                    is_error: true,
                };
            }
            let cursor = st.pointer.latest_cursor();
            if let Err(reason) = st.floor.begin_action(foreground, cursor) {
                return LiveToolResult {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    output: json!({ "code": bot_live_codes::SCENE_DRIFTED, "error": reason }),
                    is_error: true,
                };
            }
            self.emit_event(
                &st.session_id,
                &st.bot_id,
                BotLiveCoPilotEventKind::PhaseChanged {
                    phase: st.floor.phase(),
                    expression_hint: BotLiveExpressionHint::from_phase(
                        st.floor.phase(),
                        st.speaking,
                    ),
                    scene_generation: st.floor.scene_generation(),
                },
            );
            (
                st.autonomy_preset,
                st.preview_lead_ms,
                Arc::clone(&st.synthetic),
            )
        };

        let computer_ctx = self.computer_tool_context(state_arc).await;
        let service = self.computer.service();
        let mut executed = Vec::new();
        let mut had_error = false;

        for step in steps.iter().take(8) {
            // Re-check generation fence before EVERY step in the batch!
            {
                let st = state_arc.lock().await;
                if let Err(err) = captured_fence.verify(&st.current_fence()) {
                    executed
                        .push(json!({ "ok": false, "code": err.code(), "error": err.to_string() }));
                    had_error = true;
                    break;
                }
            }

            let kind = step.get("kind").and_then(Value::as_str).unwrap_or_default();

            // 1. Interactive Target-Anchored ConfirmGate for risky / policy-gated steps.
            if let Some(confirm_spec) =
                classify_live_step_confirm(autonomy_preset, kind, step, &default_app)
                && let Err((code, error)) = self
                    .await_live_confirm(state_arc, confirm_spec, foreground, captured_fence)
                    .await
            {
                executed.push(json!({
                    "ok": false,
                    "kind": kind,
                    "code": code,
                    "error": error,
                }));
                had_error = true;
                break;
            }

            // 2. 200 ms pre-action target preview + synthetic agent cursor guidance before pointer clicks/drags.
            if preview_lead_ms > 0
                && let Some((px, py)) = step_pointer_target(kind, step)
            {
                let step_app_owned = arg_app_id(step);
                let step_app = step_app_owned.as_deref().unwrap_or(&default_app);
                let step_win_owned = arg_window_id(step);
                let step_win = step_win_owned.as_deref().or(default_window.as_deref());
                let preview_shape = BotLiveOverlayShape::Box {
                    rect: ComputerRect {
                        x: (px - 18.0).max(0.0),
                        y: (py - 14.0).max(0.0),
                        width: 36.0,
                        height: 28.0,
                    },
                    label: Some(format!("Target · {kind}")),
                };

                let (session_id, bot_id, shapes_with_preview) = {
                    let mut st = state_arc.lock().await;
                    if st.overlay_shapes.len() >= BOT_LIVE_MAX_OVERLAY_SHAPES {
                        st.overlay_shapes.pop();
                    }
                    st.overlay_shapes.push(preview_shape.clone());
                    (
                        st.session_id.clone(),
                        st.bot_id.clone(),
                        st.overlay_shapes.clone(),
                    )
                };
                self.emit_event(
                    &session_id,
                    &bot_id,
                    BotLiveCoPilotEventKind::OverlayShapesUpdated {
                        shapes: shapes_with_preview,
                    },
                );

                let _ = service
                    .set_agent_cursor(EngineAgentCursorCommand::SetEnabled { enabled: true })
                    .await;
                synthetic_tracker.record_pointer_action(Some((px, py)), unix_timestamp_ms());
                let _ = service
                    .set_agent_cursor(EngineAgentCursorCommand::Move {
                        app_id: (!step_app.is_empty()).then(|| step_app.to_string()),
                        window_id: step_win.map(str::to_string),
                        point: (px, py),
                    })
                    .await;

                tokio::time::sleep(Duration::from_millis(preview_lead_ms)).await;

                let (cleared_shapes, fence_check) = {
                    let mut st = state_arc.lock().await;
                    let before = st.overlay_shapes.len();
                    st.overlay_shapes.retain(|shape| shape != &preview_shape);
                    let removed = st.overlay_shapes.len() != before;
                    (
                        removed.then(|| st.overlay_shapes.clone()),
                        captured_fence.verify(&st.current_fence()),
                    )
                };
                if let Some(shapes) = cleared_shapes {
                    self.emit_event(
                        &session_id,
                        &bot_id,
                        BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes },
                    );
                }
                if let Err(err) = fence_check {
                    executed.push(json!({
                        "ok": false,
                        "kind": kind,
                        "code": err.code(),
                        "error": err.to_string(),
                    }));
                    had_error = true;
                    break;
                }
            }

            record_synthetic_step(&synthetic_tracker, kind, step, unix_timestamp_ms());
            let step_result = execute_computer_step(
                service,
                &computer_ctx,
                kind,
                step,
                &default_app,
                default_window.as_deref(),
                foreground,
            )
            .await;
            record_synthetic_step(&synthetic_tracker, kind, step, unix_timestamp_ms());

            match step_result {
                Ok(summary) => {
                    let mut st = state_arc.lock().await;
                    st.action_count += 1;
                    st.last_activity_at_ms = unix_timestamp_ms();
                    executed.push(json!({ "ok": true, "kind": kind, "result": summary }));
                }
                Err(err) => {
                    executed.push(json!({
                        "ok": false,
                        "kind": kind,
                        "code": err.code,
                        "error": err.message,
                    }));
                    had_error = true;
                    break;
                }
            }
        }

        // Return floor from Acting -> Listening if not yielded or hard-stopped.
        {
            let mut st = state_arc.lock().await;
            st.floor.finish_action();
            self.emit_event(
                &st.session_id,
                &st.bot_id,
                BotLiveCoPilotEventKind::PhaseChanged {
                    phase: st.floor.phase(),
                    expression_hint: BotLiveExpressionHint::from_phase(
                        st.floor.phase(),
                        st.speaking,
                    ),
                    scene_generation: st.floor.scene_generation(),
                },
            );
        }

        LiveToolResult {
            call_id: call.call_id.clone(),
            name: call.name.clone(),
            output: json!({ "steps": executed }),
            is_error: had_error,
        }
    }

    async fn tool_live_draw(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
    ) -> LiveToolResult {
        let clear = call
            .arguments
            .get("clear")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let parsed_shapes: Vec<BotLiveOverlayShape> = call
            .arguments
            .get("shapes")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .take(BOT_LIVE_MAX_OVERLAY_SHAPES)
                    .filter_map(|v| serde_json::from_value::<BotLiveOverlayShape>(v.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();

        let (session_id, bot_id, shapes) = {
            let mut st = state_arc.lock().await;
            if clear {
                st.overlay_shapes.clear();
            } else {
                st.overlay_shapes = parsed_shapes;
            }
            (
                st.session_id.clone(),
                st.bot_id.clone(),
                st.overlay_shapes.clone(),
            )
        };
        self.emit_event(
            &session_id,
            &bot_id,
            BotLiveCoPilotEventKind::OverlayShapesUpdated {
                shapes: shapes.clone(),
            },
        );
        LiveToolResult {
            call_id: call.call_id.clone(),
            name: call.name.clone(),
            output: json!({ "shape_count": shapes.len() }),
            is_error: false,
        }
    }

    async fn tool_live_delegate_work(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
    ) -> LiveToolResult {
        let title = call
            .arguments
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("Bot SayGo delegated task")
            .to_string();
        let goal = call
            .arguments
            .get("goal")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let include_pointer = call
            .arguments
            .get("include_pointer_context")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let (bot_id, home_session_id, pointer_summary) = {
            let st = state_arc.lock().await;
            let ptr = if include_pointer {
                st.pointer.latest_context().map(|ctx| {
                    format!(
                        "Pointer context: app={}, role={}, label={}, redacted={}",
                        ctx.app_id.as_deref().unwrap_or("unknown"),
                        ctx.ax_role.as_deref().unwrap_or("unknown"),
                        ctx.ax_name.as_deref().unwrap_or("(redacted/none)"),
                        ctx.redacted
                    )
                })
            } else {
                None
            };
            (st.bot_id.clone(), st.home_session_id.clone(), ptr)
        };

        let summary = match pointer_summary {
            Some(ptr) if !goal.is_empty() => format!("{goal}\n\n{ptr}"),
            Some(ptr) => ptr,
            None => goal,
        };

        match self.bots.upsert_item(
            &bot_id,
            None,
            title.clone(),
            Some(summary),
            BotItemStatus::Working,
            home_session_id,
            Vec::new(),
            Vec::new(),
            None,
        ) {
            Ok(item) => {
                let mut st = state_arc.lock().await;
                st.created_item_ids.push(item.id.clone());
                st.push_bullet(format!("Delegated work item: {title}"));
                LiveToolResult {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    output: json!({
                        "item_id": item.id.as_str(),
                        "number": item.number,
                        "status": "working",
                    }),
                    is_error: false,
                }
            }
            Err(err) => LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": err.message, "code": err.code }),
                is_error: true,
            },
        }
    }

    async fn tool_live_memory_save(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
    ) -> LiveToolResult {
        let content = call
            .arguments
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if content.is_empty() {
            return LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": "memory content must be non-empty" }),
                is_error: true,
            };
        }
        let topic = call
            .arguments
            .get("topic")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let scope = if topic.is_some() {
            BotMemoryScope::Topic
        } else {
            BotMemoryScope::Global
        };

        let (bot_id, home_session_id) = {
            let st = state_arc.lock().await;
            (st.bot_id.clone(), st.home_session_id.clone())
        };
        let req = MemorySaveRequest {
            scope,
            session_id: home_session_id,
            topic,
            section: Some("Bot SayGo".to_string()),
            content,
            until: None,
        };
        match self
            .bots
            .save_memory(&bot_id, req, BotInputAuthority::Owner)
        {
            Ok(entry) => {
                let mut st = state_arc.lock().await;
                st.memory_journal_ids.push(entry.id.clone());
                st.push_bullet("Saved owner-confirmed note to Bot memory.".to_string());
                LiveToolResult {
                    call_id: call.call_id.clone(),
                    name: call.name.clone(),
                    output: json!({
                        "saved": true,
                        "journal_id": entry.id,
                    }),
                    is_error: false,
                }
            }
            Err(err) => LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": err.message, "code": err.code }),
                is_error: true,
            },
        }
    }

    async fn tool_live_check(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
    ) -> LiveToolResult {
        self.ensure_live_computer_session_ready(state_arc).await;
        let (fallback_app, fallback_window) = {
            let st = state_arc.lock().await;
            (st.active_app_id.clone(), st.active_window_id.clone())
        };
        let Some(app_id) = arg_app_id(&call.arguments).or(fallback_app) else {
            return LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": "live_check requires app_id" }),
                is_error: true,
            };
        };
        let req = EngineVerifyRequest {
            app_id,
            window_id: arg_window_id(&call.arguments).or(fallback_window),
            expect: vec![EngineVerifyPredicate {
                element: Some(EngineVerifyElementExpectation {
                    selector: EngineVerifyElementSelector {
                        role: call
                            .arguments
                            .get("role")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        label_contains: call
                            .arguments
                            .get("label_contains")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    },
                    exists: call.arguments.get("exists").and_then(Value::as_bool),
                    enabled: call.arguments.get("enabled").and_then(Value::as_bool),
                    selected: None,
                    value_equals: call
                        .arguments
                        .get("value_equals")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }),
                window: None,
            }],
            timeout_ms: call
                .arguments
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .map(|v| v.min(u64::from(u32::MAX)) as u32),
            stable_samples: Some(1),
            include_screenshot: false,
        };
        match self.computer.service().verify_state(req).await {
            Ok(result) => LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: serde_json::to_value(result).unwrap_or_else(|_| json!({})),
                is_error: false,
            },
            Err(err) => LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "error": err.message, "code": err.code }),
                is_error: true,
            },
        }
    }

    async fn tool_live_say(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
        call: &LiveToolCall,
    ) -> LiveToolResult {
        let text = call
            .arguments
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if text.is_empty() {
            return LiveToolResult {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                output: json!({ "displayed": false }),
                is_error: false,
            };
        }
        let st = state_arc.lock().await;
        self.emit_event(
            &st.session_id,
            &st.bot_id,
            BotLiveCoPilotEventKind::TranscriptDelta {
                role: BotLiveTranscriptRole::Bot,
                text,
                is_final: true,
            },
        );
        LiveToolResult {
            call_id: call.call_id.clone(),
            name: call.name.clone(),
            output: json!({ "displayed": true }),
            is_error: false,
        }
    }

    async fn ensure_live_computer_session_ready(&self, state_arc: &Arc<Mutex<LiveSessionState>>) {
        let (computer_session_id, phase) = {
            let st = state_arc.lock().await;
            (st.computer_session_id.clone(), st.floor.phase())
        };
        if matches!(
            phase,
            BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
        ) {
            return;
        }
        self.computer.note_heartbeat();
        if let Ok(true) = self
            .computer
            .service()
            .resume_if_paused_offline(&computer_session_id)
            .await
        {
            tracing::info!(
                target: "vibex_bot_live",
                computer_session_id = computer_session_id.as_str(),
                "auto-resumed PausedOffline computer session for active SayGo session"
            );
        }
    }

    async fn computer_tool_context(
        &self,
        state_arc: &Arc<Mutex<LiveSessionState>>,
    ) -> ComputerToolContext {
        self.ensure_live_computer_session_ready(state_arc).await;
        let st = state_arc.lock().await;
        let mut ctx =
            ComputerToolContext::new(st.computer_session_id.clone(), ComputerToolTier::Visual);
        ctx.agent_session_id = st.home_session_id.clone();
        ctx.agent_label = format!("Bot Live ({})", st.bot_name);
        ctx
    }

    fn resolve_stt_endpoint(
        &self,
        provider_service: &ProviderConfigService,
        stt: &BotLiveSttConfig,
    ) -> VibexResult<Option<ComposedSttEndpoint>> {
        match stt {
            BotLiveSttConfig::Off | BotLiveSttConfig::Builtin { .. } => Ok(None),
            BotLiveSttConfig::LocalLoopback { base_url, language } => {
                Ok(Some(ComposedSttEndpoint {
                    base_url: base_url.clone(),
                    model: "whisper-1".to_string(),
                    language: language.clone(),
                    bearer_token: None,
                    local_loopback_only: true,
                    timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                }))
            }
            BotLiveSttConfig::Provider {
                provider_profile_id,
                model,
                language,
            } => {
                let (base_url, bearer_token) =
                    resolve_provider_http_endpoint(provider_service, provider_profile_id)?;
                Ok(Some(ComposedSttEndpoint {
                    base_url,
                    model: model.clone(),
                    language: language.clone(),
                    bearer_token,
                    local_loopback_only: false,
                    timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                }))
            }
        }
    }

    fn resolve_backend(
        &self,
        bot_id: &BotId,
        selection: &BotLiveBackendSelection,
    ) -> VibexResult<Box<dyn LiveCortexBackend>> {
        let provider_service = self.providers.service();
        match selection {
            BotLiveBackendSelection::BotDefault { stt } => {
                let stt_mode = match stt {
                    BotLiveSttConfig::Off => crate::bot_live_agent::BotAgentSttMode::Off,
                    BotLiveSttConfig::Builtin { model_id, language } => {
                        crate::bot_live_agent::BotAgentSttMode::Builtin {
                            speech: Arc::clone(&self.speech),
                            model_id: model_id.clone(),
                            language: language.clone(),
                        }
                    }
                    BotLiveSttConfig::LocalLoopback { .. } | BotLiveSttConfig::Provider { .. } => {
                        match self.resolve_stt_endpoint(&provider_service, stt)? {
                            Some(ep) => crate::bot_live_agent::BotAgentSttMode::Http(ep),
                            None => crate::bot_live_agent::BotAgentSttMode::Off,
                        }
                    }
                };
                let backend = crate::bot_live_agent::BotAgentLiveBackend::new(
                    self.bots.clone(),
                    bot_id.clone(),
                    stt_mode,
                    LocalVadConfig::default(),
                )
                .map_err(VibexError::from)?;
                Ok(Box::new(backend))
            }
            BotLiveBackendSelection::NativeRealtime {
                protocol,
                provider_profile_id,
                endpoint_url,
                model,
            } => {
                if protocol.eq_ignore_ascii_case("mock") {
                    return Ok(Box::new(MockLiveCortexBackend::new(Vec::new())));
                }
                let (resolved_url, resolved_secret) = resolve_native_realtime_connection(
                    &provider_service,
                    protocol,
                    provider_profile_id.as_deref(),
                    endpoint_url.as_deref(),
                    model,
                )?;
                let cfg = build_native_realtime_config(protocol, resolved_url, resolved_secret);
                let wire = wire_for_protocol(protocol, model).map_err(VibexError::from)?;
                Ok(Box::new(NativeRealtimeBackend::new(cfg, wire)))
            }
            BotLiveBackendSelection::Composed {
                brain_source,
                stt,
                tts,
            } => {
                let brain = match brain_source {
                    BotLiveBrainSource::Gateway { model } => {
                        let base_url = self.model_gateway.base_url().ok_or_else(|| {
                            VibexError::capability(
                                bot_live_codes::PROVIDER_NOT_CONFIGURED,
                                "Model Gateway is not running; start it or choose a Provider Profile for Bot SayGo",
                            )
                        })?;
                        ComposedBrainEndpoint {
                            base_url,
                            model: model.clone(),
                            bearer_token: None,
                            via_model_gateway: true,
                            timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                        }
                    }
                    BotLiveBrainSource::Provider {
                        provider_profile_id,
                        model,
                    } => {
                        let (base_url, bearer_token) =
                            resolve_provider_http_endpoint(&provider_service, provider_profile_id)?;
                        ComposedBrainEndpoint {
                            base_url,
                            model: model.clone(),
                            bearer_token,
                            via_model_gateway: false,
                            timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                        }
                    }
                };

                let stt_endpoint = self.resolve_stt_endpoint(&provider_service, stt)?;

                let tts_endpoint = match tts {
                    BotLiveTtsConfig::Off => ComposedTtsEndpoint::Off,
                    BotLiveTtsConfig::SystemNative { voice } => ComposedTtsEndpoint::SystemNative {
                        voice: voice.clone(),
                        timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                        command_override: None,
                    },
                    BotLiveTtsConfig::LocalLoopback { base_url, voice } => {
                        ComposedTtsEndpoint::OpenAiCompat {
                            base_url: base_url.clone(),
                            model: "tts-1".to_string(),
                            voice: voice.clone().unwrap_or_else(|| "alloy".to_string()),
                            bearer_token: None,
                            local_loopback_only: true,
                            timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                        }
                    }
                    BotLiveTtsConfig::Provider {
                        provider_profile_id,
                        model,
                        voice,
                    } => {
                        let (base_url, bearer_token) =
                            resolve_provider_http_endpoint(&provider_service, provider_profile_id)?;
                        ComposedTtsEndpoint::OpenAiCompat {
                            base_url,
                            model: model.clone(),
                            voice: voice.clone().unwrap_or_else(|| "alloy".to_string()),
                            bearer_token,
                            local_loopback_only: false,
                            timeout: DEFAULT_HTTP_TURN_TIMEOUT,
                        }
                    }
                };

                let backend = ComposedStreamingBackend::new(ComposedBackendConfig {
                    brain,
                    stt: stt_endpoint,
                    tts: tts_endpoint,
                    vad: LocalVadConfig::default(),
                })
                .map_err(VibexError::from)?;
                Ok(Box::new(backend))
            }
        }
    }

    async fn run_mic_capture_pump(
        self: &Arc<Self>,
        mut mic_rx: tokio::sync::mpsc::Receiver<Vec<i16>>,
        state_mic: Arc<Mutex<LiveSessionState>>,
        backend_mic: Arc<Mutex<Box<dyn LiveCortexBackend>>>,
        audio_mic: Arc<Mutex<Box<dyn AudioBackend>>>,
        echo_mic: Arc<Mutex<EchoGate>>,
    ) {
        while let Some(pcm) = mic_rx.recv().await {
            let now_ms = unix_timestamp_ms();
            let skip = {
                let st = state_mic.lock().await;
                st.muted || st.floor.is_hard_stopped()
            };
            if skip {
                continue;
            }
            let decision = echo_mic.lock().await.evaluate_mic_frame(&pcm, now_ms);
            if decision.barge_in_detected {
                echo_mic.lock().await.flush_playback();
                let _ = audio_mic.lock().await.flush_playback().await;
                let _ = backend_mic.lock().await.interrupt().await;
                let mut st = state_mic.lock().await;
                st.speaking = false;
                let scene_gen = st.floor.on_barge_in();
                self.emit_event(
                    &st.session_id,
                    &st.bot_id,
                    BotLiveCoPilotEventKind::PhaseChanged {
                        phase: st.floor.phase(),
                        expression_hint: BotLiveExpressionHint::from_phase(st.floor.phase(), false),
                        scene_generation: scene_gen,
                    },
                );
            }
            if decision.forward_audio {
                {
                    let mut st = state_mic.lock().await;
                    st.last_activity_at_ms = now_ms;
                }
                if backend_mic.lock().await.send_audio_16k(pcm).await.is_err() {
                    break;
                }
            }
        }
    }

    async fn wait_for_stt_model_and_start_capture(
        self: Arc<Self>,
        model_id: String,
        mut speech_rx: broadcast::Receiver<vibex_speech::SpeechEvent>,
        state: Arc<Mutex<LiveSessionState>>,
        backend: Arc<Mutex<Box<dyn LiveCortexBackend>>>,
        audio: Arc<Mutex<Box<dyn AudioBackend>>>,
        echo_gate: Arc<Mutex<EchoGate>>,
    ) {
        let mut ready = self.speech.is_builtin_model_ready(&model_id);
        while !ready {
            match speech_rx.recv().await {
                Ok(vibex_speech::SpeechEvent::StatusChanged(snap)) => {
                    let installed = snap.runtime_installed
                        && snap
                            .models
                            .iter()
                            .any(|m| m.entry.id == model_id && m.installed);
                    if installed && snap.download.is_none() {
                        ready = true;
                        break;
                    }
                    if let Some(dl) = snap.download.as_ref().filter(|d| d.model_id == model_id) {
                        let pct = speech_download_percent(dl);
                        let changed = {
                            let mut st = state.lock().await;
                            if !st.stt_model_downloading || st.stt_download_percent != Some(pct) {
                                st.stt_model_downloading = true;
                                st.stt_download_percent = Some(pct);
                                Some((st.session_id.clone(), st.bot_id.clone()))
                            } else {
                                None
                            }
                        };
                        if let Some((sid, bid)) = changed {
                            self.emit_event(
                                &sid,
                                &bid,
                                BotLiveCoPilotEventKind::SttModelDownloadStateChanged {
                                    downloading: true,
                                    percent: Some(pct),
                                    error: None,
                                },
                            );
                        }
                    } else if snap.download.is_none() {
                        let err_msg = snap.last_error.clone().unwrap_or_else(|| {
                            "Offline speech model download was cancelled.".to_string()
                        });
                        let changed = {
                            let mut st = state.lock().await;
                            if st.stt_model_downloading {
                                st.stt_model_downloading = false;
                                st.stt_download_percent = None;
                                Some((st.session_id.clone(), st.bot_id.clone()))
                            } else {
                                None
                            }
                        };
                        if let Some((sid, bid)) = changed {
                            self.emit_event(
                                &sid,
                                &bid,
                                BotLiveCoPilotEventKind::SttModelDownloadStateChanged {
                                    downloading: false,
                                    percent: None,
                                    error: Some(err_msg),
                                },
                            );
                        }
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if self.speech.is_builtin_model_ready(&model_id) {
                        ready = true;
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }

        if !ready {
            return;
        }

        let capture_result = audio.lock().await.start_capture_16k().await;
        let now_ms = unix_timestamp_ms();
        let (sid, bid, degraded_caps) = {
            let mut st = state.lock().await;
            st.stt_model_downloading = false;
            st.stt_download_percent = None;
            st.last_activity_at_ms = now_ms;
            let degraded = match &capture_result {
                Ok(_) => None,
                Err(err) => {
                    let reason =
                        format!("Microphone capture unavailable after speech model install: {err}");
                    st.capabilities.audio_capture = BotLiveCapabilitySupport::Degraded;
                    if !st.capabilities.notes.iter().any(|n| n == &reason) {
                        st.capabilities.notes.push(reason.clone());
                    }
                    Some((reason, st.capabilities.clone()))
                }
            };
            (st.session_id.clone(), st.bot_id.clone(), degraded)
        };
        self.emit_event(
            &sid,
            &bid,
            BotLiveCoPilotEventKind::SttModelDownloadStateChanged {
                downloading: false,
                percent: None,
                error: None,
            },
        );
        if let Some((reason, capabilities)) = degraded_caps {
            self.emit_event(
                &sid,
                &bid,
                BotLiveCoPilotEventKind::CapabilitiesDegraded {
                    reason,
                    capabilities,
                },
            );
        }
        if let Ok(mic_rx) = capture_result {
            self.run_mic_capture_pump(mic_rx, state, backend, audio, echo_gate)
                .await;
        }
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::AcqRel)
    }

    fn emit_event(
        &self,
        session_id: &BotLiveSessionId,
        bot_id: &BotId,
        kind: BotLiveCoPilotEventKind,
    ) {
        let seq = self.next_seq();
        self.emit_event_with_seq(seq, session_id, bot_id, kind);
    }

    fn emit_event_with_seq(
        &self,
        seq: u64,
        session_id: &BotLiveSessionId,
        bot_id: &BotId,
        kind: BotLiveCoPilotEventKind,
    ) {
        let _ = self.events.send(BotLiveCoPilotEvent {
            seq,
            session_id: session_id.clone(),
            bot_id: bot_id.clone(),
            timestamp_ms: unix_timestamp_ms(),
            kind,
        });
    }
}

fn step_pointer_target(kind: &str, step: &Value) -> Option<(f64, f64)> {
    match kind {
        "click" | "double_click" | "right_click" | "drag" => step
            .get("x")
            .and_then(Value::as_f64)
            .zip(step.get("y").and_then(Value::as_f64)),
        _ => None,
    }
}

fn parse_risk_class_hint(raw: Option<&str>) -> ComputerRiskClass {
    match raw.map(str::trim).unwrap_or_default() {
        "credential_target" => ComputerRiskClass::CredentialTarget,
        "clipboard_read" => ComputerRiskClass::ClipboardRead,
        "clipboard_write" => ComputerRiskClass::ClipboardWrite,
        "file_deletion_or_share" => ComputerRiskClass::FileDeletionOrShare,
        "launch_app" => ComputerRiskClass::LaunchApp,
        "kill_app" => ComputerRiskClass::KillApp,
        "self_target" => ComputerRiskClass::SelfTarget,
        "foreground_escalation" => ComputerRiskClass::ForegroundEscalation,
        "ordinary" => ComputerRiskClass::Ordinary,
        _ => ComputerRiskClass::DestructiveClick,
    }
}

struct LiveConfirmSpec {
    risk_class: ComputerRiskClass,
    summary: String,
    target_app: String,
    target_bounds: Option<ComputerRect>,
}

fn classify_live_step_confirm(
    autonomy_preset: BotAutonomyPreset,
    kind: &str,
    step: &Value,
    default_app: &str,
) -> Option<LiveConfirmSpec> {
    if kind == "wait" {
        return None;
    }
    let target_app = step
        .get("app_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_app)
        .to_string();
    let target_bounds = step_pointer_target(kind, step).map(|(x, y)| ComputerRect {
        x: (x - 24.0).max(0.0),
        y: (y - 18.0).max(0.0),
        width: 48.0,
        height: 36.0,
    });

    if step
        .get("requires_confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let risk_class = parse_risk_class_hint(step.get("risk_class").and_then(Value::as_str));
        let summary = step
            .get("confirm_summary")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Confirm `{kind}` on {}", app_display(&target_app)));
        return Some(LiveConfirmSpec {
            risk_class,
            summary,
            target_app,
            target_bounds,
        });
    }

    if kind == "launch_app" {
        return Some(LiveConfirmSpec {
            risk_class: ComputerRiskClass::LaunchApp,
            summary: format!("Launch application {}", app_display(&target_app)),
            target_app,
            target_bounds,
        });
    }

    let hint_text = [
        step.get("label").and_then(Value::as_str),
        step.get("element_ref").and_then(Value::as_str),
        step.get("text").and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase();

    let deletion_keywords = [
        "delete",
        "erase",
        "remove permanently",
        "format disk",
        "empty trash",
        "删除",
        "永久删除",
        "清空回收站",
        "格式化",
    ];
    if deletion_keywords.iter().any(|kw| hint_text.contains(kw)) {
        return Some(LiveConfirmSpec {
            risk_class: ComputerRiskClass::FileDeletionOrShare,
            summary: format!("Destructive `{kind}` on {}", app_display(&target_app)),
            target_app,
            target_bounds,
        });
    }

    let irreversible_keywords = [
        "confirm payment",
        "submit order",
        "checkout",
        "transfer",
        "publish",
        "send message",
        "支付",
        "付款",
        "转账",
        "提交订单",
        "立即发布",
    ];
    if irreversible_keywords
        .iter()
        .any(|kw| hint_text.contains(kw))
    {
        return Some(LiveConfirmSpec {
            risk_class: ComputerRiskClass::DestructiveClick,
            summary: format!("Irreversible `{kind}` on {}", app_display(&target_app)),
            target_app,
            target_bounds,
        });
    }

    if autonomy_preset == BotAutonomyPreset::Cautious {
        return Some(LiveConfirmSpec {
            risk_class: ComputerRiskClass::Ordinary,
            summary: format!("Approve `{kind}` on {}", app_display(&target_app)),
            target_app,
            target_bounds,
        });
    }

    None
}

fn app_display(app: &str) -> &str {
    if app.trim().is_empty() {
        "active window"
    } else {
        app
    }
}

fn record_synthetic_step(tracker: &SyntheticActionTracker, kind: &str, step: &Value, now_ms: i64) {
    match kind {
        "click" | "double_click" | "right_click" | "scroll" => {
            let pt = step
                .get("x")
                .and_then(Value::as_f64)
                .zip(step.get("y").and_then(Value::as_f64));
            tracker.record_pointer_action(pt, now_ms);
        }
        "drag" => {
            let from = step
                .get("x")
                .and_then(Value::as_f64)
                .zip(step.get("y").and_then(Value::as_f64));
            let to = step
                .get("to_x")
                .and_then(Value::as_f64)
                .zip(step.get("to_y").and_then(Value::as_f64));
            tracker.record_pointer_action(from, now_ms);
            if to.is_some() {
                tracker.record_pointer_action(to, now_ms);
            }
        }
        "type_text" | "set_value" | "press_key" => {
            tracker.record_keyboard_action(now_ms);
        }
        _ => {}
    }
}

fn arg_non_empty_str(args: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = args
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(val.to_string());
        }
    }
    None
}

fn arg_app_id(args: &Value) -> Option<String> {
    arg_non_empty_str(args, &["app_id", "app"])
}

fn arg_window_id(args: &Value) -> Option<String> {
    arg_non_empty_str(args, &["window_id", "windowId"])
}

fn arg_element_ref(args: &Value) -> Option<String> {
    arg_non_empty_str(args, &["element_ref", "element"])
}

async fn execute_computer_step(
    service: &ComputerService,
    ctx: &ComputerToolContext,
    kind: &str,
    step: &Value,
    default_app: &str,
    default_window: Option<&str>,
    foreground: bool,
) -> Result<Value, vibex_computer::ComputerError> {
    let app_owned = arg_app_id(step);
    let app = app_owned.as_deref().unwrap_or(default_app);
    let window_owned = arg_window_id(step);
    let window = window_owned.as_deref().or(default_window);
    let element_ref = arg_element_ref(step);

    match kind {
        "wait" => {
            let ms = step
                .get("wait_ms")
                .and_then(Value::as_u64)
                .unwrap_or(250)
                .min(5_000);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Ok(json!({ "waited_ms": ms }))
        }
        "drag" => {
            let from_x = step
                .get("x")
                .or_else(|| step.get("from_x"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let from_y = step
                .get("y")
                .or_else(|| step.get("from_y"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let to_x = step.get("to_x").and_then(Value::as_f64).unwrap_or(from_x);
            let to_y = step.get("to_y").and_then(Value::as_f64).unwrap_or(from_y);
            let modifiers = step
                .get("modifiers")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let result = service
                .drag_checked(EngineDrag {
                    app_id: app.to_string(),
                    window_id: window.map(str::to_string),
                    from: (from_x, from_y),
                    to: (to_x, to_y),
                    button: "left".to_string(),
                    duration_ms: Some(300),
                    steps: Some(15),
                    modifiers,
                    delivery: if foreground {
                        EngineDelivery::Foreground
                    } else {
                        EngineDelivery::Background
                    },
                })
                .await?;
            Ok(json!({ "asserted": result.asserted }))
        }
        "click" | "double_click" | "right_click" => {
            let mut args = json!({ "app": app });
            if let Some(win) = window {
                args["window_id"] = json!(win);
            }
            if let Some(el) = element_ref {
                args["element"] = json!(el);
            } else if let (Some(x), Some(y)) = (
                step.get("x").and_then(Value::as_f64),
                step.get("y").and_then(Value::as_f64),
            ) {
                args["x"] = json!(x);
                args["y"] = json!(y);
            }
            if kind == "double_click" {
                args["click_count"] = json!(2);
            } else if kind == "right_click" {
                args["button"] = json!("right");
            }
            if foreground {
                args["delivery_mode"] = json!("foreground");
            }
            let out = service
                .call_tool_checked(ctx, computer_tools::CLICK, &args)
                .await?;
            Ok(json!({ "text": out.text }))
        }
        "type_text" => {
            let mut args = json!({
                "app": app,
                "text": step.get("text").and_then(Value::as_str).unwrap_or_default(),
            });
            if let Some(win) = window {
                args["window_id"] = json!(win);
            }
            if let Some(el) = element_ref {
                args["element"] = json!(el);
            }
            if foreground {
                args["delivery_mode"] = json!("foreground");
            }
            let out = service
                .call_tool_checked(ctx, computer_tools::TYPE_TEXT, &args)
                .await?;
            Ok(json!({ "text": out.text }))
        }
        "set_value" => {
            let value = step
                .get("value")
                .or_else(|| step.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut args = json!({
                "app": app,
                "element": element_ref.unwrap_or_default(),
                "value": value,
            });
            if let Some(win) = window {
                args["window_id"] = json!(win);
            }
            if foreground {
                args["delivery_mode"] = json!("foreground");
            }
            let out = service
                .call_tool_checked(ctx, computer_tools::SET_VALUE, &args)
                .await?;
            Ok(json!({ "text": out.text }))
        }
        "press_key" => {
            let mut args = json!({
                "app": app,
                "key": step.get("key").and_then(Value::as_str).unwrap_or_default(),
            });
            if let Some(win) = window {
                args["window_id"] = json!(win);
            }
            if let Some(mods) = step.get("modifiers") {
                args["modifiers"] = mods.clone();
            }
            if foreground {
                args["delivery_mode"] = json!("foreground");
            }
            let out = service
                .call_tool_checked(ctx, computer_tools::PRESS_KEY, &args)
                .await?;
            Ok(json!({ "text": out.text }))
        }
        "scroll" => {
            let delta_x = step.get("delta_x").and_then(Value::as_f64).unwrap_or(0.0);
            let delta_y = step
                .get("delta_y")
                .and_then(Value::as_f64)
                .unwrap_or(if delta_x == 0.0 { -240.0 } else { 0.0 });
            let mut args = json!({
                "app": app,
                "delta_x": delta_x,
                "delta_y": delta_y,
            });
            if let Some(win) = window {
                args["window_id"] = json!(win);
            }
            if let (Some(x), Some(y)) = (
                step.get("x").and_then(Value::as_f64),
                step.get("y").and_then(Value::as_f64),
            ) {
                args["x"] = json!(x);
                args["y"] = json!(y);
            }
            if foreground {
                args["delivery_mode"] = json!("foreground");
            }
            let out = service
                .call_tool_checked(ctx, computer_tools::SCROLL, &args)
                .await?;
            Ok(json!({ "text": out.text }))
        }
        "launch_app" => {
            let out = service
                .call_tool_checked(ctx, computer_tools::LAUNCH_APP, &json!({ "app": app }))
                .await?;
            Ok(json!({ "text": out.text }))
        }
        other => Err(vibex_computer::ComputerError::validation(
            computer_codes::DRIVER_REFUSED,
            format!("unsupported live_act step kind `{other}`"),
        )),
    }
}

fn format_worker_notice(
    bot_id: &BotId,
    event: &BotEvent,
) -> Option<(String, Option<VibexSessionId>)> {
    match event {
        BotEvent::ItemUpserted { item } if &item.bot_id == bot_id => {
            let status = match item.status {
                BotItemStatus::Planned => "planned",
                BotItemStatus::Working => "working",
                BotItemStatus::Waiting => "waiting",
                BotItemStatus::NeedsYou => "needs_you",
                BotItemStatus::Done => "done",
                BotItemStatus::Canceled => "canceled",
            };
            Some((
                format!(
                    "[From worker · item #{} ({}) · status={} · authority=info_only]",
                    item.number, item.title, status
                ),
                item.question
                    .as_ref()
                    .and_then(|q| q.session_id.clone())
                    .or_else(|| item.origin_session_id.clone()),
            ))
        }
        BotEvent::NeedsYouUpdated {
            bot_id: ev_bot,
            pending_count,
        } if ev_bot == bot_id && *pending_count > 0 => Some((
            format!(
                "[From worker · needs_you · pending={} · authority=info_only]",
                pending_count
            ),
            None,
        )),
        BotEvent::ManagedSessionUpdated { record } if &record.bot_id == bot_id => Some((
            format!(
                "[From worker · session={} · state={:?} · authority=info_only]",
                record.session_id.as_str(),
                record.state
            ),
            Some(record.session_id.clone()),
        )),
        _ => None,
    }
}

fn speech_download_percent(dl: &vibex_speech::SpeechDownloadProgress) -> u8 {
    dl.downloaded_bytes
        .saturating_mul(100)
        .checked_div(dl.total_bytes)
        .unwrap_or(0)
        .min(100) as u8
}

fn mode_slug(mode: BotLiveCoPilotMode) -> &'static str {
    match mode {
        BotLiveCoPilotMode::Guide => "guide",
        BotLiveCoPilotMode::CoOp => "co_op",
        BotLiveCoPilotMode::Demonstrate => "demonstrate",
    }
}

fn load_enabled_provider(
    providers: &ProviderConfigService,
    profile_id_str: &str,
) -> VibexResult<ModelProviderProfile> {
    let profile_id = ModelProviderProfileId::parse(profile_id_str).map_err(|_| {
        VibexError::validation(
            bot_live_codes::PROVIDER_NOT_CONFIGURED,
            "invalid provider profile id for Bot SayGo",
        )
    })?;
    let profile = providers
        .list_model_provider_profiles()?
        .into_iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| {
            VibexError::validation(
                bot_live_codes::PROVIDER_NOT_CONFIGURED,
                "configured Bot SayGo Provider Profile no longer exists",
            )
        })?;
    if profile.status != ModelProviderProfileStatus::Enabled {
        return Err(VibexError::validation(
            bot_live_codes::PROVIDER_NOT_CONFIGURED,
            "configured Bot SayGo Provider Profile is disabled",
        ));
    }
    Ok(profile)
}

fn resolve_profile_secret(profile: &ModelProviderProfile) -> VibexResult<Option<String>> {
    let Some(cred) = profile.credentials.first() else {
        return Ok(None);
    };
    let Some(reference) = cred.credential.secret_reference() else {
        return Ok(None);
    };
    secrets::resolve_provider_secret_reference(
        reference.backend,
        reference.setup_state,
        &reference.lookup_key,
    )
    .map_err(|err| {
        VibexError::validation(
            bot_live_codes::PROVIDER_NOT_CONFIGURED,
            format!("Bot SayGo Provider Key could not be read ({})", err.code),
        )
    })
}

pub(crate) fn resolve_provider_http_endpoint(
    providers: &ProviderConfigService,
    profile_id_str: &str,
) -> VibexResult<(String, Option<String>)> {
    let profile = load_enabled_provider(providers, profile_id_str)?;
    let base_url = profile
        .endpoints
        .iter()
        .find(|ep| matches!(ep.kind, ModelProviderEndpointKind::Api))
        .or_else(|| profile.endpoints.first())
        .map(|ep| ep.url.trim().to_string())
        .filter(|url| !url.is_empty())
        .ok_or_else(|| {
            VibexError::validation(
                bot_live_codes::PROVIDER_NOT_CONFIGURED,
                "configured Provider Profile has no HTTP endpoint URL",
            )
        })?;
    let secret = resolve_profile_secret(&profile)?;
    Ok((base_url, secret))
}

fn resolve_native_realtime_connection(
    providers: &ProviderConfigService,
    protocol: &str,
    provider_profile_id: Option<&str>,
    endpoint_override: Option<&str>,
    model: &str,
) -> VibexResult<(String, Option<String>)> {
    let mut base_endpoint = endpoint_override
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    let mut secret = None;

    if let Some(pid) = provider_profile_id.map(str::trim).filter(|p| !p.is_empty()) {
        let profile = load_enabled_provider(providers, pid)?;
        secret = resolve_profile_secret(&profile)?;
        if base_endpoint.is_none() {
            base_endpoint = profile
                .endpoints
                .iter()
                .find(|ep| matches!(ep.kind, ModelProviderEndpointKind::Api))
                .or_else(|| profile.endpoints.first())
                .map(|ep| http_to_ws_realtime_url(&ep.url, protocol, model));
        }
    }

    let endpoint = base_endpoint.ok_or_else(|| {
        VibexError::validation(
            bot_live_codes::PROVIDER_NOT_CONFIGURED,
            "provide either an endpoint_url (e.g. ws://127.0.0.1:8099/v1/realtime) or a Provider Profile for Native Realtime",
        )
    })?;
    Ok((endpoint, secret))
}

fn strip_gemini_url_api_key(endpoint_url: &str) -> (String, Option<String>) {
    let Ok(mut parsed) = url::Url::parse(endpoint_url) else {
        return (endpoint_url.to_string(), None);
    };
    let mut extracted_key: Option<String> = None;
    let mut kept_pairs: Vec<(String, String)> = Vec::new();
    for (k, v) in parsed.query_pairs() {
        if k.eq_ignore_ascii_case("key") {
            let trimmed = v.trim();
            if extracted_key.is_none() && !trimmed.is_empty() {
                extracted_key = Some(trimmed.to_string());
            }
        } else {
            kept_pairs.push((k.into_owned(), v.into_owned()));
        }
    }
    if extracted_key.is_none() {
        return (endpoint_url.to_string(), None);
    }
    if kept_pairs.is_empty() {
        parsed.set_query(None);
    } else {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in kept_pairs {
            serializer.append_pair(&k, &v);
        }
        let query = serializer.finish();
        parsed.set_query(Some(&query));
    }
    (parsed.to_string(), extracted_key)
}

fn build_native_realtime_config(
    protocol: &str,
    endpoint_url: String,
    secret: Option<String>,
) -> NativeRealtimeConfig {
    let normalized = protocol.trim().to_ascii_lowercase();
    let trimmed_secret = secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    match normalized.as_str() {
        // Gemini Live (`BidiGenerateContent`) authenticates via `x-goog-api-key`
        // (never `Authorization: Bearer`). Also strip any user-pasted `?key=...`
        // query param into the header so raw keys never stay in URLs or logs.
        "gemini_live" | "gemini" => {
            let (clean_url, url_key) = strip_gemini_url_api_key(&endpoint_url);
            let mut cfg = NativeRealtimeConfig::new(clean_url);
            if let Some(api_key) = trimmed_secret.or(url_key) {
                cfg = cfg.with_header("x-goog-api-key", api_key);
            }
            cfg
        }
        "openai_realtime_compat" | "openai" | "local_omni" => {
            let mut cfg = NativeRealtimeConfig::new(endpoint_url);
            if let Some(token) = trimmed_secret {
                cfg = cfg.with_bearer(token);
            }
            cfg.with_header("OpenAI-Beta", "realtime=v1")
        }
        _ => {
            let mut cfg = NativeRealtimeConfig::new(endpoint_url);
            if let Some(token) = trimmed_secret {
                cfg = cfg.with_bearer(token);
            }
            cfg
        }
    }
}

fn http_to_ws_realtime_url(base_url: &str, protocol: &str, model: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
        return trimmed.to_string();
    }
    let ws_base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("wss://{trimmed}")
    };
    match protocol.trim().to_ascii_lowercase().as_str() {
        "qwen_omni_dashscope" | "qwen_omni" | "dashscope" => {
            format!("{ws_base}/api-ws/v1/realtime?model={model}")
        }
        "gemini_live" | "gemini" => {
            let origin = ws_base
                .strip_suffix("/v1beta")
                .or_else(|| ws_base.strip_suffix("/v1"))
                .unwrap_or(&ws_base);
            format!(
                "{origin}/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
            )
        }
        _ => {
            if ws_base.ends_with("/v1") {
                format!("{ws_base}/realtime?model={model}")
            } else {
                format!("{ws_base}/v1/realtime?model={model}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;
    use tempfile::TempDir;
    use vibex_computer::fixture::FixtureEngine;
    use vibex_core::{
        BOT_LIVE_SUMMARY_CORRELATION_PREFIX, BotLiveCaptureScope, BotLiveCoPilotEventKind,
        BotLiveCoPilotMode, BotLiveCoPilotPhase, BotLiveConfirmSource, BotLivePointerGesture,
        BotLiveSummary, ComputerRect, CreateBotRequest, StartBotLiveCoPilotRequest,
        TimelinePayload, bot_live_codes,
    };
    use vibex_db::{TimelineRepository, open_database};
    use vibex_realtime::{
        FloorReaction, HostInputSignal, LiveCortexEvent, LiveToolCall, MockLiveCortexBackend,
        MockScriptedStep, NullAudioBackend,
    };

    use crate::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};

    async fn test_runtime() -> (TempDir, Arc<DesktopRuntime>) {
        let dir = TempDir::new().unwrap();
        let mut config = DesktopRuntimeConfig::isolated_preview(dir.path());
        config.install_managed_adapters = false;
        config.computer_use_enabled = true;
        let runtime = DesktopRuntime::start(config).await.unwrap();
        runtime
            .computer()
            .service()
            .install_engine(Arc::new(FixtureEngine::default()));
        (dir, runtime)
    }

    async fn create_test_bot(runtime: &DesktopRuntime, name: &str) -> vibex_core::BotRecord {
        runtime
            .bots()
            .create_bot(CreateBotRequest {
                name: name.to_string(),
                description: Some("Desktop live co-pilot test bot".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("Stay calm, concise, and collaborative.".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn single_bot_desktop_lease_blocks_second_bot_and_supports_atomic_handover() {
        let (_dir, runtime) = test_runtime().await;
        let bot_a = create_test_bot(&runtime, "Alpha").await;
        let bot_b = create_test_bot(&runtime, "Beta").await;

        let live = runtime.bot_live();
        let snap_a = live
            .start_session_with_backend(
                StartBotLiveCoPilotRequest {
                    bot_id: bot_a.id.clone(),
                    mode: Some(BotLiveCoPilotMode::CoOp),
                    capture_scope: None,
                    backend: None,
                    idle_timeout_secs: None,
                    speak_replies: None,
                    pointer_copilot_enabled: None,
                    force_handover: false,
                },
                Box::new(MockLiveCortexBackend::new(Vec::new())),
            )
            .await
            .unwrap();
        assert_eq!(snap_a.bot_id, bot_a.id);

        // Concurrent claim by Bot B without force_handover MUST fail with ALREADY_ACTIVE + holder diagnostics.
        let err = live
            .start_session_with_backend(
                StartBotLiveCoPilotRequest {
                    bot_id: bot_b.id.clone(),
                    mode: Some(BotLiveCoPilotMode::CoOp),
                    capture_scope: None,
                    backend: None,
                    idle_timeout_secs: None,
                    speak_replies: None,
                    pointer_copilot_enabled: None,
                    force_handover: false,
                },
                Box::new(MockLiveCortexBackend::new(Vec::new())),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, bot_live_codes::ALREADY_ACTIVE);
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.key == "holder_bot_id" && d.value == bot_a.id.as_str())
        );

        // Explicit force_handover atomically ends & archives Bot A and claims lease for Bot B.
        let snap_b = live
            .start_session_with_backend(
                StartBotLiveCoPilotRequest {
                    bot_id: bot_b.id.clone(),
                    mode: Some(BotLiveCoPilotMode::Guide),
                    capture_scope: None,
                    backend: None,
                    idle_timeout_secs: None,
                    speak_replies: None,
                    pointer_copilot_enabled: None,
                    force_handover: true,
                },
                Box::new(MockLiveCortexBackend::new(Vec::new())),
            )
            .await
            .unwrap();
        assert_eq!(snap_b.bot_id, bot_b.id);
        assert_eq!(snap_b.phase, BotLiveCoPilotPhase::Guide);

        // Bot A's home timeline received a redacted summary notice on handover!
        let home_a = bot_a.home_session_id.as_ref().unwrap();
        let conn = open_database(&runtime.config().database_path).unwrap();
        let items = TimelineRepository::fetch_after(&conn, home_a, None, 20)
            .unwrap()
            .items;
        let summary_item = items.iter().find(|item| {
            item.provider_correlation_id
                .as_deref()
                .is_some_and(|c| c.starts_with(BOT_LIVE_SUMMARY_CORRELATION_PREFIX))
        });
        assert!(summary_item.is_some());
        if let TimelinePayload::SystemNotice(notice) = &summary_item.unwrap().payload {
            let decoded: BotLiveSummary = serde_json::from_str(&notice.message).unwrap();
            assert_eq!(decoded.end_reason, "handover");
        }

        let _ = live.stop_session("done").await;
        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn live_session_executes_tools_bridges_worker_events_and_archives_summary() {
        let (_dir, runtime) = test_runtime().await;
        let bot = create_test_bot(&runtime, "Pilot").await;
        let live = runtime.bot_live();

        // Scripted turn: live_find -> live_draw + live_delegate_work + live_memory_save + live_say.
        let mock = MockLiveCortexBackend::new(vec![
            MockScriptedStep::OnText(vec![LiveCortexEvent::ToolCalls(vec![
                LiveToolCall {
                    call_id: "c1".to_string(),
                    name: "live_find".to_string(),
                    arguments: json!({ "app_id": "com.example.notes" }),
                },
                LiveToolCall {
                    call_id: "c2".to_string(),
                    name: "live_draw".to_string(),
                    arguments: json!({
                        "shapes": [{
                            "kind": "label",
                            "point": [120.0, 240.0],
                            "text": "Save button"
                        }]
                    }),
                },
                LiveToolCall {
                    call_id: "c3".to_string(),
                    name: "live_delegate_work".to_string(),
                    arguments: json!({
                        "title": "Fix header alignment",
                        "goal": "Adjust spacing in navbar CSS"
                    }),
                },
                LiveToolCall {
                    call_id: "c4".to_string(),
                    name: "live_memory_save".to_string(),
                    arguments: json!({
                        "content": "Owner prefers dark mode screenshots."
                    }),
                },
                LiveToolCall {
                    call_id: "c5".to_string(),
                    name: "live_say".to_string(),
                    arguments: json!({
                        "text": "Queued the header fix for a worker."
                    }),
                },
            ])]),
            MockScriptedStep::OnToolResults(vec![
                LiveCortexEvent::OutputTextDelta {
                    text: "All set!".to_string(),
                    is_final: true,
                },
                LiveCortexEvent::TurnComplete,
            ]),
        ]);
        let recorder = mock.recorder();

        let _snap = live
            .start_session_with_backend(
                StartBotLiveCoPilotRequest {
                    bot_id: bot.id.clone(),
                    mode: Some(BotLiveCoPilotMode::CoOp),
                    capture_scope: None,
                    backend: None,
                    idle_timeout_secs: None,
                    speak_replies: None,
                    pointer_copilot_enabled: None,
                    force_handover: false,
                },
                Box::new(mock),
            )
            .await
            .unwrap();

        let mut events = live.subscribe_events();
        live.send_user_text("Point at Save and queue the navbar fix".to_string())
            .await
            .unwrap();

        // Wait until tool results are delivered back to the mock backend.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if !recorder.lock().unwrap().received_tool_results.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();

        let results = recorder.lock().unwrap().received_tool_results[0].clone();
        assert_eq!(results.len(), 5);
        assert!(results.iter().all(|r| !r.is_error), "results: {results:?}");

        // Verify live_draw updated snapshot overlays & live_delegate_work created a BotItem.
        let current = live.snapshot().await.unwrap();
        assert_eq!(current.overlay_shapes.len(), 1);
        let items = runtime.bots().list_items(&bot.id, false).unwrap();
        assert!(items.iter().any(|i| i.title == "Fix header alignment"));

        // Verify worker notice from BotEvent::ItemUpserted was bridged into the Live Cortex.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if recorder
                    .lock()
                    .unwrap()
                    .received_texts
                    .iter()
                    .any(|t| t.contains("[From worker") && t.contains("authority=info_only"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();

        // Verify Esc x 2 triggers HardStopped immediately.
        let _ = live
            .ingest_host_input(HostInputSignal::KeyPress {
                is_escape: true,
                timestamp_ms: 10_000,
                is_synthetic: false,
            })
            .await
            .unwrap();
        let stop_reaction = live
            .ingest_host_input(HostInputSignal::KeyPress {
                is_escape: true,
                timestamp_ms: 10_250,
                is_synthetic: false,
            })
            .await
            .unwrap();
        assert!(matches!(stop_reaction, FloorReaction::HardStopped { .. }));
        assert_eq!(
            live.snapshot().await.unwrap().phase,
            BotLiveCoPilotPhase::Stopped
        );

        // Synthetic confirmation resolution is always rejected.
        assert!(
            live.resolve_confirm(
                "confirm_fake",
                true,
                BotLiveConfirmSource::PhysicalClick,
                true
            )
            .await
            .is_err()
        );

        // Stopping archives bounded summary with created_item_ids and memory_journal_ids.
        let summary = live.stop_session("owner_closed").await.unwrap().unwrap();
        assert_eq!(summary.created_item_ids.len(), 1);
        assert_eq!(summary.memory_journal_ids.len(), 1);
        assert!(live.snapshot().await.is_none());

        // Drain at least one emitted event to verify broadcast channel worked.
        let mut saw_ended = false;
        while let Ok(ev) = events.try_recv() {
            if matches!(ev.kind, BotLiveCoPilotEventKind::SessionEnded { .. }) {
                saw_ended = true;
            }
        }
        assert!(saw_ended);
        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn simulated_input_monitor_yields_on_human_move_ignores_synthetic_and_grounds_circle() {
        let (_dir, runtime) = test_runtime().await;
        let bot = create_test_bot(&runtime, "InputYieldBot").await;

        let mock_backend = MockLiveCortexBackend::new(Vec::new());
        let recorder = mock_backend.recorder();
        let (sim_monitor, sim_handle) = vibex_realtime::SimulatedInputMonitor::new();
        let live = runtime.bot_live();
        let mut events = live.subscribe_events();

        let started = live
            .start_session_with_parts(
                StartBotLiveCoPilotRequest {
                    bot_id: bot.id.clone(),
                    mode: Some(BotLiveCoPilotMode::CoOp),
                    capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                    backend: None,
                    idle_timeout_secs: None,
                    speak_replies: None,
                    pointer_copilot_enabled: None,
                    force_handover: false,
                },
                Box::new(mock_backend),
                Box::new(NullAudioBackend::default()),
                Box::new(sim_monitor),
            )
            .await
            .unwrap();
        assert_eq!(started.phase, BotLiveCoPilotPhase::Listening);

        // Place session into foreground Acting and record a synthetic pointer at (300, 300).
        {
            let lease = live.active.lock().await;
            let active = lease.as_ref().unwrap();
            let mut st = active.state.lock().await;
            st.floor.begin_action(true, Some((300.0, 300.0))).unwrap();
            st.synthetic
                .record_pointer_action(Some((300.0, 300.0)), 5_000);
        }
        assert_eq!(
            live.snapshot().await.unwrap().phase,
            BotLiveCoPilotPhase::Acting
        );

        // Synthetic pointer move near (300, 300) within 120 ms must NOT yield floor.
        assert!(sim_handle.send_signal(HostInputSignal::PointerMove {
            point: (302.0, 301.0),
            timestamp_ms: 5_040,
            is_synthetic: false,
        }));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            live.snapshot().await.unwrap().phase,
            BotLiveCoPilotPhase::Acting
        );

        // Human physical move > 12 px away yields Acting -> Watching immediately.
        assert!(sim_handle.send_signal(HostInputSignal::PointerMove {
            point: (420.0, 420.0),
            timestamp_ms: 5_060,
            is_synthetic: false,
        }));
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if live.snapshot().await.unwrap().phase == BotLiveCoPilotPhase::Watching {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();

        // Alt+drag circle finished through InputMonitor updates pointer anchor & notifies Cortex.
        assert!(sim_handle.send_circle_finished(
            ComputerRect {
                x: 120.0,
                y: 80.0,
                width: 140.0,
                height: 60.0,
            },
            5_100,
        ));
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if recorder
                    .lock()
                    .unwrap()
                    .received_texts
                    .iter()
                    .any(|t| t.contains("circle_region"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();

        let snap = live.snapshot().await.unwrap();
        let ptr = snap.latest_pointer.expect("pointer anchor grounded");
        assert_eq!(ptr.gesture, BotLivePointerGesture::CircleRegion);
        assert!(ptr.bounds.is_some());

        let mut saw_anchor_event = false;
        while let Ok(ev) = events.try_recv() {
            if matches!(
                ev.kind,
                BotLiveCoPilotEventKind::PointerAnchorUpdated { .. }
            ) {
                saw_anchor_event = true;
            }
        }
        assert!(saw_anchor_event);

        let _ = live.stop_session("test_done").await;
        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn bot_default_backend_resolves_without_extra_provider_and_validates_loopback_stt() {
        let (_tmp, runtime) = test_runtime().await;
        let bot = create_test_bot(&runtime, "Milu").await;
        let live = runtime.bot_live();

        // Zero-config BotDefault with STT Off resolves cleanly.
        assert!(
            live.resolve_backend(
                &bot.id,
                &super::BotLiveBackendSelection::BotDefault {
                    stt: super::BotLiveSttConfig::Off,
                },
            )
            .is_ok()
        );

        // LocalLoopback STT validates loopback host strictly.
        assert!(
            live.resolve_backend(
                &bot.id,
                &super::BotLiveBackendSelection::BotDefault {
                    stt: super::BotLiveSttConfig::LocalLoopback {
                        base_url: "http://127.0.0.1:8178/v1".to_string(),
                        language: Some("zh".to_string()),
                    },
                },
            )
            .is_ok()
        );
        assert!(
            live.resolve_backend(
                &bot.id,
                &super::BotLiveBackendSelection::BotDefault {
                    stt: super::BotLiveSttConfig::LocalLoopback {
                        base_url: "https://evil.example.com".to_string(),
                        language: None,
                    },
                },
            )
            .is_err()
        );

        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn deferred_stt_download_waits_for_install_before_starting_mic_capture() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::{broadcast, mpsc};
        use vibex_realtime::{AudioBackend, PlaybackKey, RealtimeResult, VoiceDeviceState};
        use vibex_speech::{
            DEFAULT_MODEL_ID, SpeechDownloadProgress, SpeechEvent, SpeechModelStatusRow,
            SpeechStatusSnapshot, find_speech_model,
        };

        struct DeferredTestAudio {
            capture_started: Arc<AtomicBool>,
        }

        #[async_trait::async_trait]
        impl AudioBackend for DeferredTestAudio {
            async fn start_capture_16k(&mut self) -> RealtimeResult<mpsc::Receiver<Vec<i16>>> {
                self.capture_started.store(true, Ordering::SeqCst);
                let (tx, rx) = mpsc::channel(8);
                let _ = tx.send(vec![1_200i16; 320]).await;
                Ok(rx)
            }

            async fn play_24k(&mut self, _key: PlaybackKey, _pcm: Vec<i16>) -> RealtimeResult<()> {
                Ok(())
            }

            async fn flush_playback(&mut self) -> RealtimeResult<()> {
                Ok(())
            }

            fn device_state(&self) -> VoiceDeviceState {
                VoiceDeviceState::Healthy
            }
        }

        let (_tmp, runtime) = test_runtime().await;
        let bot = create_test_bot(&runtime, "Capsule").await;
        let live = runtime.bot_live();
        let mut live_events = live.subscribe_events();

        let backend = MockLiveCortexBackend::new(Vec::new());
        let recorder = backend.recorder();
        let capture_started = Arc::new(AtomicBool::new(false));
        let audio = DeferredTestAudio {
            capture_started: Arc::clone(&capture_started),
        };
        let (speech_tx, speech_rx) = broadcast::channel::<SpeechEvent>(16);

        let initial = live
            .start_session_with_frame_source_inner(
                StartBotLiveCoPilotRequest {
                    bot_id: bot.id.clone(),
                    mode: Some(BotLiveCoPilotMode::CoOp),
                    capture_scope: Some(BotLiveCaptureScope::ActiveWindow),
                    backend: None,
                    idle_timeout_secs: Some(60),
                    speak_replies: Some(false),
                    pointer_copilot_enabled: Some(false),
                    force_handover: false,
                },
                Box::new(backend),
                Box::new(audio),
                Box::new(super::NullInputMonitor),
                Arc::new(super::NullScreenFrameSource),
                Duration::from_secs(60),
                Some(DEFAULT_MODEL_ID.to_string()),
                false,
                Some(speech_rx),
            )
            .await
            .unwrap();

        assert!(initial.stt_model_downloading);
        assert!(!capture_started.load(Ordering::SeqCst));
        assert_eq!(recorder.lock().unwrap().received_audio_samples, 0);

        let entry = find_speech_model(DEFAULT_MODEL_ID).expect("default model exists");
        let _ = speech_tx.send(SpeechEvent::StatusChanged(Box::new(SpeechStatusSnapshot {
            runtime_installed: false,
            download: Some(SpeechDownloadProgress {
                model_id: DEFAULT_MODEL_ID.to_string(),
                stage: "model".to_string(),
                downloaded_bytes: 42,
                total_bytes: 100,
            }),
            models: vec![SpeechModelStatusRow {
                entry: entry.clone(),
                installed: false,
                linked_source: None,
                loaded: false,
                downloading: true,
            }],
            ..Default::default()
        })));

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if live.snapshot().await.unwrap().stt_download_percent == Some(42) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!capture_started.load(Ordering::SeqCst));

        // Complete installation: recording should start automatically and forward audio.
        let _ = speech_tx.send(SpeechEvent::StatusChanged(Box::new(SpeechStatusSnapshot {
            runtime_installed: true,
            download: None,
            models: vec![SpeechModelStatusRow {
                entry,
                installed: true,
                linked_source: None,
                loaded: false,
                downloading: false,
            }],
            ..Default::default()
        })));

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let snap = live.snapshot().await.unwrap();
                if !snap.stt_model_downloading
                    && capture_started.load(Ordering::SeqCst)
                    && recorder.lock().unwrap().received_audio_samples > 0
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let mut saw_progress = false;
        let mut saw_ready = false;
        while let Ok(ev) = live_events.try_recv() {
            if let BotLiveCoPilotEventKind::SttModelDownloadStateChanged {
                downloading,
                percent,
                error,
            } = ev.kind
            {
                if downloading && percent == Some(42) && error.is_none() {
                    saw_progress = true;
                }
                if !downloading && percent.is_none() && error.is_none() {
                    saw_ready = true;
                }
            }
        }
        assert!(saw_progress, "expected downloading progress event");
        assert!(saw_ready, "expected download-complete transition event");

        let _ = live.stop_session("test_done").await;
        let _ = runtime.shutdown().await;
    }

    #[test]
    fn live_tool_argument_helpers_accept_canonical_and_alias_keys() {
        assert_eq!(
            super::arg_app_id(&json!({ "app_id": "google-chrome" })).as_deref(),
            Some("google-chrome")
        );
        assert_eq!(
            super::arg_app_id(&json!({ "app": "Google Chrome" })).as_deref(),
            Some("Google Chrome")
        );
        assert_eq!(super::arg_app_id(&json!({ "app": "   " })), None);

        assert_eq!(
            super::arg_window_id(&json!({ "window_id": "win-1" })).as_deref(),
            Some("win-1")
        );
        assert_eq!(
            super::arg_window_id(&json!({ "windowId": "win-2" })).as_deref(),
            Some("win-2")
        );

        assert_eq!(
            super::arg_element_ref(&json!({ "element_ref": "c1-4" })).as_deref(),
            Some("c1-4")
        );
        assert_eq!(
            super::arg_element_ref(&json!({ "element": "c1-5" })).as_deref(),
            Some("c1-5")
        );
    }

    #[test]
    fn native_realtime_config_splits_gemini_api_key_header_and_strips_url_key() {
        // Gemini Live with profile secret: x-goog-api-key header, never Bearer, no key in URL.
        let gemini_url = super::http_to_ws_realtime_url(
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini_live",
            vibex_core::DEFAULT_GEMINI_LIVE_MODEL,
        );
        assert_eq!(
            gemini_url,
            "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
        );
        let gemini_cfg = super::build_native_realtime_config(
            "gemini_live",
            gemini_url,
            Some("AIza-profile-secret".to_string()),
        );
        assert!(gemini_cfg.bearer_token.is_none());
        assert_eq!(
            gemini_cfg.extra_headers,
            vec![(
                "x-goog-api-key".to_string(),
                "AIza-profile-secret".to_string()
            )]
        );
        assert!(!gemini_cfg.endpoint_url.contains("key="));

        // User-pasted Gemini URL carrying `?key=` has key promoted to header and stripped from URL.
        let pasted_cfg = super::build_native_realtime_config(
            "gemini_live",
            "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key=AIza-url-secret&alt=json".to_string(),
            None,
        );
        assert!(pasted_cfg.bearer_token.is_none());
        assert_eq!(
            pasted_cfg.endpoint_url,
            "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?alt=json"
        );
        assert_eq!(
            pasted_cfg.extra_headers,
            vec![("x-goog-api-key".to_string(), "AIza-url-secret".to_string())]
        );

        // OpenAI-compatible protocol keeps Bearer + OpenAI-Beta header.
        let openai_cfg = super::build_native_realtime_config(
            "openai_realtime_compat",
            "wss://api.openai.com/v1/realtime?model=gpt-realtime".to_string(),
            Some("sk-openai".to_string()),
        );
        assert_eq!(openai_cfg.bearer_token.as_deref(), Some("sk-openai"));
        assert_eq!(
            openai_cfg.extra_headers,
            vec![("OpenAI-Beta".to_string(), "realtime=v1".to_string())]
        );
    }
}
