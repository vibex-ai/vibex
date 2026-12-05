//! The phone live-preview panel.
//!
//! The timeline already shows one still per `phone_observe`. That answers "what
//! did the Agent see when it acted", but not "what is it doing now" — a reader
//! watching an Agent drive their phone wants the moving picture, the way they
//! would if they held the phone.
//!
//! Three rules shape this panel, and each one exists to keep a live video feed
//! from becoming an expensive accident:
//!
//! * **Only while watched.** The stream is opened when the panel is on screen
//!   and closed when it is not. Nothing is pushed for a panel that was closed,
//!   hidden, or is sitting behind another window. A reader who never opens the
//!   panel pays nothing.
//! * **Cheap by default.** The phone encodes at 480px/5fps by default, and skips
//!   a frame whose pixels are identical to the last one it sent. A phone screen
//!   is still most of the time, so most of a stream is skipped frames.
//! * **Lossy on purpose.** Frames are latest-value, never a queue: a slow link
//!   shows an older picture instead of building a backlog of pictures nobody
//!   will look at. The one thing that must never lag is the stop.
//!
//! The panel also carries the emergency stop. A live picture makes that more
//! necessary, not less: watching an Agent do the wrong thing is exactly when a
//! reader needs one press to end it.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, EventEmitter, ObjectFit, Render, RenderImage, SharedString, Task, Window,
    div, img, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Sizable as _, StyledExt as _};
use image::Frame;
use vibex_core::unix_timestamp_ms;
use vibex_desktop_model::ComputerPanelMode;
use vibex_desktop_runtime::PhoneRuntime;
use vibex_phone::{PhoneStreamResult, PhoneStreamStartRequest};

use crate::locale;

/// The default cadence a watched panel asks for.
///
/// Deliberately modest. A phone screen is legible at 480px, and this is a
/// preview of an Agent's work rather than a remote-desktop session; the reader
/// who needs detail can ask for it.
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

/// The phone live-preview panel.
pub struct PhoneSurface {
    runtime: Arc<PhoneRuntime>,
    tokio: tokio::runtime::Handle,
    mode: ComputerPanelMode,
    device_id: String,
    /// The session whose phone this panel is watching, so the panel says which
    /// Agent's work it is showing rather than only which device.
    agent_session_id: Option<String>,
    phase: SurfacePhase,
    message: Option<SurfaceMessage>,
    /// The frame on screen. Latest-value: a new frame replaces this one.
    frame: Option<Arc<RenderImage>>,
    /// Replaced textures waiting for `Window::drop_image` during the next render
    /// so GPUI's sprite atlas does not grow without bound.
    pending_drop: Vec<Arc<RenderImage>>,
    /// The frame's dimensions, so the panel can keep the phone's aspect ratio.
    frame_size: (u32, u32),
    /// Detail tier the reader chose.
    detail: bool,
    /// Longest edge of a standard-tier frame, from the reader's settings.
    standard_max_width: u32,
    /// Frames received since the stream opened, shown as a liveness cue.
    frames_seen: u64,
    last_frame_at_ms: i64,
    /// The device-side stream, once opened.
    stream: Option<PhoneStreamResult>,
    /// Whether `stream_start` has been requested (including while connecting)
    /// so closing early still sends `stream_stop`.
    stream_requested: bool,
    /// The in-flight stream start task.
    stream_task: Option<Task<()>>,
    /// Independent task for emergency stop so pressing Stop never cancels `open_stream`.
    stop_task: Option<Task<()>>,
    frame_task: Task<()>,
    stop_inflight: bool,
}

impl EventEmitter<PhoneSurfaceEvent> for PhoneSurface {}

impl PhoneSurface {
    pub fn new_in(
        runtime: Arc<PhoneRuntime>,
        tokio: tokio::runtime::Handle,
        mode: ComputerPanelMode,
        device_id: String,
        agent_session_id: Option<String>,
        standard_max_width: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut surface = Self {
            runtime,
            tokio,
            mode,
            device_id,
            agent_session_id,
            phase: SurfacePhase::Connecting,
            message: None,
            frame: None,
            pending_drop: Vec::new(),
            frame_size: (0, 0),
            detail: false,
            standard_max_width: standard_max_width.clamp(240, 1080),
            frames_seen: 0,
            last_frame_at_ms: 0,
            stream: None,
            stream_requested: false,
            stream_task: None,
            stop_task: None,
            frame_task: Task::ready(()),
            stop_inflight: false,
        };
        surface.open_stream(cx);
        surface.watch_frames(cx);
        surface
    }

