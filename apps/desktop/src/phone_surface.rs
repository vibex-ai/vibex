//! The phone live-preview and interactive control surface.
//!
//! Draws in two shells:
//!
//! * **Floating PiP (`ComputerPanelMode::Floating`)**: a minimalist, frameless
//!   rounded Picture-in-Picture portrait window displaying only the live phone
//!   screen edge-to-edge. Drag anywhere to move it, double-click to expand into
//!   the interactive window, and hover to reveal a compact top-right floating
//!   pill (`Expand`, `Stop`, `Close`).
//! * **Interactive full window (`ComputerPanelMode::Window`)**: a clean window
//!   with a slim single-row toolbar (`Detail/Standard`, `Stop`, `Float to PiP`)
//!   and direct tap, scroll, and keyboard forwarding into the phone's virtual
//!   screen.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseDownEvent, ObjectFit, Pixels, Point, Render, RenderImage, ScrollEvent, SharedString, Task,
    Window, WindowControlArea, canvas, div, img, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _};
use image::Frame;
use serde_json::json;
use vibex_backend::{MutationRequest, PhoneBackend};
use vibex_core::unix_timestamp_ms;
use vibex_desktop_model::ComputerPanelMode;
use vibex_phone::{PhoneActionKind, PhoneStreamResult, PhoneStreamStartRequest};

use crate::locale;

const WHEEL_LINE_STEP: Pixels = px(100.0);

/// The default cadence a watched panel asks for.
pub(super) const DEFAULT_STREAM_FPS: u32 = 5;
pub(super) const DEFAULT_STREAM_JPEG_QUALITY: u8 = 55;

/// The higher-detail tier the panel offers when the reader asks for it.
pub(super) const DETAIL_STREAM_FPS: u32 = 8;
pub(super) const DETAIL_STREAM_MAX_WIDTH: u32 = 720;
pub(super) const DETAIL_STREAM_JPEG_QUALITY: u8 = 70;

/// Events the panel raises for its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneSurfaceEvent {
    /// The panel wants to be closed.
    Closed,
    /// The reader asked for a different shell. The owner reopens the panel in
    /// the requested mode, since the shell is a property of the window.
    ModeRequested(ComputerPanelMode),
    /// The reader asked to dock (`true`) the preview into the right rail panel
    /// or detach (`false`) it back into a standalone floating PiP window.
    DockRequested(bool),
}

/// What the panel is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfacePhase {
    /// Asking the device to start streaming.
    Connecting,
    /// Frames are arriving.
    Live,
    /// The device cannot stream, so the panel offers stills instead.
    Unsupported,
    /// Something failed, with a reason to show.
    Failed,
}

/// Status or error message rendered inside the preview body.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SurfaceMessage {
    StreamUnsupported,
    RelayServerDisabled,
    RelayRouteDisabled,
    Custom(SharedString),
}

impl SurfaceMessage {
    fn display(&self) -> SharedString {
        match self {
            Self::StreamUnsupported => locale::text(
                "This phone cannot stream live frames; the timeline still shows each step.",
                "此手机不支持实时画面，时间线仍会显示每一步截图。",
                "此手機不支援即時畫面，時間軸仍會顯示每一步截圖。",
            )
            .into(),
            Self::RelayServerDisabled => locale::text(
                "Live phone preview is disabled by this Relay server. Switch to a Direct connection or use a self-hosted Relay that allows live preview.",
                "当前中继服务器已禁止手机实时画面。请切换直连（局域网 / Tailscale）或使用开放实时预览的自建中继。",
                "目前中繼伺服器已禁止手機即時畫面。請切換直連（區域網路 / Tailscale）或使用開放即時畫面的自建中繼。",
            )
            .into(),
            Self::RelayRouteDisabled => locale::text(
                "Live phone preview is disabled over Relay. Switch to LAN or allow Relay live preview in Settings › Phone control.",
                "当前已禁止通过 Relay 传输手机实时画面。请切换局域网连接或在 设置 › 手机控制 中开启 Relay 实时画面。",
                "目前已禁止透過 Relay 傳輸手機即時畫面。請切換區域網路連線或在 設定 › 手機控制 中開啟 Relay 即時畫面。",
            )
            .into(),
            Self::Custom(message) => message.clone(),
        }
    }
}

