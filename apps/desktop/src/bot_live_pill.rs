//! Frameless, always-on-top, non-focus-stealing GPUI floating window hosting
//! [`vibex_bot_ui::BotLivePillRoot`] for Vibex Bot Live Co-Pilot.
//!
//! All session mutations and event subscriptions flow strictly through
//! [`vibex_backend::BackendFacade::bot`]; this surface never touches runtime
//! internals directly.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
#[cfg(not(target_os = "windows"))]
use gpui::size;
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task,
    Window, WindowControlArea, div, px,
};
use gpui_component::ActiveTheme as _;
use vibex_backend::BackendFacade;
#[cfg(not(target_os = "windows"))]
use vibex_bot_ui::PILL_EXPANDED_HEIGHT_PX;
use vibex_bot_ui::{
    BotLivePillBridge, BotLivePillCommand, BotLivePillRoot, BotLivePillSnapshot,
    BotSpaceAppearance, BotSpaceLocale, BotSpaceThemePalette, PILL_COLLAPSED_HEIGHT_PX,
    PILL_COLLAPSED_WIDTH_PX, PILL_EXPANDED_WIDTH_PX, PILL_HOVER_HEIGHT_PX,
    PILL_MASCOT_DRAG_HEIGHT_PX, PILL_MASCOT_DRAG_WIDTH_PX, PILL_MASCOT_TOP_PAD_PX,
};
use vibex_core::{
    BotAvatar, BotId, BotLiveCoPilotEvent, BotLiveCoPilotEventKind, BotLiveCoPilotPhase,
    BotLiveCoPilotSnapshot, BotLiveConfirmSource, BotLiveTranscriptRole, VibexSessionId,
};

use crate::nsh_host::{NshHostEnv, mount_nsh_view};

const DOUBLE_ESC_WINDOW_MS: u128 = 1_000;
/// Grace period (ms) after the cursor leaves the floating Bot mascot or action
/// bar before folding Stage 2 back to the compact mascot + status nameplate.
const HOVER_COLLAPSE_GRACE_MS: u64 = 240;

/// Events emitted by [`BotLivePillSurface`] back to [`crate::app::VibexWorkbench`].
#[derive(Debug, Clone)]
pub enum BotLivePillSurfaceEvent {
    SnapshotUpdated(Option<Box<BotLiveCoPilotSnapshot>>),
    OpenWorkerSession(VibexSessionId),
    Closed,
}

/// GPUI floating window view hosting the embedded NSH [`BotLivePillRoot`].
pub struct BotLivePillSurface {
    backend: BackendFacade,
    tokio: tokio::runtime::Handle,
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    nsh_env: NshHostEnv,
    bridge: Arc<BotLivePillBridge>,
    snapshot: BotLivePillSnapshot,
    focus_handle: FocusHandle,
    last_escape_at: Option<Instant>,
    mascot_hovered: bool,
    content_hovered: bool,
    #[cfg(target_os = "windows")]
    applied_region_key: Option<(u8, u32)>,
    hover_leave_task: Option<Task<()>>,
    _command_task: Task<()>,
    _event_task: Task<()>,
    action_task: Option<Task<()>>,
}

impl EventEmitter<BotLivePillSurfaceEvent> for BotLivePillSurface {}

impl Focusable for BotLivePillSurface {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BotLivePillSurface {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        backend: BackendFacade,
        tokio: tokio::runtime::Handle,
        bot_id: BotId,
        bot_name: String,
        avatar: BotAvatar,
        initial_live: Option<BotLiveCoPilotSnapshot>,
        initial_error: Option<String>,
        theme_palette: BotSpaceThemePalette,
        appearance: BotSpaceAppearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::bot_live_overlay::configure_frameless_transparent_window(window);
        crate::bot_live_overlay::exclude_window_from_capture(window);
        let initial_snapshot = BotLivePillSnapshot {
            locale: BotSpaceLocale::from_shared(crate::locale::shared_locale()),
            dark_mode: cx.theme().is_dark(),
            theme_palette: Some(theme_palette),
            appearance: appearance.clone(),
            bot_id,
            bot_name,
            avatar,
            live: initial_live,
            transcript: Vec::new(),
            hovered: false,
            expanded: initial_error.is_some(),
            status_error: initial_error,
            pointer_gaze: None,
        };

