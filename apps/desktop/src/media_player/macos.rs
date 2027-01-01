//! macOS zero-copy `AVFoundation` + `CoreMedia` media player (`dlopen`, zero
//! compile-time AVFoundation linkage) rendering `CVPixelBuffer` directly onto
//! GPUI's Metal compositor via `gpui::surface`.

use std::ffi::{CString, c_void};
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nsh_platform_gpui::ComponentContext;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{Encode, Encoding, msg_send};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use serde_json::json;

use super::{FrameSlot, PlatformMediaBackend};

const K_CV_PIXEL_FORMAT_TYPE_32_BGRA: u32 = 0x4247_5241; // 'BGRA'
const AV_PLAYER_ITEM_STATUS_READY_TO_PLAY: isize = 1;
const AV_PLAYER_ITEM_STATUS_FAILED: isize = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

struct CoreMediaFns {
    cm_time_make_with_seconds: unsafe extern "C" fn(f64, i32) -> CMTime,
    cm_time_get_seconds: unsafe extern "C" fn(CMTime) -> f64,
}

unsafe impl Send for CoreMediaFns {}
unsafe impl Sync for CoreMediaFns {}

fn load_avfoundation_and_coremedia() -> Result<&'static CoreMediaFns, String> {
    static LOADED: OnceLock<Result<CoreMediaFns, String>> = OnceLock::new();
    match LOADED.get_or_init(|| unsafe {
        let av_path =
            CString::new("/System/Library/Frameworks/AVFoundation.framework/AVFoundation")
                .map_err(|e| e.to_string())?;
        let av_handle = libc::dlopen(av_path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
        if av_handle.is_null() {
            return Err("AVFoundation.framework could not be loaded".to_string());
        }
        let cm_path = CString::new("/System/Library/Frameworks/CoreMedia.framework/CoreMedia")
            .map_err(|e| e.to_string())?;
        let cm_handle = libc::dlopen(cm_path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
        if cm_handle.is_null() {
            return Err("CoreMedia.framework could not be loaded".to_string());
        }
        let make_sym = libc::dlsym(cm_handle, c"CMTimeMakeWithSeconds".as_ptr());
        let get_sym = libc::dlsym(cm_handle, c"CMTimeGetSeconds".as_ptr());
        if make_sym.is_null() || get_sym.is_null() {
            return Err("CoreMedia CMTime symbols missing".to_string());
        }
        Ok(CoreMediaFns {
            cm_time_make_with_seconds: std::mem::transmute(make_sym),
            cm_time_get_seconds: std::mem::transmute(get_sym),
        })
    }) {
        Ok(fns) => Ok(fns),
        Err(msg) => Err(msg.clone()),
    }
}

enum MacCmd {
    Load { src: String, audio_only: bool },
    SetPaused(bool),
    SetMuted(bool),
    SetVolume(f32),
    SetRate(f32),
    SetRepeat(bool),
    Seek(f64),
    Shutdown,
}

pub(crate) struct MacAvPlayer {
    tx: Option<Sender<MacCmd>>,
    worker: Option<JoinHandle<()>>,
}

impl MacAvPlayer {
    pub(crate) fn new(cx: ComponentContext, frame_slot: Arc<Mutex<FrameSlot>>) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("vibex-media-avf".to_string())
            .spawn(move || run_avf_worker(rx, cx, frame_slot))
            .ok();
        Self {
            tx: Some(tx),
            worker,
        }
    }

    fn send(&self, cmd: MacCmd) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(cmd);
        }
    }
}