/// The phone live-preview and interactive control panel.
pub struct PhoneSurface {
    phone: Arc<dyn PhoneBackend>,
    tokio: tokio::runtime::Handle,
    mode: ComputerPanelMode,
    /// Whether this surface is currently embedded inside the workbench right
    /// rail panel rather than hosted in its own window.
    docked: bool,
    device_id: String,
    agent_session_id: Option<String>,
    phase: SurfacePhase,
    message: Option<SurfaceMessage>,
    /// The frame on screen. Latest-value: a new frame replaces this one.
    frame: Option<Arc<RenderImage>>,
    /// Replaced textures waiting for `Window::drop_image` during the next render
    /// so GPUI's sprite atlas does not grow without bound.
    pending_drop: Vec<Arc<RenderImage>>,
    /// The decoded frame dimensions.
    frame_size: (u32, u32),
    /// Native virtual display dimensions reported by `device.phone.status`,
    /// used to map interactive taps accurately onto device coordinates.
    device_screen_size: Option<(u32, u32)>,
    /// Detail tier the reader chose.
    detail: bool,
    /// Longest edge of a standard-tier frame, from the reader's settings.
    standard_max_width: u32,
    frames_seen: u64,
    last_frame_at_ms: i64,
    focus_handle: FocusHandle,
    /// Whether the pointer is hovering over the floating PiP window.
    hovered: bool,
    /// Tracks a mouse-down drag initiation on frameless PiP windows.
    should_move: bool,
    /// Interactive stage bounds recorded via a `canvas` prepaint.
    stage_bounds: Option<Bounds<Pixels>>,
    stream: Option<PhoneStreamResult>,
    stream_requested: bool,
    stream_task: Option<Task<()>>,
    status_task: Option<Task<()>>,
    stop_task: Option<Task<()>>,
    frame_task: Task<()>,
    stop_inflight: bool,
}

impl EventEmitter<PhoneSurfaceEvent> for PhoneSurface {}

impl Focusable for PhoneSurface {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PhoneSurface {
    pub fn new_in(
        phone: Arc<dyn PhoneBackend>,
        tokio: tokio::runtime::Handle,
        mode: ComputerPanelMode,
        device_id: String,
        agent_session_id: Option<String>,
        standard_max_width: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut surface = Self {
            phone,
            tokio,
            mode,
            docked: false,
            device_id,
            agent_session_id,
            phase: SurfacePhase::Connecting,
            message: None,
            frame: None,
            pending_drop: Vec::new(),
            frame_size: (0, 0),
            device_screen_size: None,
            detail: false,
            standard_max_width: standard_max_width.clamp(240, 1080),
            frames_seen: 0,
            last_frame_at_ms: 0,
            focus_handle: cx.focus_handle(),
            hovered: false,
            should_move: false,
            stage_bounds: None,
            stream: None,
            stream_requested: false,
            stream_task: None,
            status_task: None,
            stop_task: None,
            frame_task: Task::ready(()),
            stop_inflight: false,
        };
        surface.open_stream(cx);
        surface.fetch_device_status(cx);
        surface.watch_frames(cx);
        surface
    }

    /// The shell this instance draws.
    pub fn mode(&self) -> ComputerPanelMode {
        self.mode
    }

    /// Whether this instance is embedded in the workbench right rail panel.
    pub fn is_docked(&self) -> bool {
        self.docked
    }

    /// Marks this surface as embedded in the right rail panel (`true`) or
    /// hosted in a standalone window (`false`).
    pub fn set_docked(&mut self, docked: bool, cx: &mut Context<Self>) {
        if self.docked != docked {
            self.docked = docked;
            cx.notify();
        }
    }

    /// The phone device id this surface streams.
    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    fn fetch_device_status(&mut self, cx: &mut Context<Self>) {
        let phone = self.phone.clone();
        let device_id = self.device_id.clone();
        self.status_task = Some(cx.spawn(async move |this, cx| {
            let tokio = match this.update(cx, |surface, _| surface.tokio.clone()) {
                Ok(tokio) => tokio,
                Err(_) => return,
            };
            let status = tokio
                .spawn(async move { phone.phone_device_status(device_id).await })
                .await;
            let _ = this.update(cx, |surface, _| {
                surface.status_task = None;
                if let Ok(Ok(snapshot)) = status
                    && snapshot.width > 0
                    && snapshot.height > 0
                {
                    surface.device_screen_size = Some((snapshot.width, snapshot.height));
                }
            });
        }));
    }