        let (bridge, mut command_rx) = BotLivePillBridge::new(initial_snapshot.clone());
        let (nsh_view, nsh_env) = mount_nsh_view::<BotLivePillRoot, BotLivePillBridge, Self>(
            "vibex-bot-live-pill",
            Arc::clone(&bridge),
            appearance.reduced_motion,
            true,
            window,
            cx,
        );

        let command_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(cmd) = command_rx.next().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.handle_pill_command(cmd, window, cx);
                });
            }
        });

        let event_backend = backend.clone();
        let event_tokio = tokio.clone();
        let event_task = cx.spawn(async move |this, cx| {
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<BotLiveCoPilotEvent>();
            let pump_handle = event_tokio.spawn(async move {
                let Ok(mut sub) = event_backend.bot().subscribe_bot_live_events() else {
                    return;
                };
                while let Ok(Some(ev)) = sub.next().await {
                    if tx.unbounded_send(ev).is_err() {
                        break;
                    }
                }
            });

            while let Some(ev) = rx.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.apply_live_event(ev, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
            pump_handle.abort();
        });

        let mut surface = Self {
            backend,
            tokio,
            nsh_view,
            nsh_env,
            bridge,
            snapshot: initial_snapshot,
            focus_handle: cx.focus_handle(),
            last_escape_at: None,
            mascot_hovered: false,
            content_hovered: false,
            #[cfg(target_os = "windows")]
            applied_region_key: None,
            hover_leave_task: None,
            _command_task: command_task,
            _event_task: event_task,
            action_task: None,
        };
        surface.sync_window_size(window);
        surface
    }

    /// Updates the live session snapshot or inline error from the owning workbench
    /// (for example once the initial `start_bot_live_copilot` request settles).
    pub fn apply_external_start_result(
        &mut self,
        result: Result<BotLiveCoPilotSnapshot, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(live) => {
                self.snapshot.status_error = None;
                self.snapshot.live = Some(live.clone());
                cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                    live,
                ))));
            }
            Err(err) => {
                self.snapshot.status_error = Some(err);
                self.set_expanded(true, window, cx);
                return;
            }
        }
        self.push_snapshot(cx);
    }

    fn push_snapshot(&mut self, cx: &mut Context<Self>) {
        self.snapshot.dark_mode = cx.theme().is_dark();
        self.snapshot.locale = BotSpaceLocale::from_shared(crate::locale::shared_locale());
        self.bridge.push_snapshot(self.snapshot.clone());
        cx.notify();
    }

    fn sync_window_size(&mut self, window: &mut Window) {
        #[cfg(target_os = "windows")]
        {
            // Keep the HWND fixed at `PILL_EXPANDED_WIDTH_PX × PILL_EXPANDED_HEIGHT_PX`
            // on Windows and update only its hit-test/clip region via `SetWindowRgn`.
            // This avoids `WM_SIZE` / `IDXGISwapChain1::ResizeBuffers`, eliminating
            // the 1-frame flash when toggling Hover or More while keeping the
            // surrounding transparent wings click-through to desktop apps.
            let stage: u8 = if self.snapshot.expanded {
                2
            } else if self.snapshot.hovered {
                1
            } else {
                0
            };
            let key = (stage, window.scale_factor().to_bits());
            if self.applied_region_key == Some(key) {
                return;
            }
            self.applied_region_key = Some(key);

            let region = match stage {
                0 => {
                    let left = (PILL_EXPANDED_WIDTH_PX - PILL_COLLAPSED_WIDTH_PX) * 0.5;
                    Some((left, 0.0, PILL_COLLAPSED_WIDTH_PX, PILL_COLLAPSED_HEIGHT_PX))
                }
                1 => {
                    // Add 6 px extra horizontal shadow room on each side of the hover bar.
                    let bar_w = PILL_COLLAPSED_WIDTH_PX + 12.0;
                    let left = (PILL_EXPANDED_WIDTH_PX - bar_w) * 0.5;
                    Some((left, 0.0, bar_w, PILL_HOVER_HEIGHT_PX))
                }
                _ => None,
            };
            crate::bot_live_overlay::set_floating_window_active_region(window, region);
        }

        #[cfg(not(target_os = "windows"))]
        {
            let (target_w, target_h) = if self.snapshot.expanded {
                (PILL_EXPANDED_WIDTH_PX, PILL_EXPANDED_HEIGHT_PX)
            } else if self.snapshot.hovered {
                (PILL_COLLAPSED_WIDTH_PX, PILL_HOVER_HEIGHT_PX)
            } else {
                (PILL_COLLAPSED_WIDTH_PX, PILL_COLLAPSED_HEIGHT_PX)
            };
            window.resize(size(px(target_w), px(target_h)));
        }
    }

    fn set_expanded(&mut self, expanded: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.snapshot.expanded = expanded;
        if expanded {
            self.hover_leave_task = None;
            self.snapshot.hovered = true;
        } else if !self.mascot_hovered && !self.content_hovered {
            self.snapshot.hovered = false;
        }
        self.sync_window_size(window);
        self.push_snapshot(cx);
    }

    fn reconcile_hover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mascot_hovered || self.content_hovered {
            self.hover_leave_task = None;
            if !self.snapshot.hovered {
                self.snapshot.hovered = true;
                self.sync_window_size(window);
                self.push_snapshot(cx);
            }
            return;
        }

        if self.snapshot.expanded || !self.snapshot.hovered {
            self.hover_leave_task = None;
            return;
        }

        self.hover_leave_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(HOVER_COLLAPSE_GRACE_MS))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.hover_leave_task = None;
                if !this.mascot_hovered
                    && !this.content_hovered
                    && !this.snapshot.expanded
                    && this.snapshot.hovered
                {
                    this.snapshot.hovered = false;
                    this.sync_window_size(window);
                    this.push_snapshot(cx);
                }
            });
        }));
    }

    fn handle_mascot_hover(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
        self.mascot_hovered = *hovered;
        self.reconcile_hover(window, cx);
    }

    fn toggle_hover_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hover_leave_task = None;
        if self.snapshot.expanded {
            self.set_expanded(false, window, cx);
            return;
        }
        self.snapshot.hovered = !self.snapshot.hovered;
        self.sync_window_size(window);
        self.push_snapshot(cx);
    }

    fn apply_live_event(&mut self, event: BotLiveCoPilotEvent, cx: &mut Context<Self>) {
        if event.bot_id != self.snapshot.bot_id {
            return;
        }
        match event.kind {
            BotLiveCoPilotEventKind::PhaseChanged {
                phase,
                expression_hint,
                scene_generation,
            } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.phase = phase;
                    live.expression_hint = expression_hint;
                    live.scene_generation = scene_generation;
                    if matches!(
                        phase,
                        BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
                    ) {
                        live.speaking = false;
                    }
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::TranscriptDelta {
                role,
                text,
                is_final,
            } => {
                self.snapshot.push_transcript(role, text, is_final);
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    if matches!(role, BotLiveTranscriptRole::Bot) {
                        live.speaking = !is_final;
                    }
                }
            }
            BotLiveCoPilotEventKind::PointerAnchorUpdated { context } => {
                let gaze =
                    vibex_bot_ui::live_pill::pointer_to_gaze(context.point, (1920.0, 1080.0));
                self.snapshot.pointer_gaze = Some((gaze.x, gaze.y));
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.latest_pointer = Some(context);
                }
            }
            BotLiveCoPilotEventKind::CircleModifierChanged { .. }
            | BotLiveCoPilotEventKind::CircleDragPreview { .. } => {}
            BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.overlay_shapes = shapes;
                }
            }
            BotLiveCoPilotEventKind::ConfirmRequested { request } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.pending_confirm = Some(request);
                    live.phase = BotLiveCoPilotPhase::AwaitingConfirm;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::ConfirmResolved { .. } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.pending_confirm = None;
                }
            }
            BotLiveCoPilotEventKind::WorkerStatusLinked {
                worker_session_id,
                summary,
            } => {
                if let Some(live) = self.snapshot.live.as_mut()
                    && !live.linked_worker_sessions.contains(&worker_session_id)
                {
                    live.linked_worker_sessions.push(worker_session_id);
                }
                self.snapshot
                    .push_transcript(BotLiveTranscriptRole::System, summary, true);
            }
            BotLiveCoPilotEventKind::CapabilitiesDegraded {
                reason,
                capabilities,
            } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.capabilities = capabilities;
                }
                self.snapshot
                    .push_transcript(BotLiveTranscriptRole::System, reason, true);
            }
            BotLiveCoPilotEventKind::CaptureScopeChanged { capture_scope } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.capture_scope = capture_scope;
                }
            }
            BotLiveCoPilotEventKind::DemoRecordingUpdated { recording } => {
                if let Some(live) = self.snapshot.live.as_mut() {
                    live.seq = event.seq;
                    live.demo_recording = recording;
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live.clone(),
                    ))));
                }
            }
            BotLiveCoPilotEventKind::SessionEnded { .. } => {
                self.snapshot.live = None;
                cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(None));
                cx.emit(BotLivePillSurfaceEvent::Closed);
            }
        }
        self.push_snapshot(cx);
    }

    fn handle_pill_command(
        &mut self,
        cmd: BotLivePillCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            BotLivePillCommand::SetExpanded(expanded) => {
                self.set_expanded(expanded, window, cx);
            }
            BotLivePillCommand::SetHovered(hovered) => {
                self.content_hovered = hovered;
                self.reconcile_hover(window, cx);
            }
            BotLivePillCommand::ToggleHoverBar => {
                self.toggle_hover_bar(window, cx);
            }
            BotLivePillCommand::CloseWindow => {
                cx.emit(BotLivePillSurfaceEvent::Closed);
            }
            BotLivePillCommand::OpenWorkerSession(sid) => {
                cx.emit(BotLivePillSurfaceEvent::OpenWorkerSession(sid));
            }
            BotLivePillCommand::ToggleMute(muted) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().set_bot_live_muted(muted).await }),
                );
            }
            BotLivePillCommand::SetMode(mode) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().set_bot_live_mode(mode).await }),
                );
            }
            BotLivePillCommand::SetCaptureScope(scope) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(
                        async move { backend.bot().set_bot_live_capture_scope(scope).await },
                    ),
                );
            }
            BotLivePillCommand::ReplayDemo => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().replay_bot_live_demo().await }),
                );
            }
            BotLivePillCommand::SaveDemoToMemory => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().save_bot_live_demo(None).await }),
                );
            }
            BotLivePillCommand::ClearDemo => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().clear_bot_live_demo().await }),
                );
            }
            BotLivePillCommand::Pause => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().pause_bot_live_copilot().await }),
                );
            }
            BotLivePillCommand::Resume => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move { backend.bot().resume_bot_live_copilot().await }),
                );
            }
            BotLivePillCommand::HardStop => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                self.run_snapshot_command(
                    cx,
                    tokio.spawn(async move {
                        backend
                            .bot()
                            .hard_stop_bot_live_copilot(Some("pill_hard_stop".to_string()))
                            .await
                    }),
                );
            }
            BotLivePillCommand::EndCoPilot => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                let join = tokio.spawn(async move {
                    backend
                        .bot()
                        .stop_bot_live_copilot(Some("owner_closed".to_string()))
                        .await
                });
                self.action_task = Some(cx.spawn(async move |this, cx| {
                    let _ = join.await;
                    let _ = this.update(cx, |this, cx| {
                        this.snapshot.live = None;
                        cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(None));
                        cx.emit(BotLivePillSurfaceEvent::Closed);
                    });
                }));
            }
            BotLivePillCommand::SendText(text) => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                let join = tokio.spawn(async move { backend.bot().send_bot_live_text(text).await });
                self.action_task = Some(cx.spawn(async move |this, cx| {
                    if let Ok(Err(err)) = join.await {
                        let _ = this.update(cx, |this, cx| {
                            this.snapshot.status_error = Some(err.message);
                            this.push_snapshot(cx);
                        });
                    }
                }));
            }
            BotLivePillCommand::ResolveConfirm {
                request_id,
                approved,
            } => {
                let backend = self.backend.clone();
                let tokio = self.tokio.clone();
                let join = tokio.spawn(async move {
                    backend
                        .bot()
                        .resolve_bot_live_confirm(
                            request_id,
                            approved,
                            BotLiveConfirmSource::PhysicalClick,
                        )
                        .await
                });
                self.action_task = Some(cx.spawn(async move |this, cx| {
                    if let Ok(Err(err)) = join.await {
                        let _ = this.update(cx, |this, cx| {
                            this.snapshot.status_error = Some(err.message);
                            this.push_snapshot(cx);
                        });
                    }
                }));
            }
        }
    }

    fn run_snapshot_command(
        &mut self,
        cx: &mut Context<Self>,
        join: tokio::task::JoinHandle<vibex_backend::BackendResult<BotLiveCoPilotSnapshot>>,
    ) {
        self.action_task = Some(cx.spawn(async move |this, cx| match join.await {
            Ok(Ok(live)) => {
                let _ = this.update(cx, |this, cx| {
                    this.snapshot.status_error = None;
                    this.snapshot.live = Some(live.clone());
                    cx.emit(BotLivePillSurfaceEvent::SnapshotUpdated(Some(Box::new(
                        live,
                    ))));
                    this.push_snapshot(cx);
                });
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.snapshot.status_error = Some(err.message);
                    this.push_snapshot(cx);
                });
            }
            Err(_) => {}
        }));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key.eq_ignore_ascii_case("escape") {
            let now = Instant::now();
            if let Some(prev) = self.last_escape_at
                && now.duration_since(prev).as_millis() <= DOUBLE_ESC_WINDOW_MS
            {
                self.last_escape_at = None;
                self.handle_pill_command(BotLivePillCommand::HardStop, window, cx);
                return;
            }
            self.last_escape_at = Some(now);
            if self.snapshot.expanded {
                self.set_expanded(false, window, cx);
            } else if self.snapshot.hovered {
                self.hover_leave_task = None;
                self.snapshot.hovered = false;
                self.sync_window_size(window);
                self.push_snapshot(cx);
            }
            return;
        }
        let primary_mod = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
        if primary_mod && event.keystroke.modifiers.shift {
            if event.keystroke.key.eq_ignore_ascii_case("m")
                && let Some(live) = self.snapshot.live.as_ref()
            {
                let next_muted = !live.muted;
                self.handle_pill_command(BotLivePillCommand::ToggleMute(next_muted), window, cx);
            } else if event.keystroke.key.eq_ignore_ascii_case("l") {
                self.handle_pill_command(BotLivePillCommand::EndCoPilot, window, cx);
            }
        }
    }
}