    /// The shell this instance draws.
    pub fn mode(&self) -> ComputerPanelMode {
        self.mode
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
    ///
    /// The request is what turns the stream on, so it is made once when the
    /// panel appears and again only when the reader changes the tier. A device
    /// that cannot stream lands in [`SurfacePhase::Unsupported`], which is not
    /// an error: the panel simply says so and stops asking.
    fn open_stream(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let device_id = self.device_id.clone();
        let request = self.stream_request();
        self.phase = SurfacePhase::Connecting;
        self.message = None;
        self.stream_requested = true;
        cx.notify();
        // The RPC runs on the runtime's own executor and reports back, so the
        // panel never blocks the UI thread waiting for a phone to answer — a
        // device that is slow to start a stream would otherwise freeze the
        // window it is about to draw into.
        self.stream_task = Some(cx.spawn(async move |this, cx| {
            let tokio = match this.update(cx, |surface, _| surface.tokio.clone()) {
                Ok(tokio) => tokio,
                Err(_) => return,
            };
            let outcome = tokio
                .spawn(async move { runtime.stream_start(&device_id, request).await })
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
    ///
    /// Called when the panel closes or hides. Best-effort on purpose: the goal
    /// is no frames in flight, and a device that already stopped has met it.
    pub fn close_stream(&mut self, cx: &mut Context<Self>) {
        let stream = self.stream.take();
        let was_requested = std::mem::take(&mut self.stream_requested);
        self.stream_task = None;
        if stream.is_none() && !was_requested {
            return;
        }
        let runtime = self.runtime.clone();
        let device_id = self.device_id.clone();
        // Fire and forget: the panel is going away, so there is no state left to
        // report a failure to. The device stopping on its own already meets the
        // goal, which is that no frames are in flight.
        let tokio = self.tokio.clone();
        cx.spawn(async move |_, _| {
            let _ = tokio
                .spawn(async move { runtime.stream_stop(&device_id).await })
                .await;
        })
        .detach();
    }

    /// Follows the frame broadcast and paints the newest picture.
    ///
    /// Latest-value: when several frames are waiting, only the last one is
    /// drawn, and the ones skipped are counted rather than queued. A reader
    /// looking at a stale picture for one frame is invisible; a backlog is not.
    fn watch_frames(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let device_id = self.device_id.clone();
        self.frame_task = cx.spawn(async move |this, cx| {
            let mut frames = runtime.subscribe_frames();
            loop {
                // A plain await on the channel, never `tokio::time`: this task
                // runs on GPUI's executor, which has no Tokio reactor, so a
                // timer here would panic with "there is no reactor running".
                // `recv` needs nothing but a waker, and the task itself is
                // owned by the panel, so dropping the panel ends the loop.
                let mut latest = match frames.recv().await {
                    Ok(frame) => frame,
                    // A lagging receiver is normal for a viewer: the next frame
                    // supersedes the ones it missed.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                };
                // Drain any newer queued frames for this device so we decode only the latest.
                loop {
                    match frames.try_recv() {
                        Ok(newer) => {
                            if newer.device_id.as_str() == device_id {
                                latest = newer;
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
                if latest.device_id.as_str() != device_id {
                    continue;
                }
                let jpeg = latest.jpeg;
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
        let runtime = self.runtime.clone();
        let device_id = self.device_id.clone();
        // The stop is the one action that must not wait on anything, so it is
        // dispatched and the panel repaints immediately; the button reads as
        // pressed while the phone is being told.
        self.stop_task = Some(cx.spawn(async move |this, cx| {
            let tokio = match this.update(cx, |surface, _| surface.tokio.clone()) {
                Ok(tokio) => tokio,
                Err(_) => return,
            };
            let stopped = tokio
                .spawn(async move { runtime.stop_device_control(&device_id).await })
                .await;
            let stopped = match stopped {
                Ok(result) => result.map_err(|err| err.message.clone()),
                Err(err) => Err(err.to_string()),
            };
            let _ = this.update(cx, |surface, cx| {
                surface.stop_inflight = false;
                surface.stop_task = None;
                // The stream outlives the control session: the reader may still
                // want to see the phone after stopping the Agent, so frames keep
                // coming and only the Agent's authority ends.
                if let Err(err) = stopped {
                    surface.message = Some(SurfaceMessage::Custom(SharedString::from(err)));
                }
                cx.notify();
            });
        }));
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let floating = self.mode.is_floating();
        let status = match self.phase {
            SurfacePhase::Connecting => locale::text("Starting", "启动中", "啟動中"),
            SurfacePhase::Live => locale::text("Live", "实时", "即時"),
            SurfacePhase::Unsupported => locale::text("Stills only", "仅截图", "僅截圖"),
            SurfacePhase::Failed => locale::text("Failed", "失败", "失敗"),
        };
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
        let entity = cx.entity().downgrade();
        let entity_for_stop = entity.clone();
        let entity_for_detail = entity.clone();
        let entity_for_close = entity.clone();
        let device_label = self.device_id.clone();

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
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
                            .child(SharedString::from(status)),
                    )
                    .when(!floating, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(device_label)),
                        )
                    })
                    .when_some(self.agent_session_id.clone(), |this, session| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(session)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        gpui_component::button::Button::new("phone-surface-detail")
                            .xsmall()
                            .secondary()
                            .label(detail_label)
                            .on_click(move |_, _, cx| {
                                let _ = entity_for_detail.update(cx, |surface, cx| {
                                    surface.detail = !surface.detail;
                                    // Changing tier restarts the device stream:
                                    // the phone owns the encoding, so the new
                                    // parameters have to be asked for.
                                    surface.open_stream(cx);
                                });
                            }),
                    )
                    .child(
                        gpui_component::button::Button::new("phone-surface-stop")
                            .xsmall()
                            .danger()
                            .label(locale::text("Stop", "急停", "急停"))
                            .on_click(move |_, _, cx| {
                                let _ = entity_for_stop.update(cx, |surface, cx| {
                                    surface.stop_control(cx);
                                });
                            }),
                    )
                    .child(
                        gpui_component::button::Button::new("phone-surface-close")
                            .xsmall()
                            .secondary()
                            .label("×")
                            .on_click(move |_, _, cx| {
                                let _ = entity_for_close.update(cx, |surface, cx| {
                                    surface.close_stream(cx);
                                    cx.emit(PhoneSurfaceEvent::Closed);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(frame) = self.frame.clone() else {
            let text = self
                .message
                .as_ref()
                .map(SurfaceMessage::display)
                .unwrap_or_else(|| {
                    locale::text(
                        "Waiting for the first frame…",
                        "正在等待第一帧…",
                        "正在等待第一幀…",
                    )
                    .into()
                });
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p_4()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
                .into_any_element();
        };
        let (width, height) = self.frame_size;
        let aspect = if width > 0 && height > 0 {
            width as f32 / height as f32
        } else {
            9.0 / 20.0
        };
        // The picture keeps the phone's aspect ratio and is bounded by the
        // panel, never enlarged past the pixels the device sent.
        let _ = aspect;
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .child(
                img(frame)
                    .object_fit(ObjectFit::Contain)
                    .max_w_full()
                    .max_h_full(),
            )
            .into_any_element()
    }
}

impl Render for PhoneSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for stale in self.pending_drop.drain(..) {
            let _ = window.drop_image(stale);
        }
        let floating = self.mode.is_floating();
        let frames = self.frames_seen;
        let last = self.last_frame_at_ms;
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap_2()
            .p(px(if floating { 8.0 } else { 12.0 }))
            .bg(cx.theme().background)
            .child(self.header(cx))
            .child(self.body(cx))
            .when(!floating, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(SharedString::from(format_frame_count(frames)))
                        .child(SharedString::from(if last > 0 {
                            format_last_frame(last)
                        } else {
                            String::new()
                        })),
                )
            })
    }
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

    #[test]
    fn a_frame_is_decoded_with_the_dimensions_the_card_needs() {
        // A 2x3 JPEG stands in for a phone frame: the panel keeps the aspect
        // ratio from these dimensions, so they have to survive decoding.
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
        // Pure red PNG decoded via `decode_frame` must land in BGRA (`[0, 0, 255, 255]`)
        // so GPUI does not swap red and blue channels on screen.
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
        // A truncated frame must not tear the panel down: the next one arrives
        // shortly, and a viewer that closes on a bad frame is worse than one
        // that shows the previous picture for another moment.
        assert!(decode_frame(b"not a jpeg").is_none());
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

    /// The frame loop must not reach for a Tokio timer.
    ///
    /// This task runs on GPUI's executor, which has no Tokio reactor; a
    /// `tokio::time` call there panics with "there is no reactor running" and
    /// takes the whole app down the moment a reader opens the panel. The guard
    /// reads this file rather than running a loop, because the failure only
    /// happens on the real executor.
    #[test]
    fn the_frame_loop_never_reaches_for_a_tokio_timer() {
        let source = include_str!("phone_surface.rs");
        // Only the production code: this test's own strings name the very
        // calls it forbids, and a guard that matches itself proves nothing.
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
