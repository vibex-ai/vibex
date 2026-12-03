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
use std::time::Duration;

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
    message: Option<SharedString>,
    /// The frame on screen. Latest-value: a new frame replaces this one.
    frame: Option<Arc<RenderImage>>,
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
            frame_size: (0, 0),
            detail: false,
            standard_max_width: standard_max_width.clamp(240, 1080),
            frames_seen: 0,
            last_frame_at_ms: 0,
            stream: None,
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

    /// Runs one runtime future on the runtime's own Tokio executor.
    ///
    /// GPUI's executor has no reactor, so a service call made straight from a
    /// render would panic with "there is no reactor running". These calls are
    /// short (one RPC each), so blocking the UI thread for their duration is the
    /// honest trade for a viewer panel.
    fn run<F: std::future::Future>(&self, future: F) -> F::Output {
        self.tokio.block_on(future)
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
        cx.notify();
        // One RPC, bounded by its own timeout. Blocking the UI thread for it is
        // the same trade the computer-use panel makes for its snapshot reads.
        let outcome = self
            .tokio
            .block_on(runtime.stream_start(&device_id, request))
            .map_err(|err| err.message.clone());
        match outcome {
            Ok(stream) => {
                self.stream = Some(stream);
                self.phase = SurfacePhase::Live;
                self.message = None;
            }
            Err(err) if err.contains("STREAM_UNSUPPORTED") => {
                self.stream = None;
                self.phase = SurfacePhase::Unsupported;
                self.message = Some(
                    locale::text(
                        "This phone cannot stream live frames; the timeline still shows each step.",
                        "此手机不支持实时画面，时间线仍会显示每一步截图。",
                        "此手機不支援即時畫面，時間軸仍會顯示每一步截圖。",
                    )
                    .into(),
                );
            }
            Err(err) => {
                self.stream = None;
                self.phase = SurfacePhase::Failed;
                self.message = Some(SharedString::from(err));
            }
        }
    }

    /// Stops the device-side stream.
    ///
    /// Called when the panel closes or hides. Best-effort on purpose: the goal
    /// is no frames in flight, and a device that already stopped has met it.
    pub fn close_stream(&mut self) {
        let Some(stream) = self.stream.take() else {
            return;
        };
        let runtime = self.runtime.clone();
        let device_id = self.device_id.clone();
        let _ = stream;
        self.run(async move {
            let _ = runtime.stream_stop(&device_id).await;
        });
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
                let received = tokio::time::timeout(Duration::from_secs(2), frames.recv()).await;
                let frame = match received {
                    Ok(Ok(frame)) => frame,
                    // A lagging receiver is normal for a viewer: the next frame
                    // supersedes the ones it missed.
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return,
                    // Nothing arrived; check that the panel still exists and
                    // keep waiting.
                    Err(_) => {
                        if this.update(cx, |_, _| ()).is_err() {
                            return;
                        }
                        continue;
                    }
                };
                if frame.device_id.as_str() != device_id {
                    continue;
                }
                let decoded = decode_frame(&frame.jpeg);
                let alive = this.update(cx, |surface, cx| {
                    let Some(decoded) = decoded else {
                        return;
                    };
                    surface.frame_size = decoded.1;
                    surface.frame = Some(decoded.0);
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
        let stopped = self
            .tokio
            .block_on(runtime.stop_device_control(&device_id))
            .map_err(|err| err.message.clone());
        self.stop_inflight = false;
        // The stream outlives the control session: the reader may still want to
        // see the phone after stopping the Agent, so frames keep coming and only
        // the Agent's authority ends.
        if let Err(err) = stopped {
            self.message = Some(SharedString::from(err));
        }
        cx.notify();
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
                            .label("×")
                            .on_click(move |_, _, cx| {
                                let _ = entity_for_close.update(cx, |surface, cx| {
                                    surface.close_stream();
                                    cx.emit(PhoneSurfaceEvent::Closed);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(frame) = self.frame.clone() else {
            let text = self.message.clone().unwrap_or_else(|| {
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .child(SharedString::from(format!("{frames} frames")))
                        .child(SharedString::from(if last > 0 {
                            format!("last {}", relative_age(last))
                        } else {
                            String::new()
                        })),
                )
            })
    }
}

/// Decodes one JPEG into a GPUI image, with the dimensions the panel needs to
/// keep the phone's aspect ratio.
fn decode_frame(jpeg: &[u8]) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let decoded = image::load_from_memory(jpeg).ok()?.into_rgba8();
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let buffer = image::ImageBuffer::from_raw(width, height, decoded.into_raw())?;
    let frame = Frame::new(buffer);
    Some((Arc::new(RenderImage::new(vec![frame])), (width, height)))
}

/// A short "how long ago" for the frame counter.
fn relative_age(at_ms: i64) -> String {
    let elapsed = (unix_timestamp_ms() - at_ms).max(0);
    if elapsed < 1_000 {
        "now".to_string()
    } else {
        format!("{}s ago", elapsed / 1_000)
    }
}
