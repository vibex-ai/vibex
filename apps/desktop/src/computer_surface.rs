//! The computer-use and isolated virtual-desktop preview surface.
//!
//! Draws in two shells:
//!
//! * **Floating PiP (`ComputerPanelMode::Floating`)**: a minimalist, frameless
//!   rounded Picture-in-Picture window that shows only the live desktop screen
//!   edge-to-edge. Drag anywhere to move it, double-click to expand into the
//!   interactive full window, and hover to reveal a compact floating pill in
//!   the top-right corner with quick controls.
//! * **Interactive full window (`ComputerPanelMode::Window`)**: a clean desktop
//!   window with a slim toolbar and full direct mouse, scroll, and keyboard
//!   forwarding so the user can click, right-click, scroll, and type directly
//!   inside the Agent's virtual desktop (or host desktop). An optional activity
//!   ledger drawer stays collapsed by default so the screen owns the window.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, Render, RenderImage, ScrollEvent,
    SharedString, Subscription, Task, Window, WindowControlArea, canvas, div, img, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use image::Frame;
use vibex_core::{
    ComputerActionKind, ComputerActionRecord, ComputerAvailability, ComputerExecutionSource,
    ComputerFrame, ComputerOperationStatus, ComputerPlatform, ComputerSession, ComputerSessionId,
    ComputerSessionState, ComputerUnavailableReason, VibexSessionId, unix_timestamp_ms,
};
use vibex_desktop_model::ComputerPanelMode;
use vibex_desktop_runtime::ComputerRuntime;

use crate::locale;

const WHEEL_LINE_STEP: Pixels = px(100.0);

/// A frame after decoding, in the layout `RenderImage` wants.
struct DecodedComputerFrame {
    image: image::RgbaImage,
}

/// Frame geometry retained from the latest captured frame so pointer clicks in
/// the interactive stage map cleanly back onto desktop coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FrameMetrics {
    width: u32,
    height: u32,
    origin_x: f64,
    origin_y: f64,
    scale: f64,
}

impl FrameMetrics {
    fn from_frame(frame: &ComputerFrame) -> Self {
        Self {
            width: frame.width,
            height: frame.height,
            origin_x: frame.origin_x,
            origin_y: frame.origin_y,
            scale: if frame.scale > 0.0 { frame.scale } else { 1.0 },
        }
    }

    fn to_desktop(self, frame_x: f64, frame_y: f64) -> (f64, f64) {
        (
            self.origin_x + frame_x * self.scale,
            self.origin_y + frame_y * self.scale,
        )
    }
}

/// Events the panel raises for its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputerSurfaceEvent {
    /// The panel wants to be closed.
    Closed,
    /// The reader asked for a different shell. The owner reopens the panel in
    /// the requested mode, since the shell is a property of the window.
    ModeRequested(ComputerPanelMode),
}

/// What the panel is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfacePhase {
    Connecting,
    Live,
    Paused,
    Unavailable,
    Failed,
}

/// The computer-use and virtual-desktop preview surface.
pub struct ComputerSurface {
    runtime: Arc<ComputerRuntime>,
    /// The Tokio handle the runtime's service must be polled inside. GPUI's
    /// executor has no reactor, so every call goes through this.
    tokio: tokio::runtime::Handle,
    /// The shell this instance draws. The window owns the choice; the panel
    /// only renders it.
    mode: ComputerPanelMode,
    /// The Agent session this panel was opened for, when it was opened for one.
    agent_session_id: Option<VibexSessionId>,
    session_id: Option<ComputerSessionId>,
    watched_session_id: Option<ComputerSessionId>,
    session: Option<ComputerSession>,
    availability: Option<ComputerAvailability>,
    ledger: Vec<ComputerActionRecord>,
    phase: SurfacePhase,
    message: Option<String>,
    frame_image: Option<Arc<RenderImage>>,
    frame_metrics: Option<FrameMetrics>,
    /// Textures that must be released on the next paint: `Window::drop_image`
    /// needs a `&mut Window`, which only `render` has.
    pending_drop: Vec<Arc<RenderImage>>,
    focus_handle: FocusHandle,
    /// Whether the pointer is hovering over the floating PiP window.
    hovered: bool,
    /// Tracks a mouse-down drag initiation on frameless PiP windows.
    should_move: bool,
    /// Whether the collapsible activity ledger sidebar is expanded in full window mode.
    ledger_open: bool,
    /// Bounds of the interactive desktop stage recorded by a `canvas` prepaint.
    stage_bounds: Option<Bounds<Pixels>>,
    frame_task: Option<Task<()>>,
    heartbeat_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    refresh_inflight_task: Option<Task<()>>,
    /// Set when an explicit refresh was requested while another refresh was
    /// already running so it runs once on completion without overlapping.
    refresh_pending: bool,
    stopped_reason: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComputerSurfaceEvent> for ComputerSurface {}

impl Focusable for ComputerSurface {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ComputerSurface {
    /// Builds the panel in the full window shell and starts its subscriptions.
    pub fn new(
        runtime: Arc<ComputerRuntime>,
        tokio: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_in(runtime, tokio, ComputerPanelMode::Window, None, cx)
    }

    /// Builds the panel in the requested shell and starts its subscriptions.
    pub fn new_in(
        runtime: Arc<ComputerRuntime>,
        tokio: tokio::runtime::Handle,
        mode: ComputerPanelMode,
        agent_session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut surface = Self {
            runtime,
            tokio,
            mode,
            agent_session_id,
            session_id: None,
            watched_session_id: None,
            session: None,
            availability: None,
            ledger: Vec::new(),
            phase: SurfacePhase::Connecting,
            message: None,
            frame_image: None,
            frame_metrics: None,
            pending_drop: Vec::new(),
            focus_handle: cx.focus_handle(),
            hovered: false,
            should_move: false,
            ledger_open: false,
            stage_bounds: None,
            frame_task: None,
            heartbeat_task: None,
            refresh_task: None,
            refresh_inflight_task: None,
            refresh_pending: false,
            stopped_reason: None,
            _subscriptions: Vec::new(),
        };
        surface.start(cx);
        surface
    }