impl PlatformMediaBackend for MacAvPlayer {
    fn load(&mut self, src: &str, audio_only: bool) {
        self.send(MacCmd::Load {
            src: src.to_string(),
            audio_only,
        });
    }
    fn set_paused(&mut self, paused: bool) {
        self.send(MacCmd::SetPaused(paused));
    }
    fn set_muted(&mut self, muted: bool) {
        self.send(MacCmd::SetMuted(muted));
    }
    fn set_volume(&mut self, volume: f32) {
        self.send(MacCmd::SetVolume(volume));
    }
    fn set_rate(&mut self, rate: f32) {
        self.send(MacCmd::SetRate(rate));
    }
    fn set_repeat(&mut self, repeat: bool) {
        self.send(MacCmd::SetRepeat(repeat));
    }
    fn seek(&mut self, seconds: f64) {
        self.send(MacCmd::Seek(seconds));
    }
    fn shutdown(&mut self) {
        self.send(MacCmd::Shutdown);
        self.tx = None;
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

struct ActiveAvItem {
    player: Retained<AnyObject>,
    item: Retained<AnyObject>,
    video_output: Option<Retained<AnyObject>>,
    loaded_emitted: bool,
    failed_emitted: bool,
    ended_emitted: bool,
}

impl ActiveAvItem {
    fn stop(self) {
        unsafe {
            let _: () = msg_send![&*self.player, pause];
            let nil: *const AnyObject = std::ptr::null();
            let _: () = msg_send![&*self.player, replaceCurrentItemWithPlayerItem: nil];
        }
    }
}

fn create_nsurl(src: &str) -> Option<Retained<NSURL>> {
    if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("file://") {
        let s = NSString::from_str(src);
        NSURL::URLWithString(&s)
    } else {
        let s = NSString::from_str(src);
        Some(NSURL::fileURLWithPath(&s))
    }
}

fn run_avf_worker(rx: Receiver<MacCmd>, cx: ComponentContext, frame_slot: Arc<Mutex<FrameSlot>>) {
    let mut active: Option<ActiveAvItem> = None;
    let mut paused = true;
    let mut muted = false;
    let mut volume = 1.0_f32;
    let mut rate = 1.0_f32;
    let mut repeat = false;
    let mut last_progress = Instant::now();

    loop {
        let wait = if active.is_some() && !paused {
            Duration::from_millis(16)
        } else if active.is_some() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(120)
        };

        match rx.recv_timeout(wait) {
            Ok(first) => {
                let mut cmds = vec![first];
                while let Ok(more) = rx.try_recv() {
                    cmds.push(more);
                }
                for cmd in cmds {
                    match cmd {
                        MacCmd::Shutdown => {
                            if let Some(a) = active.take() {
                                a.stop();
                            }
                            return;
                        }
                        MacCmd::Load { src, audio_only } => {
                            if let Some(a) = active.take() {
                                a.stop();
                            }
                            let _cm = match load_avfoundation_and_coremedia() {
                                Ok(cm) => cm,
                                Err(msg) => {
                                    cx.emit(
                                        "error",
                                        json!({
                                            "code": "media_codec_unavailable",
                                            "message": msg,
                                        }),
                                    );
                                    continue;
                                }
                            };
                            let Some(nsurl) = create_nsurl(&src) else {
                                cx.emit(
                                    "error",
                                    json!({
                                        "code": "media_url_invalid",
                                        "message": "Invalid media source URL",
                                    }),
                                );
                                continue;
                            };
                            unsafe {
                                let Some(item_cls) = AnyClass::get(c"AVPlayerItem") else {
                                    cx.emit(
                                        "error",
                                        json!({
                                            "code": "media_codec_unavailable",
                                            "message": "AVPlayerItem class unavailable",
                                        }),
                                    );
                                    continue;
                                };
                                let Some(player_cls) = AnyClass::get(c"AVPlayer") else {
                                    continue;
                                };
                                let item_ptr: *mut AnyObject =
                                    msg_send![item_cls, playerItemWithURL: &*nsurl];
                                let Some(item) = Retained::retain(item_ptr) else {
                                    cx.emit(
                                        "error",
                                        json!({
                                            "code": "media_codec_unavailable",
                                            "message": "AVFoundation could not open this media item",
                                        }),
                                    );
                                    continue;
                                };

                                let video_output = if !audio_only {
                                    AnyClass::get(c"AVPlayerItemVideoOutput").and_then(|out_cls| {
                                        let fmt_key = NSString::from_str("PixelFormatType");
                                        let fmt_val = NSNumber::numberWithUnsignedInt(
                                            K_CV_PIXEL_FORMAT_TYPE_32_BGRA,
                                        );
                                        let metal_key = NSString::from_str("MetalCompatibility");
                                        let metal_val = NSNumber::numberWithBool(true);
                                        let keys = [&*fmt_key, &*metal_key];
                                        let vals = [&*fmt_val, &*metal_val];
                                        let attrs: Retained<NSDictionary<NSString, NSNumber>> =
                                            NSDictionary::from_slices(&keys, &vals);
                                        let alloc: *mut AnyObject = msg_send![out_cls, alloc];
                                        let out_ptr: *mut AnyObject = msg_send![
                                            alloc,
                                            initWithPixelBufferAttributes: &*attrs
                                        ];
                                        let out = Retained::from_raw(out_ptr)?;
                                        let _: () = msg_send![&*item, addOutput: &*out];
                                        Some(out)
                                    })
                                } else {
                                    None
                                };

                                let player_ptr: *mut AnyObject =
                                    msg_send![player_cls, playerWithPlayerItem: &*item];
                                let Some(player) = Retained::retain(player_ptr) else {
                                    continue;
                                };
                                let _: () = msg_send![&*player, setMuted: Bool::new(muted)];
                                let _: () = msg_send![&*player, setVolume: volume];
                                if !paused {
                                    let _: () = msg_send![&*player, setRate: rate];
                                }
                                active = Some(ActiveAvItem {
                                    player,
                                    item,
                                    video_output,
                                    loaded_emitted: false,
                                    failed_emitted: false,
                                    ended_emitted: false,
                                });
                            }
                        }
                        MacCmd::SetPaused(p) => {
                            paused = p;
                            if let Some(a) = active.as_mut() {
                                unsafe {
                                    if paused {
                                        let _: () = msg_send![&*a.player, pause];
                                    } else {
                                        a.ended_emitted = false;
                                        let _: () = msg_send![&*a.player, setRate: rate];
                                    }
                                }
                            }
                        }
                        MacCmd::SetMuted(m) => {
                            muted = m;
                            if let Some(a) = active.as_ref() {
                                unsafe {
                                    let _: () = msg_send![&*a.player, setMuted: Bool::new(muted)];
                                }
                            }
                        }
                        MacCmd::SetVolume(v) => {
                            volume = v.clamp(0.0, 1.0);
                            if let Some(a) = active.as_ref() {
                                unsafe {
                                    let _: () = msg_send![&*a.player, setVolume: volume];
                                }
                            }
                        }
                        MacCmd::SetRate(r) => {
                            rate = r.clamp(0.25, 4.0);
                            if let Some(a) = active.as_ref()
                                && !paused
                            {
                                unsafe {
                                    let _: () = msg_send![&*a.player, setRate: rate];
                                }
                            }
                        }
                        MacCmd::SetRepeat(r) => {
                            repeat = r;
                        }
                        MacCmd::Seek(secs) => {
                            if let (Ok(cm), Some(a)) =
                                (load_avfoundation_and_coremedia(), active.as_mut())
                            {
                                unsafe {
                                    let target = (cm.cm_time_make_with_seconds)(secs.max(0.0), 600);
                                    let _: () = msg_send![&*a.player, seekToTime: target];
                                    a.ended_emitted = false;
                                }
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(a) = active.take() {
                    a.stop();
                }
                return;
            }
        }

        let Ok(cm) = load_avfoundation_and_coremedia() else {
            continue;
        };
        if let Some(a) = active.as_mut() {
            unsafe {
                let status: isize = msg_send![&*a.item, status];
                if status == AV_PLAYER_ITEM_STATUS_FAILED && !a.failed_emitted {
                    a.failed_emitted = true;
                    cx.emit(
                        "error",
                        json!({
                            "code": "media_codec_unavailable",
                            "message": "AVFoundation cannot decode this media container or codec",
                        }),
                    );
                    continue;
                }
                if status == AV_PLAYER_ITEM_STATUS_READY_TO_PLAY {
                    let dur_cm: CMTime = msg_send![&*a.item, duration];
                    let dur = (cm.cm_time_get_seconds)(dur_cm);
                    let dur = if dur.is_finite() && dur > 0.0 {
                        dur
                    } else {
                        0.0
                    };

                    if !a.loaded_emitted {
                        a.loaded_emitted = true;
                        let size: CGSize = msg_send![&*a.item, presentationSize];
                        cx.emit(
                            "load",
                            json!({
                                "duration": dur,
                                "width": size.width.max(0.0) as u32,
                                "height": size.height.max(0.0) as u32,
                            }),
                        );
                    }

                    let cur_cm: CMTime = msg_send![&*a.player, currentTime];
                    let cur = (cm.cm_time_get_seconds)(cur_cm);
                    let cur = if cur.is_finite() && cur >= 0.0 {
                        cur
                    } else {
                        0.0
                    };

                    // Zero-copy CVPixelBuffer extraction for Metal surface rendering.
                    if let Some(ref output) = a.video_output {
                        let has_new: Bool = msg_send![output, hasNewPixelBufferForItemTime: cur_cm];
                        if has_new.as_bool() {
                            let null_display: *mut CMTime = std::ptr::null_mut();
                            let raw_buf: *mut c_void = msg_send![
                                output,
                                copyPixelBufferForItemTime: cur_cm,
                                itemTimeForDisplay: null_display
                            ];
                            if let Some(nn) = NonNull::new(raw_buf.cast::<CVPixelBuffer>()) {
                                let retained = CFRetained::from_raw(nn);
                                if let Ok(mut slot) = frame_slot.lock() {
                                    slot.push_surface(retained);
                                }
                                cx.redraw();
                            }
                        }
                    }

                    if !paused && dur > 0.05 && cur >= dur - 0.05 && !a.ended_emitted {
                        if repeat {
                            let zero = (cm.cm_time_make_with_seconds)(0.0, 600);
                            let _: () = msg_send![&*a.player, seekToTime: zero];
                            let _: () = msg_send![&*a.player, setRate: rate];
                        } else {
                            a.ended_emitted = true;
                            paused = true;
                            let _: () = msg_send![&*a.player, pause];
                            cx.emit("end", json!({}));
                        }
                    }

                    if !paused && last_progress.elapsed() >= Duration::from_millis(200) {
                        last_progress = Instant::now();
                        cx.emit(
                            "progress",
                            json!({
                                "currentTime": cur,
                                "duration": dur,
                            }),
                        );
                    }
                }
            }
        }
    }
}
