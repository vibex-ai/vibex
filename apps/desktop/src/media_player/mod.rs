//! Desktop Route B Native Media Player (`NativeComponent("vibex-media-video")`).
//!
//! Renders native hardware- or OS-decoded video frames directly inside GPUI
//! without hard-linking GStreamer or bundling FFmpeg:
//! - **macOS** (`macos.rs`): `dlopen` `AVFoundation` + `CoreMedia` (`AVPlayer` +
//!   `AVPlayerItemVideoOutput`) → zero-copy `CVPixelBuffer` painted via
//!   `gpui::surface`.
//! - **Windows** (`windows.rs`): `IMFMediaEngine` Frame Server Mode + D3D11/DXGI
//!   → BGRA `RenderImage` with strict `window.drop_image` sprite-atlas eviction.
//! - **Linux** (`linux.rs`): runtime `libloading` probe for `libgstreamer-1.0.so.0`
//!   (`playbin` + `appsink(BGRA)`) → BGRA `RenderImage` with strict
//!   `window.drop_image` eviction, plus audio-only playback and calm
//!   `media_codec_unavailable` fallback when GStreamer is absent.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{MEDIA_GST_HELPER_ARG, run_linux_media_gst_helper_stdio};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{
    AnyElement, App, IntoElement, ObjectFit, RenderImage, Styled, StyledImage, Window, img,
};
use nsh_platform_gpui::{ComponentContext, NativeComponent};
use serde_json::Value as JsonValue;
use vibex_media_ui::NATIVE_MEDIA_COMPONENT_NAME;