    fn stream_request(&self) -> PhoneStreamStartRequest {
        if self.detail {
            PhoneStreamStartRequest {
                fps: DETAIL_STREAM_FPS,
                max_width: DETAIL_STREAM_MAX_WIDTH,
                jpeg_quality: DETAIL_STREAM_JPEG_QUALITY,
                skip_unchanged: true,
            }
        } else {
            PhoneStreamStartRequest {
                fps: DEFAULT_STREAM_FPS,
                max_width: self.standard_max_width,
                jpeg_quality: DEFAULT_STREAM_JPEG_QUALITY,
                skip_unchanged: true,
            }
        }
    }

    /// Asks the device to start pushing frames.
    fn open_stream(&mut self, cx: &mut Context<Self>) {
        let phone = self.phone.clone();
        let device_id = self.device_id.clone();
        let request = self.stream_request();
        self.phase = SurfacePhase::Connecting;
        self.message = None;
        self.stream_requested = true;
        cx.notify();
        self.stream_task = Some(cx.spawn(async move |this, cx| {
            let tokio = match this.update(cx, |surface, _| surface.tokio.clone()) {
                Ok(tokio) => tokio,
                Err(_) => return,
            };
            let outcome = tokio
                .spawn(async move {
                    phone
                        .phone_stream_start(MutationRequest::new((device_id, request)))
                        .await
                })
                .await;
            let outcome = match outcome {
                Ok(result) => result.map_err(|err| (err.code, err.message)),
                Err(err) => Err(("INTERNAL_ERROR".to_string(), err.to_string())),
            };
            let _ = this.update(cx, |surface, cx| {
                surface.stream_task = None;
                match outcome {
                    Ok(stream) => {
                        surface.stream = Some(stream);
                        surface.phase = SurfacePhase::Live;
                        surface.message = None;
                    }
                    Err((code, err))
                        if code == "STREAM_UNSUPPORTED" || err.contains("STREAM_UNSUPPORTED") =>
                    {
                        surface.stream = None;
                        surface.stream_requested = false;
                        surface.phase = SurfacePhase::Unsupported;
                        surface.message = Some(SurfaceMessage::StreamUnsupported);
                    }
                    Err((code, err))
                        if code == "remote_relay_server_live_preview_disabled"
                            || err.contains("remote_relay_server_live_preview_disabled") =>
                    {
                        surface.stream = None;
                        surface.stream_requested = false;
                        surface.phase = SurfacePhase::Unsupported;
                        surface.message = Some(SurfaceMessage::RelayServerDisabled);
                    }
                    Err((code, err))
                        if code == "remote_relay_live_preview_disabled"
                            || err.contains("remote_relay_live_preview_disabled")
                            || err.contains("disabled over the Relay") =>
                    {
                        surface.stream = None;
                        surface.stream_requested = false;
                        surface.phase = SurfacePhase::Unsupported;
                        surface.message = Some(SurfaceMessage::RelayRouteDisabled);
                    }
                    Err((_, err)) => {
                        surface.stream = None;
                        surface.stream_requested = false;
                        surface.phase = SurfacePhase::Failed;
                        surface.message = Some(SurfaceMessage::Custom(SharedString::from(err)));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Stops the device-side stream.
    pub fn close_stream(&mut self, cx: &mut Context<Self>) {
        let stream = self.stream.take();
        let was_requested = std::mem::take(&mut self.stream_requested);
        self.stream_task = None;
        if stream.is_none() && !was_requested {
            return;
        }
        let phone = self.phone.clone();
        let device_id = self.device_id.clone();
        let tokio = self.tokio.clone();
        cx.spawn(async move |_, _| {
            let _ = tokio
                .spawn(async move {
                    let _ = phone
                        .phone_stream_stop(MutationRequest::new(device_id))
                        .await;
                })
                .await;
        })
        .detach();
    }

    /// Follows the frame subscription (local broadcast or Remote v2 binary
    /// stream) with latest-value semantics and paints the newest picture.
    fn watch_frames(&mut self, cx: &mut Context<Self>) {
        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let phone = self.phone.clone();
        let tokio = self.tokio.clone();
        let device_id = self.device_id.clone();
        self.frame_task = cx.spawn(async move |this, cx| {
            let (tx, mut rx) = tokio::sync::watch::channel::<Option<Vec<u8>>>(None);
            let _pump = AbortOnDrop(tokio.spawn(async move {
                let Ok(mut sub) = phone.subscribe_phone_frames(device_id) else {
                    return;
                };
                while let Ok(Some(frame)) = sub.next().await {
                    tx.send_replace(Some(frame.bytes));
                    if tx.is_closed() {
                        break;
                    }
                }
            }));
            loop {
                if rx.changed().await.is_err() {
                    return;
                }
                let Some(jpeg) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let decoded = cx
                    .background_executor()
                    .spawn(async move { decode_frame(&jpeg) })
                    .await;
                let alive = this.update(cx, |surface, cx| {
                    let Some(decoded) = decoded else {
                        return;
                    };
                    surface.frame_size = decoded.1;
                    if let Some(previous) = surface.frame.replace(decoded.0) {
                        surface.pending_drop.push(previous);
                    }
                    surface.frames_seen = surface.frames_seen.saturating_add(1);
                    surface.last_frame_at_ms = unix_timestamp_ms();
                    surface.phase = SurfacePhase::Live;
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
    }

    /// The emergency stop. One press reaches the terminal state.
    fn stop_control(&mut self, cx: &mut Context<Self>) {
        if self.stop_inflight {
            return;
        }
        self.stop_inflight = true;
        cx.notify();
        let phone = self.phone.clone();
        let device_id = self.device_id.clone();
        self.stop_task = Some(cx.spawn(async move |this, cx| {
            let tokio = match this.update(cx, |surface, _| surface.tokio.clone()) {
                Ok(tokio) => tokio,
                Err(_) => return,
            };
            let stopped = tokio
                .spawn(async move {
                    phone
                        .phone_stop_device_control(MutationRequest::new(device_id))
                        .await
                })
                .await;
            let stopped = match stopped {
                Ok(result) => result.map_err(|err| err.message.clone()),
                Err(err) => Err(err.to_string()),
            };
            let _ = this.update(cx, |surface, cx| {
                surface.stop_inflight = false;
                surface.stop_task = None;
                if let Err(err) = stopped {
                    surface.message = Some(SurfaceMessage::Custom(SharedString::from(err)));
                }
                cx.notify();
            });
        }));
    }

    fn request_mode(&mut self, mode: ComputerPanelMode, cx: &mut Context<Self>) {
        cx.emit(PhoneSurfaceEvent::ModeRequested(mode));
    }

    fn request_dock(&mut self, docked: bool, cx: &mut Context<Self>) {
        cx.emit(PhoneSurfaceEvent::DockRequested(docked));
    }

    fn close_surface(&mut self, cx: &mut Context<Self>) {
        self.close_stream(cx);
        cx.emit(PhoneSurfaceEvent::Closed);
    }

    fn dispatch_phone_action(
        &self,
        action: PhoneActionKind,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let phone = self.phone.clone();
        let tokio = self.tokio.clone();
        let device_id = self.device_id.clone();
        cx.spawn(async move |_, _| {
            let _ = tokio
                .spawn(async move {
                    let _ = phone
                        .phone_user_act(MutationRequest::new((device_id, action, params)))
                        .await;
                })
                .await;
        })
        .detach();
    }

    fn on_stage_tap(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let Some(bounds) = self.stage_bounds else {
            return;
        };
        let target_size = self.device_screen_size.unwrap_or(self.frame_size);
        let Some((x, y)) =
            stage_point_to_phone(bounds, self.frame_size, target_size, event.position)
        else {
            return;
        };
        self.dispatch_phone_action(PhoneActionKind::Tap, json!({ "x": x, "y": y }), cx);
    }

    fn on_stage_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(WHEEL_LINE_STEP);
        let dx = f64::from(delta.x);
        let dy = f64::from(delta.y);
        let direction = if dy.abs() >= dx.abs() {
            if dy.abs() < 4.0 {
                return;
            }
            if dy < 0.0 { "down" } else { "up" }
        } else {
            if dx.abs() < 4.0 {
                return;
            }
            if dx < 0.0 { "right" } else { "left" }
        };
        self.dispatch_phone_action(
            PhoneActionKind::Scroll,
            json!({ "direction": direction }),
            cx,
        );
    }

    fn on_stage_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_handle.is_focused(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" | "backspace" => {
                cx.stop_propagation();
                self.dispatch_phone_action(PhoneActionKind::Key, json!({ "key": "back" }), cx);
            }
            "enter" => {
                cx.stop_propagation();
                self.dispatch_phone_action(PhoneActionKind::Key, json!({ "key": "enter" }), cx);
            }
            _ => {
                let has_cmd = event.keystroke.modifiers.control
                    || event.keystroke.modifiers.alt
                    || event.keystroke.modifiers.platform;
                if !has_cmd
                    && let Some(text) = event.keystroke.key_char.as_deref()
                    && !text.is_empty()
                    && !text.chars().all(|ch| ch.is_control())
                {
                    cx.stop_propagation();
                    self.dispatch_phone_action(
                        PhoneActionKind::TypeText,
                        json!({ "text": text }),
                        cx,
                    );
                }
            }
        }
    }

    fn placeholder_text(&self) -> SharedString {
        self.message
            .as_ref()
            .map(SurfaceMessage::display)
            .unwrap_or_else(|| {
                locale::text(
                    "Waiting for the first frame",
                    "正在等待第一帧",
                    "正在等待第一幀",
                )
                .into()
            })
    }

    fn render_floating_pip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let frame = self.frame.clone();
        let show_controls = self.hovered || frame.is_none();
        let placeholder = self.placeholder_text();

        div()
            .id("phone-surface-pip")
            .relative()
            .size_full()
            .rounded(px(16.0))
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
                // Full-bleed draggable phone screen: drag anywhere to move the
                // PiP window, double-click to open the interactive full window.
                div()
                    .id("phone-pip-stage")
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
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
                    .when_some(frame.clone(), |this, frame| {
                        this.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                    })
                    .when(frame.is_none(), |this| {
                        this.child(
                            div()
                                .p_4()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(placeholder),
                        )
                    }),
            )
            .when(show_controls, |this| {
                this.child(
                    div()
                        .id("phone-pip-controls")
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
                        .child(
                            Button::new("phone-pip-stop")
                                .ghost()
                                .xsmall()
                                .rounded_full()
                                .icon(Icon::new(IconName::CircleX).text_color(cx.theme().danger))
                                .tooltip(locale::text("Emergency stop", "急停", "急停"))
                                .on_click(
                                    cx.listener(|surface, _, _, cx| surface.stop_control(cx)),
                                ),
                        )
                        .child(
                            Button::new("phone-pip-dock")
                                .ghost()
                                .xsmall()
                                .rounded_full()
                                .icon(Icon::default().path("icons/vibex/sidebar-right.svg"))
                                .tooltip(locale::text(
                                    "Dock to right panel",
                                    "嵌入右侧面板",
                                    "嵌入右側面板",
                                ))
                                .on_click(cx.listener(|surface, _, _, cx| {
                                    surface.request_dock(true, cx);
                                })),
                        )
                        .child(
                            Button::new("phone-pip-expand")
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
                            Button::new("phone-pip-close")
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
        let status_color = match self.phase {
            SurfacePhase::Live => cx.theme().success,
            SurfacePhase::Connecting => cx.theme().warning,
            SurfacePhase::Unsupported => cx.theme().muted_foreground,
            SurfacePhase::Failed => cx.theme().danger,
        };
        let detail_label = if self.detail {
            locale::text("Standard", "标准", "標準")
        } else {
            locale::text("Detail", "高清", "高清")
        };
        let frame_summary = if self.last_frame_at_ms > 0 {
            format!(
                "{} · {}",
                format_frame_count(self.frames_seen),
                format_last_frame(self.last_frame_at_ms)
            )
        } else {
            format_frame_count(self.frames_seen)
        };
        let device_label = self
            .agent_session_id
            .clone()
            .unwrap_or_else(|| self.device_id.clone());
        let frame = self.frame.clone();
        let placeholder = self.placeholder_text();
        let prepaint_entity = cx.entity().downgrade();

        div()
            .id("phone-surface")
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().background)
            .child(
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
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(SharedString::from(device_label)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(SharedString::from(frame_summary)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("phone-surface-detail")
                                    .xsmall()
                                    .ghost()
                                    .label(detail_label)
                                    .on_click(cx.listener(|surface, _, _, cx| {
                                        surface.detail = !surface.detail;
                                        surface.open_stream(cx);
                                    })),
                            )
                            .child(
                                Button::new("phone-surface-stop")
                                    .xsmall()
                                    .danger()
                                    .label(locale::text("Stop", "急停", "急停"))
                                    .on_click(cx.listener(|surface, _, _, cx| {
                                        surface.stop_control(cx);
                                    })),
                            )
                            .when(!self.docked, |bar| {
                                bar.child(
                                    Button::new("phone-surface-float")
                                        .xsmall()
                                        .ghost()
                                        .icon(Icon::new(IconName::Minimize))
                                        .tooltip(locale::text(
                                            "Switch to mini floating window",
                                            "切换为悬浮小窗",
                                            "切換為懸浮小窗",
                                        ))
                                        .on_click(cx.listener(|surface, _, _, cx| {
                                            surface.request_mode(ComputerPanelMode::Floating, cx);
                                        })),
                                )
                            })
                            .when(self.docked, |bar| {
                                bar.child(
                                    Button::new("phone-dock-detach")
                                        .xsmall()
                                        .ghost()
                                        .icon(Icon::new(IconName::ExternalLink))
                                        .tooltip(locale::text(
                                            "Detach to floating window",
                                            "脱离为悬浮窗口",
                                            "脫離為懸浮視窗",
                                        ))
                                        .on_click(cx.listener(|surface, _, _, cx| {
                                            surface.request_dock(false, cx);
                                        })),
                                )
                                .child(
                                    Button::new("phone-dock-close")
                                        .xsmall()
                                        .ghost()
                                        .icon(Icon::new(IconName::Close))
                                        .tooltip(locale::text("Close", "关闭", "關閉"))
                                        .on_click(cx.listener(|surface, _, _, cx| {
                                            surface.close_surface(cx);
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .id("phone-interactive-stage")
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .bg(cx.theme().background)
                    .track_focus(&self.focus_handle)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_stage_tap))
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
                    .when_some(frame.clone(), |this, frame| {
                        this.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                    })
                    .when(frame.is_none(), |this| {
                        this.child(
                            div()
                                .p_4()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(placeholder),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for PhoneSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for stale in self.pending_drop.drain(..) {
            let _ = window.drop_image(stale);
        }
        if self.docked {
            self.render_full_window(cx)
        } else if self.mode.is_floating() {
            self.render_floating_pip(cx)
        } else {
            self.render_full_window(cx)
        }
    }
}

/// Maps a click inside the letterboxed `ObjectFit::Contain` phone stage onto
/// device virtual-screen pixel coordinates.
fn stage_point_to_phone(
    stage: Bounds<Pixels>,
    frame_size: (u32, u32),
    device_size: (u32, u32),
    position: Point<Pixels>,
) -> Option<(i64, i64)> {
    let fw = frame_size.0 as f64;
    let fh = frame_size.1 as f64;
    let dw = device_size.0 as f64;
    let dh = device_size.1 as f64;
    let sw = f64::from(stage.size.width);
    let sh = f64::from(stage.size.height);
    if fw <= 0.0 || fh <= 0.0 || dw <= 0.0 || dh <= 0.0 || sw <= 0.0 || sh <= 0.0 {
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
    let x = ((lx / rw) * dw).round() as i64;
    let y = ((ly / rh) * dh).round() as i64;
    Some((
        x.clamp(0, device_size.0 as i64),
        y.clamp(0, device_size.1 as i64),
    ))
}

/// Decodes one JPEG into a GPUI image (BGRA), with the dimensions the panel
/// needs to keep the phone's aspect ratio.
fn decode_frame(jpeg: &[u8]) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let mut rgba = image::load_from_memory(jpeg).ok()?.into_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    // GPUI's `RenderImage` expects BGRA channel ordering; convert RGBA -> BGRA in place.
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let frame = Frame::new(rgba);
    Some((Arc::new(RenderImage::new(vec![frame])), (width, height)))
}

fn format_frame_count(frames: u64) -> String {
    format_frame_count_for(locale::current_locale(), frames)
}

fn format_frame_count_for(current: locale::ResolvedLocale, frames: u64) -> String {
    match current {
        locale::ResolvedLocale::ZhCn => format!("{frames} 帧"),
        locale::ResolvedLocale::ZhTw => format!("{frames} 幀"),
        locale::ResolvedLocale::En => format!("{frames} frames"),
        other => vibex_ui::locale_copy::fill(
            other.shared(),
            "{frames} frames",
            &[("frames", frames.to_string())],
        ),
    }
}

fn format_last_frame(at_ms: i64) -> String {
    format_last_frame_for(locale::current_locale(), at_ms)
}

fn format_last_frame_for(current: locale::ResolvedLocale, at_ms: i64) -> String {
    let age = relative_age_for(current, at_ms);
    match current {
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => format!("最近 {age}"),
        locale::ResolvedLocale::En => format!("last {age}"),
        other => vibex_ui::locale_copy::fill(other.shared(), "last {age}", &[("age", age)]),
    }
}

/// A short "how long ago" for the frame counter.
fn relative_age_for(current: locale::ResolvedLocale, at_ms: i64) -> String {
    let elapsed = (unix_timestamp_ms() - at_ms).max(0);
    if elapsed < 1_000 {
        locale::text_for(current, "now", "刚刚", "剛剛").to_string()
    } else {
        let seconds = elapsed / 1_000;
        match current {
            locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
                format!("{seconds} 秒前")
            }
            locale::ResolvedLocale::En => format!("{seconds}s ago"),
            other => vibex_ui::locale_copy::fill(
                other.shared(),
                "{seconds}s ago",
                &[("seconds", seconds.to_string())],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Point, point, size};

    #[test]
    fn a_frame_is_decoded_with_the_dimensions_the_card_needs() {
        let mut jpeg = Vec::new();
        {
            let image = image::RgbImage::from_pixel(2, 3, image::Rgb([40, 80, 120]));
            let mut cursor = std::io::Cursor::new(&mut jpeg);
            image::DynamicImage::ImageRgb8(image)
                .write_to(&mut cursor, image::ImageFormat::Jpeg)
                .expect("encode the test frame");
        }
        let (_, (width, height)) = decode_frame(&jpeg).expect("the frame decodes");
        assert_eq!((width, height), (2, 3));
    }

    #[test]
    fn decode_frame_converts_rgba_to_bgra_for_gpui_render_image() {
        let mut png = Vec::new();
        {
            let image = image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0]));
            let mut cursor = std::io::Cursor::new(&mut png);
            image::DynamicImage::ImageRgb8(image)
                .write_to(&mut cursor, image::ImageFormat::Png)
                .expect("encode the test png");
        }
        let (render_image, (w, h)) = decode_frame(&png).expect("png decodes");
        assert_eq!((w, h), (1, 1));
        let bytes = render_image.as_bytes(0).expect("frame 0 bytes");
        assert_eq!(bytes, &[0, 0, 255, 255]);
    }

    #[test]
    fn an_undecodable_frame_is_dropped_rather_than_fatal() {
        assert!(decode_frame(b"not a jpeg").is_none());
    }

    #[test]
    fn stage_point_maps_to_phone_native_display_coordinates() {
        let stage = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(800.0)));
        // Streamed frame is 480x960 (1:2), native display is 1080x2160.
        let center = stage_point_to_phone(
            stage,
            (480, 960),
            (1080, 2160),
            Point::new(px(200.0), px(400.0)),
        )
        .expect("center tap maps");
        assert_eq!(center, (540, 1080));
    }

    #[test]
    fn the_frame_age_is_reported_without_a_clock() {
        let now = unix_timestamp_ms();
        assert_eq!(relative_age_for(locale::ResolvedLocale::En, now), "now");
        assert!(relative_age_for(locale::ResolvedLocale::En, now - 5_000).contains("s ago"));
        assert_eq!(relative_age_for(locale::ResolvedLocale::ZhCn, now), "刚刚");
        assert!(relative_age_for(locale::ResolvedLocale::ZhCn, now - 5_000).contains("秒前"));
        assert_eq!(
            format_frame_count_for(locale::ResolvedLocale::Ja, 12),
            "12 フレーム"
        );
        assert_eq!(
            format_last_frame_for(locale::ResolvedLocale::Ja, now),
            "最新 たった今"
        );
    }

    #[test]
    fn the_frame_loop_never_reaches_for_a_tokio_timer() {
        let source = include_str!("phone_surface.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or_default();
        let code: String = production
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in ["tokio::time", "block_on"] {
            assert!(
                !code.contains(forbidden),
                "`{forbidden}` panics on GPUI's executor or freezes the UI thread; \
                 the panel must await the channel and spawn onto the runtime instead"
            );
        }
    }
}