impl Render for BotLivePillSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "windows")]
        self.sync_window_size(window);

        let reduced_motion = crate::motion::reduced_motion(cx);
        if self.nsh_env.sync(&self.nsh_view, reduced_motion, cx) {
            self.snapshot.appearance.reduced_motion = reduced_motion;
            self.push_snapshot(cx);
        }

        let viewport_w: f32 = window.viewport_size().width.into();
        #[cfg(target_os = "windows")]
        let fallback_w = PILL_EXPANDED_WIDTH_PX;
        #[cfg(not(target_os = "windows"))]
        let fallback_w = if self.snapshot.expanded {
            PILL_EXPANDED_WIDTH_PX
        } else {
            PILL_COLLAPSED_WIDTH_PX
        };
        let effective_w = if viewport_w > 1.0 {
            viewport_w
        } else {
            fallback_w
        };
        let drag_left = ((effective_w - PILL_MASCOT_DRAG_WIDTH_PX) * 0.5).max(0.0);

        div()
            .id("bot-live-pill-window")
            .relative()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(self.nsh_view.clone())
            .child(
                // Restrict `WindowControlArea::Drag` to the centered 3D Bot mascot
                // so grabbing the Bot drags the floating companion smoothly while
                // hover reveals the quick-action bar and clicks below stay unobstructed.
                div()
                    .id("bot-live-pill-drag-handle")
                    .absolute()
                    .top(px(PILL_MASCOT_TOP_PAD_PX))
                    .left(px(drag_left))
                    .w(px(PILL_MASCOT_DRAG_WIDTH_PX))
                    .h(px(PILL_MASCOT_DRAG_HEIGHT_PX))
                    .on_hover(cx.listener(Self::handle_mascot_hover))
                    .window_control_area(WindowControlArea::Drag),
            )
    }
}