/// A single decoded video frame ready for GPUI presentation.
pub(crate) enum MediaFrame {
    #[cfg(target_os = "macos")]
    Surface(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
    #[allow(dead_code)]
    Image(Arc<RenderImage>),
}

/// Shared frame handoff between platform playback workers and GPUI `render`.
///
/// Tracks every retired [`RenderImage`] in `pending_drops` so the GPUI sprite
/// atlas never accumulates leaked video frames across playback.
#[derive(Default)]
pub(crate) struct FrameSlot {
    current: Option<MediaFrame>,
    pending_drops: Vec<Arc<RenderImage>>,
}

impl FrameSlot {
    #[allow(dead_code)]
    pub(crate) fn push_image(&mut self, image: Arc<RenderImage>) {
        if let Some(MediaFrame::Image(old)) = self.current.replace(MediaFrame::Image(image)) {
            self.pending_drops.push(old);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn push_surface(
        &mut self,
        buffer: objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>,
    ) {
        if let Some(MediaFrame::Image(old)) = self.current.replace(MediaFrame::Surface(buffer)) {
            self.pending_drops.push(old);
        }
    }

    pub(crate) fn clear(&mut self) {
        if let Some(MediaFrame::Image(old)) = self.current.take() {
            self.pending_drops.push(old);
        }
    }

    fn drain_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_drops)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PlayerPropsState {
    pub(crate) src: String,
    pub(crate) paused: bool,
    pub(crate) muted: bool,
    pub(crate) volume: f32,
    pub(crate) rate: f32,
    pub(crate) repeat: bool,
    pub(crate) audio_only: bool,
}

impl Default for PlayerPropsState {
    fn default() -> Self {
        Self {
            src: String::new(),
            paused: true,
            muted: false,
            volume: 1.0,
            rate: 1.0,
            repeat: false,
            audio_only: false,
        }
    }
}

pub(crate) trait PlatformMediaBackend {
    fn load(&mut self, src: &str, audio_only: bool);
    fn set_paused(&mut self, paused: bool);
    fn set_muted(&mut self, muted: bool);
    fn set_volume(&mut self, volume: f32);
    fn set_rate(&mut self, rate: f32);
    fn set_repeat(&mut self, repeat: bool);
    fn seek(&mut self, seconds: f64);
    fn shutdown(&mut self);
}

struct DesktopMediaPlayerComponent {
    props: PlayerPropsState,
    frame_slot: Arc<Mutex<FrameSlot>>,
    backend: Box<dyn PlatformMediaBackend>,
}

impl DesktopMediaPlayerComponent {
    fn new(cx: ComponentContext) -> Self {
        let frame_slot = Arc::new(Mutex::new(FrameSlot::default()));
        let backend: Box<dyn PlatformMediaBackend> = {
            #[cfg(target_os = "linux")]
            {
                Box::new(linux::LinuxGstPlayer::new(cx, Arc::clone(&frame_slot)))
            }
            #[cfg(target_os = "macos")]
            {
                Box::new(macos::MacAvPlayer::new(cx, Arc::clone(&frame_slot)))
            }
            #[cfg(target_os = "windows")]
            {
                Box::new(windows::WindowsMfPlayer::new(cx, Arc::clone(&frame_slot)))
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            {
                Box::new(UnsupportedPlatformPlayer { cx })
            }
        };
        Self {
            props: PlayerPropsState::default(),
            frame_slot,
            backend,
        }
    }
}

impl Drop for DesktopMediaPlayerComponent {
    fn drop(&mut self) {
        self.backend.shutdown();
        if let Ok(mut slot) = self.frame_slot.lock() {
            slot.clear();
        }
    }
}

impl NativeComponent for DesktopMediaPlayerComponent {
    /// Display-only media stage: pointer and wheel events pass through to NSH
    /// controls, scrubbers, click-to-pause overlay, and floating islands.
    fn takes_pointer(&self) -> bool {
        false
    }

    fn render(&mut self, window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        let (drops, element) = {
            let mut slot = self
                .frame_slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let drops = slot.drain_drops();
            let el = match slot.current.as_ref() {
                #[cfg(target_os = "macos")]
                Some(MediaFrame::Surface(pixel_buffer)) => Some(
                    gpui::surface(pixel_buffer.clone())
                        .object_fit(ObjectFit::Contain)
                        .size_full()
                        .into_any_element(),
                ),
                Some(MediaFrame::Image(render_image)) => Some(
                    img(Arc::clone(render_image))
                        .object_fit(ObjectFit::Contain)
                        .size_full()
                        .into_any_element(),
                ),
                None => None,
            };
            (drops, el)
        };
        for retired in drops {
            let _ = window.drop_image(retired);
        }
        element
    }

    fn set_prop(
        &mut self,
        name: &str,
        value: Option<&JsonValue>,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        match name {
            "audioOnly" => {
                let next = value.and_then(|v| v.as_bool()).unwrap_or(false);
                self.props.audio_only = next;
            }
            "src" => {
                let next = value
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if next != self.props.src {
                    self.props.src = next.clone();
                    if let Ok(mut slot) = self.frame_slot.lock() {
                        slot.clear();
                    }
                    if !next.is_empty() {
                        self.backend.load(&next, self.props.audio_only);
                        self.backend.set_muted(self.props.muted);
                        self.backend.set_volume(self.props.volume);
                        self.backend.set_rate(self.props.rate);
                        self.backend.set_repeat(self.props.repeat);
                        self.backend.set_paused(self.props.paused);
                    }
                }
            }
            "paused" => {
                let next = value.and_then(|v| v.as_bool()).unwrap_or(true);
                if next != self.props.paused {
                    self.props.paused = next;
                    self.backend.set_paused(next);
                }
            }
            "muted" => {
                let next = value.and_then(|v| v.as_bool()).unwrap_or(false);
                if next != self.props.muted {
                    self.props.muted = next;
                    self.backend.set_muted(next);
                }
            }
            "volume" => {
                let next = value
                    .and_then(|v| v.as_f64())
                    .map(|v| (v as f32).clamp(0.0, 1.0))
                    .unwrap_or(1.0);
                if (next - self.props.volume).abs() > 1e-3 {
                    self.props.volume = next;
                    self.backend.set_volume(next);
                }
            }
            "rate" => {
                let next = value
                    .and_then(|v| v.as_f64())
                    .map(|v| (v as f32).clamp(0.25, 4.0))
                    .unwrap_or(1.0);
                if (next - self.props.rate).abs() > 1e-3 {
                    self.props.rate = next;
                    self.backend.set_rate(next);
                }
            }
            "repeat" => {
                let next = value.and_then(|v| v.as_bool()).unwrap_or(false);
                if next != self.props.repeat {
                    self.props.repeat = next;
                    self.backend.set_repeat(next);
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, name: &str, args: &JsonValue, _window: &mut Window, _cx: &mut App) {
        if name == "seek"
            && let Some(seconds) = args.get("seconds").and_then(|v| v.as_f64())
            && seconds.is_finite()
        {
            self.backend.seek(seconds.max(0.0));
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
struct UnsupportedPlatformPlayer {
    cx: ComponentContext,
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl PlatformMediaBackend for UnsupportedPlatformPlayer {
    fn load(&mut self, _src: &str, _audio_only: bool) {
        self.cx.emit(
            "error",
            serde_json::json!({
                "code": "media_codec_unavailable",
                "message": "Native inline media playback is unavailable on this platform"
            }),
        );
    }
    fn set_paused(&mut self, _paused: bool) {}
    fn set_muted(&mut self, _muted: bool) {}
    fn set_volume(&mut self, _volume: f32) {}
    fn set_rate(&mut self, _rate: f32) {}
    fn set_repeat(&mut self, _repeat: bool) {}
    fn seek(&mut self, _seconds: f64) {}
    fn shutdown(&mut self) {}
}

/// Registers `"vibex-media-video"` on an embedded `nsh_platform_gpui::AppView`.
pub fn register_desktop_media_component(view: &nsh_platform_gpui::AppView) {
    view.register_component(
        NATIVE_MEDIA_COMPONENT_NAME,
        Rc::new(|cx| Box::new(DesktopMediaPlayerComponent::new(cx))),
    );
}