    /// The shell this instance draws.
    pub fn mode(&self) -> ComputerPanelMode {
        self.mode
    }

    /// Runs one short runtime future on the runtime's own Tokio executor.
    fn run<F: std::future::Future>(&self, future: F) -> F::Output {
        self.tokio.block_on(future)
    }

    fn is_virtual_desktop(&self) -> bool {
        self.availability
            .as_ref()
            .and_then(|availability| availability.engine.as_deref())
            .is_some_and(|engine| engine.contains(vibex_computer::VIRTUAL_DESKTOP_ENGINE_TAG))
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let alive = this.update(cx, |surface, cx| surface.refresh_if_idle(cx));
                if alive.is_err() {
                    return;
                }
            }
        }));
        self.heartbeat_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let alive = this.update(cx, |surface, _| {
                    surface.runtime.note_heartbeat();
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    /// Periodic poll entry point: skips a tick if a previous refresh is still
    /// running so background polling can never pile up overlapping probes.
    fn refresh_if_idle(&mut self, cx: &mut Context<Self>) {
        if self.refresh_inflight_task.is_some() {
            return;
        }
        self.start_refresh(cx);
    }

    /// Reloads availability, the session and the ledger off the UI thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh_inflight_task.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.start_refresh(cx);
    }

    fn start_refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_pending = false;
        let runtime = self.runtime.clone();
        let tokio = self.tokio.clone();
        let agent_session_id = self.agent_session_id.clone();
        let current_watched = self.watched_session_id.clone();
        let has_frame_task = self.frame_task.is_some();
        self.refresh_inflight_task = Some(cx.spawn(async move |this, cx| {
            let outcome = tokio
                .spawn(async move {
                    let availability = runtime.availability().await;
                    let agent_session = match agent_session_id {
                        Some(agent_id) => match runtime.session_for_agent(&agent_id).await {
                            Some(session_id) => Some(session_id),
                            None => runtime.latest_agent_session().await,
                        },
                        None => runtime.latest_agent_session().await,
                    };
                    let (session_id, frames) = match agent_session {
                        Some(session_id) => {
                            let frames = if !has_frame_task
                                || current_watched.as_ref() != Some(&session_id)
                            {
                                Some(runtime.subscribe_session_frames(&session_id).await)
                            } else {
                                None
                            };
                            (Some(session_id), frames)
                        }
                        None => {
                            let reusable = match current_watched.as_ref() {
                                Some(existing_id)
                                    if has_frame_task
                                        && runtime
                                            .service()
                                            .session_and_ledger(existing_id)
                                            .await
                                            .is_some() =>
                                {
                                    Some(existing_id.clone())
                                }
                                _ => None,
                            };
                            if let Some(existing_id) = reusable {
                                (Some(existing_id), None)
                            } else {
                                match runtime
                                    .subscribe_frames(None, computer_tier_for_panel())
                                    .await
                                {
                                    Some((id, rx)) => (Some(id), Some(rx)),
                                    None => (None, None),
                                }
                            }
                        }
                    };
                    let session_and_ledger = match &session_id {
                        Some(id) => runtime.service().session_and_ledger(id).await,
                        None => None,
                    };
                    (availability, session_id, frames, session_and_ledger)
                })
                .await;
            let _ = this.update(cx, |surface, cx| {
                surface.refresh_inflight_task = None;
                let should_refresh_again = surface.refresh_pending;
                surface.refresh_pending = false;
                if let Ok((availability, session_id, frames, session_and_ledger)) = outcome {
                    surface.session_id = session_id.clone();
                    if let Some((session, ledger)) = session_and_ledger {
                        surface.session = Some(session);
                        surface.ledger = ledger;
                    } else {
                        surface.session = None;
                        surface.ledger.clear();
                        if session_id.is_none() {
                            surface.watched_session_id = None;
                            surface.frame_task = None;
                        }
                    }
                    let paused_or_stopped = surface
                        .session
                        .as_ref()
                        .map(|session| !session.state.accepts_actions())
                        .unwrap_or(false);
                    surface.stopped_reason = surface
                        .session
                        .as_ref()
                        .and_then(|session| session.paused_reason.clone());
                    surface.availability = Some(availability.clone());
                    surface.phase = if !availability.is_usable() {
                        SurfacePhase::Unavailable
                    } else if surface.session.is_none() {
                        SurfacePhase::Failed
                    } else if paused_or_stopped {
                        SurfacePhase::Paused
                    } else if surface.frame_image.is_some() {
                        SurfacePhase::Live
                    } else {
                        SurfacePhase::Connecting
                    };
                    if let Some(frames) = frames {
                        surface.watched_session_id = session_id;
                        surface.watch_frames(frames, cx);
                    }
                    cx.notify();
                }
                if should_refresh_again {
                    surface.start_refresh(cx);
                }
            });
        }));
    }

    fn watch_frames(
        &mut self,
        mut frames: tokio::sync::watch::Receiver<Option<ComputerFrame>>,
        cx: &mut Context<Self>,
    ) {
        self.frame_task = Some(cx.spawn(async move |this, cx| {
            loop {
                if frames.changed().await.is_err() {
                    return;
                }
                let frame = frames.borrow_and_update().clone();
                let Some(frame) = frame else {
                    continue;
                };
                let alive = this.update(cx, |surface, cx| {
                    surface.accept_frame(frame);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    fn accept_frame(&mut self, frame: ComputerFrame) {
        let metrics = FrameMetrics::from_frame(&frame);
        let Ok(decoded) = decode_frame(&frame.bytes) else {
            return;
        };
        if let Some(previous) = self.frame_image.take() {
            self.pending_drop.push(previous);
        }
        self.frame_metrics = Some(metrics);
        self.frame_image = Some(Arc::new(RenderImage::new(vec![Frame::new(decoded.image)])));
        if self.phase == SurfacePhase::Connecting {
            self.phase = SurfacePhase::Live;
        }
    }

    /// The emergency stop. One press reaches the terminal state.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let reason = locale::text(
            "the user pressed stop in the computer panel",
            "用户在电脑操作面板按下了停止",
            "使用者在電腦操作面板按下了停止",
        );
        let stop = self.runtime.stop(reason);
        match self.run(stop) {
            Ok(()) => {
                self.stopped_reason = Some(
                    locale::text("Stopped by the user", "已被用户停止", "已被使用者停止")
                        .to_string(),
                );
                self.message = Some(
                    locale::text(
                        "Computer use is stopped. Queued input was dropped and held keys were \
                         released. Use Re-enable to let the Agent act again.",
                        "电脑操作已停止：排队中的输入已丢弃，按住的键已释放。使用“重新启用”让 Agent 再次操作。",
                        "電腦操作已停止：排隊中的輸入已丟棄，按住的鍵已釋放。使用「重新啟用」讓 Agent 再次操作。",
                    )
                    .to_string(),
                );
            }
            Err(error) => {
                self.message = Some(format!(
                    "{}{}",
                    locale::text("Stop failed: ", "停止失败：", "停止失敗："),
                    error.message
                ));
            }
        }
        self.refresh(cx);
    }

    /// Pauses Agent actions without reaching the terminal stop state.
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.session_id.clone() else {
            return;
        };
        let reason = locale::text(
            "the user paused computer use in the panel",
            "用户在电脑操作面板中暂停了操作",
            "使用者在電腦操作面板中暫停了操作",
        );
        let pause = self.runtime.pause(&session_id, reason);
        match self.run(pause) {
            Ok(()) => {
                self.message = Some(
                    locale::text(
                        "Paused. Agent desktop calls refuse until you resume.",
                        "已暂停。在你恢复之前，Agent 的桌面调用都会被拒绝。",
                        "已暫停。在你恢復之前，Agent 的桌面呼叫都會被拒絕。",
                    )
                    .to_string(),
                )
            }
            Err(error) => {
                self.message = Some(format!(
                    "{}{}",
                    locale::text("Pause failed: ", "暂停失败：", "暫停失敗："),
                    error.message
                ))
            }
        }
        self.refresh(cx);
    }

    /// Re-enables after a pause or a stop. Always a human action.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.session_id.clone() else {
            return;
        };
        let resume = self.runtime.resume(&session_id);
        match self.run(resume) {
            Ok(()) => self.message = None,
            Err(error) => {
                self.message = Some(format!(
                    "{}{}",
                    locale::text("Re-enable failed: ", "重新启用失败：", "重新啟用失敗："),
                    error.message
                ))
            }
        }
        self.refresh(cx);
    }

    /// Asks the owner to reopen the panel in the other shell.
    fn request_mode(&mut self, mode: ComputerPanelMode, cx: &mut Context<Self>) {
        cx.emit(ComputerSurfaceEvent::ModeRequested(mode));
    }

    fn close_surface(&mut self, cx: &mut Context<Self>) {
        cx.emit(ComputerSurfaceEvent::Closed);
    }

    fn can_interact(&self) -> bool {
        self.frame_metrics.is_some()
            && self
                .availability
                .as_ref()
                .map(|availability| availability.is_usable())
                .unwrap_or(false)
    }

    fn pointer_to_desktop(&self, position: Point<Pixels>) -> Option<(f64, f64)> {
        let bounds = self.stage_bounds?;
        let metrics = self.frame_metrics?;
        stage_point_to_desktop(bounds, metrics, position)
    }

    fn on_stage_mouse_down(
        &mut self,
        button: &'static str,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        if !self.can_interact() {
            return;
        }
        let Some((x, y)) = self.pointer_to_desktop(event.position) else {
            return;
        };
        let click_count = (event.click_count as u32).clamp(1, 3);
        let runtime = self.runtime.clone();
        let tokio = self.tokio.clone();
        let session_id = self.session_id.clone();
        cx.spawn(async move |_, _| {
            let _ = tokio
                .spawn(async move {
                    let _ = runtime
                        .user_click(session_id.as_ref(), x, y, button, click_count)
                        .await;
                })
                .await;
        })
        .detach();
    }

    fn on_stage_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_interact() {
            return;
        }
        let Some((x, y)) = self.pointer_to_desktop(event.position) else {
            return;
        };
        let delta = event.delta.pixel_delta(WHEEL_LINE_STEP);
        let delta_x = -f64::from(delta.x);
        let delta_y = -f64::from(delta.y);
        if delta_x.abs() < 0.5 && delta_y.abs() < 0.5 {
            return;
        }
        let runtime = self.runtime.clone();
        let tokio = self.tokio.clone();
        let session_id = self.session_id.clone();
        cx.spawn(async move |_, _| {
            let _ = tokio
                .spawn(async move {
                    let _ = runtime
                        .user_scroll(session_id.as_ref(), x, y, delta_x, delta_y)
                        .await;
                })
                .await;
        })
        .detach();
    }

    fn on_stage_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_handle.is_focused(window) || !self.can_interact() {
            return;
        }
        let runtime = self.runtime.clone();
        let tokio = self.tokio.clone();
        let session_id = self.session_id.clone();
        match map_keystroke(&event.keystroke) {
            MappedKeyInput::Text(text) => {
                cx.stop_propagation();
                cx.spawn(async move |_, _| {
                    let _ = tokio
                        .spawn(async move {
                            let _ = runtime.user_type_text(session_id.as_ref(), text).await;
                        })
                        .await;
                })
                .detach();
            }
            MappedKeyInput::Key { key, modifiers } => {
                cx.stop_propagation();
                cx.spawn(async move |_, _| {
                    let _ = tokio
                        .spawn(async move {
                            let _ = runtime
                                .user_press_key(session_id.as_ref(), key, modifiers)
                                .await;
                        })
                        .await;
                })
                .detach();
            }
            MappedKeyInput::Ignore => {}
        }
    }

    /// The named reason computer use cannot run here, in the reader's language.
    fn unavailable_line(&self) -> Option<String> {
        let availability = self.availability.as_ref()?;
        let reason = availability.unavailable_reason?;
        let mut line = unavailable_reason_label(reason).to_string();
        if let Some(detail) = &availability.detail {
            line.push_str(&format!(" — {detail}"));
        }
        Some(line)
    }

    fn session_state(&self) -> Option<ComputerSessionState> {
        self.session.as_ref().map(|session| session.state)
    }

    fn status_message(&self) -> String {
        self.message
            .clone()
            .or_else(|| self.unavailable_line())
            .or_else(|| match self.phase {
                SurfacePhase::Connecting => Some(
                    locale::text(
                        "Connecting to desktop",
                        "正在连接桌面画面",
                        "正在連線桌面畫面",
                    )
                    .to_string(),
                ),
                SurfacePhase::Paused => self.stopped_reason.clone().or_else(|| {
                    Some(
                        locale::text("Paused or stopped", "已暂停或已停止", "已暫停或已停止")
                            .to_string(),
                    )
                }),
                _ => None,
            })
            .unwrap_or_else(|| {
                locale::text("Desktop is live", "桌面已在实时显示", "桌面已在即時顯示").to_string()
            })
    }

    fn render_floating_pip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let image = self.frame_image.clone();
        let phase = self.phase;
        let show_controls = self.hovered || phase != SurfacePhase::Live;
        let state = self.session_state();
        let usable = self
            .availability
            .as_ref()
            .map(|availability| availability.is_usable())
            .unwrap_or(false);
        let agent_active = usable
            && self.session.as_ref().is_some_and(|session| {
                session.agent_session_id.is_some() && session.state == ComputerSessionState::Running
            });
        let can_resume = usable
            && matches!(
                state,
                Some(ComputerSessionState::PausedByUser)
                    | Some(ComputerSessionState::PausedOffline)
                    | Some(ComputerSessionState::StoppedByUser)
            );
        let message = self.status_message();

        div()
            .id("computer-surface-pip")
            .relative()
            .size_full()
            .rounded(px(14.0))
            .overflow_hidden()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border.opacity(0.65))
            .shadow_lg()
            .on_hover(cx.listener(|surface, hovered: &bool, _, cx| {
                if surface.hovered != *hovered {
                    surface.hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(
                // Full-bleed draggable content frame: drag anywhere to move
                // the floating window, double-click to expand into the
                // interactive full desktop window.
                div()
                    .id("computer-pip-stage")
                    .size_full()
                    .relative()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down_out(cx.listener(|surface, _, _, _| {
                        surface.should_move = false;
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|surface, event: &MouseDownEvent, _, cx| {
                            if event.click_count >= 2 {
                                surface.should_move = false;
                                surface.request_mode(ComputerPanelMode::Window, cx);
                            } else {
                                surface.should_move = true;
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|surface, _, _, _| {
                            surface.should_move = false;
                        }),
                    )
                    .on_mouse_move(cx.listener(|surface, _, window, _| {
                        if surface.should_move {
                            surface.should_move = false;
                            window.start_window_move();
                        }
                    }))
                    .when_some(image, |this, image| {
                        this.child(img(image).size_full().object_fit(ObjectFit::Contain))
                    })
                    .when(phase != SurfacePhase::Live, |this| {
                        this.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(cx.theme().background.opacity(0.72))
                                .p_4()
                                .child(
                                    div()
                                        .max_w(px(320.0))
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(SharedString::from(message)),
                                ),
                        )
                    }),
            )
            .when(show_controls, |this| {
                this.child(
                    div()
                        .id("computer-pip-controls")
                        .absolute()
                        .top_2()
                        .right_2()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .px_1()
                        .py_0p5()
                        .rounded_full()
                        .bg(cx.theme().background.opacity(0.88))
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.8))
                        .shadow_md()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .when(agent_active, |pill| {
                            pill.child(
                                Button::new("computer-pip-stop")
                                    .ghost()
                                    .xsmall()
                                    .rounded_full()
                                    .icon(
                                        Icon::new(IconName::CircleX).text_color(cx.theme().danger),
                                    )
                                    .tooltip(locale::text(
                                        "Stop computer use",
                                        "停止电脑操作",
                                        "停止電腦操作",
                                    ))
                                    .on_click(cx.listener(|surface, _, _, cx| surface.stop(cx))),
                            )
                        })
                        .when(can_resume, |pill| {
                            pill.child(
                                Button::new("computer-pip-resume")
                                    .ghost()
                                    .xsmall()
                                    .rounded_full()
                                    .icon(Icon::new(IconName::Play))
                                    .tooltip(locale::text("Re-enable", "重新启用", "重新啟用"))
                                    .on_click(cx.listener(|surface, _, _, cx| surface.resume(cx))),
                            )
                        })
                        .child(
                            Button::new("computer-pip-expand")
                                .ghost()
                                .xsmall()
                                .rounded_full()
                                .icon(Icon::new(IconName::Maximize))
                                .tooltip(locale::text(
                                    "Open interactive window",
                                    "打开完整交互窗口",
                                    "開啟完整互動視窗",
                                ))
                                .on_click(cx.listener(|surface, _, _, cx| {
                                    surface.request_mode(ComputerPanelMode::Window, cx);
                                })),
                        )
                        .child(
                            Button::new("computer-pip-close")
                                .ghost()
                                .xsmall()
                                .rounded_full()
                                .icon(Icon::new(IconName::Close))
                                .tooltip(locale::text("Close", "关闭", "關閉"))
                                .on_click(cx.listener(|surface, _, _, cx| {
                                    surface.close_surface(cx);
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_full_window(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.session_state();
        let usable = self
            .availability
            .as_ref()
            .map(|availability| availability.is_usable())
            .unwrap_or(false);
        let can_resume = usable
            && matches!(
                state,
                Some(ComputerSessionState::PausedByUser)
                    | Some(ComputerSessionState::PausedOffline)
                    | Some(ComputerSessionState::StoppedByUser)
            );
        let can_pause = usable && state == Some(ComputerSessionState::Running);
        let status_color = match self.phase {
            SurfacePhase::Live => cx.theme().success,
            SurfacePhase::Connecting => cx.theme().warning,
            SurfacePhase::Paused => cx.theme().muted_foreground,
            SurfacePhase::Unavailable | SurfacePhase::Failed => cx.theme().danger,
        };
        let title = if self.is_virtual_desktop() {
            locale::text("Vibex Virtual Desktop", "Vibex 虚拟桌面", "Vibex 虛擬桌面")
        } else {
            locale::text("Computer use", "电脑操作", "電腦操作")
        };
        let target_label = self
            .session
            .as_ref()
            .and_then(|session| session.target.as_ref())
            .map(|app| app.label());

        let image = self.frame_image.clone();
        let phase = self.phase;
        let message = self.status_message();
        let prepaint_entity = cx.entity().downgrade();

        div()
            .id("computer-surface")
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().background)
            .child(
                // Clean slim toolbar keeping the desktop canvas front and center.
                div()
                    .h(px(38.0))
                    .w_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().title_bar)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().size(px(7.0)).rounded_full().bg(status_color))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().foreground)
                                    .child(SharedString::from(title)),
                            )
                            .when_some(target_label, |this, target| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(SharedString::from(format!("· {target}"))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(can_pause, |bar| {
                                bar.child(
                                    Button::new("computer-pause")
                                        .ghost()
                                        .xsmall()
                                        .icon(Icon::new(IconName::Pause))
                                        .tooltip(locale::text("Pause", "暂停", "暫停"))
                                        .on_click(
                                            cx.listener(|surface, _, _, cx| surface.pause(cx)),
                                        ),
                                )
                            })
                            .when(can_resume, |bar| {
                                bar.child(
                                    Button::new("computer-resume")
                                        .secondary()
                                        .xsmall()
                                        .icon(Icon::new(IconName::Play))
                                        .label(locale::text("Re-enable", "重新启用", "重新啟用"))
                                        .on_click(
                                            cx.listener(|surface, _, _, cx| surface.resume(cx)),
                                        ),
                                )
                            })
                            .when(usable && !can_resume, |bar| {
                                bar.child(
                                    Button::new("computer-emergency-stop")
                                        .danger()
                                        .xsmall()
                                        .label(locale::text("Stop", "停止", "停止"))
                                        .tooltip(locale::text(
                                            "Stop computer use",
                                            "停止电脑操作",
                                            "停止電腦操作",
                                        ))
                                        .on_click(
                                            cx.listener(|surface, _, _, cx| surface.stop(cx)),
                                        ),
                                )
                            })
                            .child(
                                Button::new("computer-ledger-toggle")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::FileText))
                                    .tooltip(locale::text("Activity log", "操作记录", "操作記錄"))
                                    .on_click(cx.listener(|surface, _, _, cx| {
                                        surface.ledger_open = !surface.ledger_open;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("computer-panel-float")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Minimize))
                                    .tooltip(locale::text(
                                        "Switch to mini floating window",
                                        "切换为悬浮小窗",
                                        "切換為懸浮小窗",
                                    ))
                                    .on_click(cx.listener(|surface, _, _, cx| {
                                        surface.request_mode(ComputerPanelMode::Floating, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        // Interactive virtual desktop stage: clicks, right-clicks,
                        // wheel scrolling, and keyboard input forward directly
                        // into the virtual desktop.
                        div()
                            .id("computer-desktop-stage")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .bg(cx.theme().background)
                            .track_focus(&self.focus_handle)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|surface, event, window, cx| {
                                    surface.on_stage_mouse_down("left", event, window, cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|surface, event, window, cx| {
                                    surface.on_stage_mouse_down("right", event, window, cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(|surface, event, window, cx| {
                                    surface.on_stage_mouse_down("middle", event, window, cx);
                                }),
                            )
                            .on_scroll(cx.listener(Self::on_stage_scroll))
                            .on_key_down(cx.listener(Self::on_stage_key_down))
                            .child(
                                canvas(
                                    move |bounds, _window, cx| {
                                        let _ = prepaint_entity.update(cx, |surface, _| {
                                            surface.stage_bounds = Some(bounds);
                                        });
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .when_some(image, |this, image| {
                                this.child(img(image).size_full().object_fit(ObjectFit::Contain))
                            })
                            .when(phase != SurfacePhase::Live, |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(cx.theme().background.opacity(0.75))
                                        .p_4()
                                        .child(
                                            div()
                                                .max_w(px(520.0))
                                                .text_sm()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(SharedString::from(message)),
                                        ),
                                )
                            }),
                    )
                    .when(self.ledger_open, |this| this.child(self.render_ledger(cx))),
            )
            .into_any_element()
    }

    fn render_ledger(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = unix_timestamp_ms();
        let entries: Vec<AnyElement> = self
            .ledger
            .iter()
            .rev()
            .take(30)
            .map(|record| {
                let verified = record.status == ComputerOperationStatus::Verified;
                let colour = match record.status {
                    ComputerOperationStatus::Verified => cx.theme().success,
                    ComputerOperationStatus::Dispatched => cx.theme().warning,
                    ComputerOperationStatus::Failed => cx.theme().danger,
                    ComputerOperationStatus::Unknown => cx.theme().muted_foreground,
                };
                let source = match record.execution_source {
                    ComputerExecutionSource::Agent => locale::text("agent", "Agent", "Agent"),
                    ComputerExecutionSource::User => locale::text("you", "你", "你"),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_xs().text_color(colour).child(SharedString::from(
                                if verified {
                                    locale::text("verified", "已验证", "已驗證")
                                } else {
                                    locale::text("unverified", "未验证", "未驗證")
                                },
                            )))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(SharedString::from(format!(
                                        "{} · {} · {}",
                                        source,
                                        action_kind_label(record.kind),
                                        relative_time(record.at_ms, now)
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(SharedString::from(record.summary.clone())),
                    )
                    .into_any_element()
            })
            .collect();

        let platform = self
            .availability
            .as_ref()
            .map(|availability| availability.platform)
            .unwrap_or(ComputerPlatform::Unknown);
        let engine = self
            .availability
            .as_ref()
            .and_then(|availability| availability.engine.clone())
            .unwrap_or_else(|| locale::text("engine unknown", "引擎未知", "引擎未知").to_string());

        div()
            .id("computer-ledger-sidebar")
            .w(px(280.0))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .p_3()
            .gap_2()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().foreground)
                            .child(SharedString::from(locale::text(
                                "Activity log",
                                "操作记录",
                                "操作記錄",
                            ))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(SharedString::from(format!(
                                "{} · {engine}",
                                platform_label(platform)
                            ))),
                    ),
            )
            .when(entries.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(SharedString::from(locale::text(
                            "No desktop actions yet.",
                            "还没有桌面操作。",
                            "還沒有桌面操作。",
                        ))),
                )
            })
            .children(entries)
            .into_any_element()
    }
}

impl Render for ComputerSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Release the previous frame's texture. Without this the sprite atlas
        // grows without bound: `RenderImage::new` mints a new image id on every
        // frame and nothing else evicts it.
        for image in std::mem::take(&mut self.pending_drop) {
            let _ = window.drop_image(image);
        }
        if self.mode.is_floating() {
            self.render_floating_pip(cx)
        } else {
            self.render_full_window(cx)
        }
    }
}

/// Maps a pointer position in a stage rendered with `ObjectFit::Contain` onto
/// desktop coordinates, accounting for letterboxing and frame scale.
fn stage_point_to_desktop(
    stage: Bounds<Pixels>,
    metrics: FrameMetrics,
    position: Point<Pixels>,
) -> Option<(f64, f64)> {
    let fw = metrics.width as f64;
    let fh = metrics.height as f64;
    let sw = f64::from(stage.size.width);
    let sh = f64::from(stage.size.height);
    if fw <= 0.0 || fh <= 0.0 || sw <= 0.0 || sh <= 0.0 {
        return None;
    }
    let fit = (sw / fw).min(sh / fh);
    let rw = fw * fit;
    let rh = fh * fit;
    let pad_x = (sw - rw) * 0.5;
    let pad_y = (sh - rh) * 0.5;
    let lx = f64::from(position.x - stage.origin.x) - pad_x;
    let ly = f64::from(position.y - stage.origin.y) - pad_y;
    if lx < 0.0 || ly < 0.0 || lx > rw || ly > rh {
        return None;
    }
    let frame_x = (lx / rw) * fw;
    let frame_y = (ly / rh) * fh;
    Some(metrics.to_desktop(frame_x, frame_y))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MappedKeyInput {
    Text(String),
    Key { key: String, modifiers: Vec<String> },
    Ignore,
}

fn map_keystroke(keystroke: &gpui::Keystroke) -> MappedKeyInput {
    let mut modifiers = Vec::new();
    if keystroke.modifiers.control {
        modifiers.push("ctrl".to_string());
    }
    if keystroke.modifiers.alt {
        modifiers.push("alt".to_string());
    }
    if keystroke.modifiers.platform {
        modifiers.push("super".to_string());
    }
    if keystroke.modifiers.shift {
        modifiers.push("shift".to_string());
    }

    let has_command_modifier =
        keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform;
    let special = match keystroke.key.as_str() {
        "enter" => Some("Return"),
        "backspace" => Some("BackSpace"),
        "tab" => Some("Tab"),
        "escape" => Some("Escape"),
        "delete" => Some("Delete"),
        "up" => Some("Up"),
        "down" => Some("Down"),
        "left" => Some("Left"),
        "right" => Some("Right"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" => Some("Page_Up"),
        "pagedown" => Some("Page_Down"),
        "space" if has_command_modifier => Some("space"),
        k if k.starts_with('f') && k.len() <= 3 && k[1..].chars().all(|c| c.is_ascii_digit()) => {
            Some(k)
        }
        _ => None,
    };

    if let Some(key) = special {
        return MappedKeyInput::Key {
            key: key.to_string(),
            modifiers,
        };
    }

    if !has_command_modifier
        && let Some(text) = keystroke.key_char.as_deref()
        && !text.is_empty()
        && !text.chars().all(|ch| ch.is_control())
    {
        return MappedKeyInput::Text(text.to_string());
    }

    if !keystroke.key.is_empty() {
        return MappedKeyInput::Key {
            key: keystroke.key.clone(),
            modifiers,
        };
    }

    MappedKeyInput::Ignore
}

/// The panel is a human viewer, not an Agent, so it gets the visual tier: the
/// frames it shows come from the runtime's own capture, not from a tool result.
fn computer_tier_for_panel() -> vibex_core::ComputerToolTier {
    vibex_core::ComputerToolTier::Visual
}

/// The platform name in the reader's language.
fn platform_label(platform: ComputerPlatform) -> &'static str {
    match platform {
        ComputerPlatform::Macos => locale::text("macOS", "macOS", "macOS"),
        ComputerPlatform::Windows => locale::text("Windows", "Windows", "Windows"),
        ComputerPlatform::LinuxX11 => locale::text("Linux (X11)", "Linux（X11）", "Linux（X11）"),
        ComputerPlatform::LinuxWayland => {
            locale::text("Linux (Wayland)", "Linux（Wayland）", "Linux（Wayland）")
        }
        ComputerPlatform::Unknown => locale::text("unknown", "未知", "未知"),
    }
}

/// Why computer use cannot run, in the reader's language.
fn unavailable_reason_label(reason: ComputerUnavailableReason) -> &'static str {
    match reason {
        ComputerUnavailableReason::NoDesktopSession => locale::text(
            "this machine has no desktop session",
            "本机没有可操作的桌面会话",
            "本機沒有可操作的桌面工作階段",
        ),
        ComputerUnavailableReason::AccessibilityBridgeMissing => locale::text(
            "the accessibility bridge is not running",
            "无障碍总线没有运行",
            "無障礙匯流排沒有執行",
        ),
        ComputerUnavailableReason::PlatformUnsupported => locale::text(
            "this platform cannot be driven",
            "本平台不支持被操作",
            "本平台不支援被操作",
        ),
        ComputerUnavailableReason::EngineMissing => {
            locale::text("the engine did not start", "引擎没有启动", "引擎沒有啟動")
        }
        ComputerUnavailableReason::PermissionPending => locale::text(
            "the system permission is not granted yet",
            "系统权限尚未授予",
            "系統權限尚未授予",
        ),
        ComputerUnavailableReason::PermissionRestartRequired => locale::text(
            "the system permission needs a restart",
            "系统权限需要重启后生效",
            "系統權限需要重新啟動後生效",
        ),
        ComputerUnavailableReason::RunningAsRoot => locale::text(
            "the runtime is running as root",
            "runtime 以 root 身份运行",
            "runtime 以 root 身分執行",
        ),
        ComputerUnavailableReason::RemoteRuntimeUnsupported => locale::text(
            "the paired runtime is remote",
            "配对的 runtime 在远端",
            "配對的 runtime 在遠端",
        ),
        ComputerUnavailableReason::FeatureDisabled => locale::text(
            "computer use is switched off",
            "电脑操作已被关闭",
            "電腦操作已被關閉",
        ),
    }
}

/// A short label for one ledger entry's action kind.
fn action_kind_label(kind: ComputerActionKind) -> &'static str {
    match kind {
        ComputerActionKind::ListApps => locale::text("apps", "应用列表", "應用清單"),
        ComputerActionKind::LaunchApp => locale::text("launch", "启动", "啟動"),
        ComputerActionKind::KillApp => locale::text("quit", "退出", "結束"),
        ComputerActionKind::GetAppState => locale::text("observe", "读取界面", "讀取介面"),
        ComputerActionKind::Click => locale::text("click", "点击", "點擊"),
        ComputerActionKind::TypeText => locale::text("type", "输入", "輸入"),
        ComputerActionKind::SetValue => locale::text("set", "写入", "寫入"),
        ComputerActionKind::PressKey => locale::text("key", "按键", "按鍵"),
        ComputerActionKind::Scroll => locale::text("scroll", "滚动", "捲動"),
        ComputerActionKind::Screenshot => locale::text("screenshot", "截图", "截圖"),
        ComputerActionKind::Permissions => locale::text("permissions", "权限", "權限"),
        ComputerActionKind::Verify => locale::text("verify", "验证", "驗證"),
        ComputerActionKind::ClipboardRead => locale::text("clipboard read", "读剪贴板", "讀剪貼板"),
        ComputerActionKind::ClipboardWrite => {
            locale::text("clipboard write", "写剪贴板", "寫剪貼板")
        }
        ComputerActionKind::Stop => locale::text("stop", "停止", "停止"),
        ComputerActionKind::Pause => locale::text("pause", "暂停", "暫停"),
        ComputerActionKind::Resume => locale::text("resume", "恢复", "恢復"),
        ComputerActionKind::Unknown => locale::text("other", "其他", "其他"),
    }
}

/// A relative-time label, in the same shape the browser panel uses.
fn relative_time(at_ms: i64, now_ms: i64) -> String {
    let delta = now_ms.saturating_sub(at_ms);
    if delta < 1_000 {
        return locale::text("just now", "刚刚", "剛剛").to_string();
    }
    let seconds = delta / 1_000;
    if seconds < 60 {
        return format!("{seconds}{}", locale::text("s ago", " 秒前", " 秒前"));
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}{}", locale::text("m ago", " 分钟前", " 分鐘前"));
    }
    format!(
        "{}{}",
        minutes / 60,
        locale::text("h ago", " 小时前", " 小時前")
    )
}

/// Decodes an encoded desktop frame into the BGRA layout `RenderImage` wants.
fn decode_frame(bytes: &[u8]) -> Result<DecodedComputerFrame, String> {
    let decoded = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    let mut rgba = decoded.into_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(DecodedComputerFrame { image: rgba })
}

/// The scale a frame's pixels carry, exposed for the pointer math the panel
/// uses when forwarding user clicks to the desktop.
pub fn desktop_point_from_frame_point(frame: &ComputerFrame, x: f64, y: f64) -> (f64, f64) {
    frame.frame_point_to_desktop(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Point, Size, point, size};
    use vibex_core::ComputerSessionId;

    fn frame(scale: f64) -> ComputerFrame {
        ComputerFrame {
            session_id: ComputerSessionId::new(),
            sequence: 1,
            format: "image/jpeg".to_string(),
            bytes: vec![0xff, 0xd8, 0xff],
            width: 1280,
            height: 800,
            origin_x: 100.0,
            origin_y: 50.0,
            scale,
            at_ms: 0,
        }
    }

    #[test]
    fn frame_points_map_onto_desktop_points() {
        let frame = frame(2.0);
        assert_eq!(
            desktop_point_from_frame_point(&frame, 10.0, 10.0),
            (120.0, 70.0)
        );
    }

    #[test]
    fn stage_point_maps_through_letterboxed_contain_fit() {
        let metrics = FrameMetrics {
            width: 1280,
            height: 800,
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 1.0,
        };
        // Stage is 1000x500; contain fit renders 800x500 centered with 100px horizontal bars.
        let stage = Bounds::new(
            point(px(10.0), px(40.0)),
            Size::from(size(px(1000.0), px(500.0))),
        );
        // Clicking inside left letterbox returns None.
        assert_eq!(
            stage_point_to_desktop(stage, metrics, Point::new(px(50.0), px(200.0))),
            None
        );
        // Clicking exact center maps to (640, 400).
        let center = stage_point_to_desktop(stage, metrics, Point::new(px(510.0), px(290.0)))
            .expect("center maps");
        assert!((center.0 - 640.0).abs() < 0.01);
        assert!((center.1 - 400.0).abs() < 0.01);
    }

    #[test]
    fn relative_time_reads_in_human_units() {
        assert_eq!(relative_time(1_000, 1_500), "just now");
        assert_eq!(relative_time(0, 5_000), "5s ago");
        assert_eq!(relative_time(0, 120_000), "2m ago");
        assert_eq!(relative_time(0, 7_200_000), "2h ago");
    }

    #[test]
    fn every_action_kind_has_a_label() {
        let kinds = [
            ComputerActionKind::ListApps,
            ComputerActionKind::LaunchApp,
            ComputerActionKind::KillApp,
            ComputerActionKind::GetAppState,
            ComputerActionKind::Click,
            ComputerActionKind::TypeText,
            ComputerActionKind::SetValue,
            ComputerActionKind::PressKey,
            ComputerActionKind::Scroll,
            ComputerActionKind::Screenshot,
            ComputerActionKind::Permissions,
            ComputerActionKind::Verify,
            ComputerActionKind::ClipboardRead,
            ComputerActionKind::ClipboardWrite,
            ComputerActionKind::Stop,
            ComputerActionKind::Pause,
            ComputerActionKind::Resume,
            ComputerActionKind::Unknown,
        ];
        use crate::locale::{self, ResolvedLocale};
        use vibex_desktop_model::LocaleMode;

        locale::apply_locale(LocaleMode::ZhCn);
        for kind in kinds {
            let label = action_kind_label(kind);
            assert!(!label.is_empty(), "{kind:?} has no label");
            assert_ne!(
                label,
                kind.as_str(),
                "{kind:?} fell back to its raw token under ZhCn"
            );
        }
        locale::apply_locale(LocaleMode::ZhTw);
        for kind in kinds {
            assert_ne!(
                action_kind_label(kind),
                kind.as_str(),
                "{kind:?} fell back to its raw token under ZhTw"
            );
        }
        locale::apply_locale(LocaleMode::En);
        assert_eq!(locale::current_locale(), ResolvedLocale::En);
    }

    #[test]
    fn the_panel_follows_the_selected_locale() {
        use crate::locale::{self, ResolvedLocale};
        use vibex_desktop_model::LocaleMode;

        locale::apply_locale(LocaleMode::ZhCn);
        assert_eq!(action_kind_label(ComputerActionKind::Click), "点击");
        assert_eq!(platform_label(ComputerPlatform::Macos), "macOS");
        assert_eq!(relative_time(0, 5_000), "5 秒前");

        locale::apply_locale(LocaleMode::ZhTw);
        assert_eq!(action_kind_label(ComputerActionKind::Click), "點擊");

        locale::apply_locale(LocaleMode::En);
        assert_eq!(action_kind_label(ComputerActionKind::Click), "click");
        assert_eq!(relative_time(0, 5_000), "5s ago");
        assert_eq!(locale::current_locale(), ResolvedLocale::En);
    }

    #[test]
    fn every_unavailable_reason_and_platform_has_a_label() {
        for reason in [
            ComputerUnavailableReason::NoDesktopSession,
            ComputerUnavailableReason::AccessibilityBridgeMissing,
            ComputerUnavailableReason::PlatformUnsupported,
            ComputerUnavailableReason::EngineMissing,
            ComputerUnavailableReason::PermissionPending,
            ComputerUnavailableReason::PermissionRestartRequired,
            ComputerUnavailableReason::RunningAsRoot,
            ComputerUnavailableReason::RemoteRuntimeUnsupported,
            ComputerUnavailableReason::FeatureDisabled,
        ] {
            assert!(!unavailable_reason_label(reason).is_empty());
        }
        for platform in [
            ComputerPlatform::Macos,
            ComputerPlatform::Windows,
            ComputerPlatform::LinuxX11,
            ComputerPlatform::LinuxWayland,
            ComputerPlatform::Unknown,
        ] {
            assert!(!platform_label(platform).is_empty());
        }
    }

    #[test]
    fn a_frame_that_is_not_an_image_is_rejected_rather_than_painted() {
        assert!(decode_frame(b"not an image").is_err());
    }
}
