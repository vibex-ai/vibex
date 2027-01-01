//! Windows native `IMFMediaEngine` (Frame Server Mode + D3D11/DXGI) media
//! player rendering BGRA `RenderImage` frames into GPUI with immediate
//! `window.drop_image` sprite-atlas eviction.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gpui::RenderImage;
use nsh_platform_gpui::ComponentContext;
use serde_json::json;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory,
    IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_CALLBACK,
    MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED,
    MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
    MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_EVENT_WAITING, MF_MEDIA_ENGINE_REAL_TIME_MODE,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{BSTR, implement};

use super::{FrameSlot, PlatformMediaBackend};

#[implement(IMFMediaEngineNotify)]
struct MediaNotify {
    cx: ComponentContext,
    event_tx: Sender<u32>,
}

impl IMFMediaEngineNotify_Impl for MediaNotify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, _param2: u32) -> windows::core::Result<()> {
        let _ = self.event_tx.send(event);
        if event == MF_MEDIA_ENGINE_EVENT_WAITING.0 as u32 {
            self.cx.emit("buffer", json!({ "buffering": true }));
        } else if event == MF_MEDIA_ENGINE_EVENT_PLAYING.0 as u32
            || event == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32
        {
            self.cx.emit("buffer", json!({ "buffering": false }));
        } else if event == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32 {
            self.cx.emit("end", json!({}));
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.cx.emit(
                "error",
                json!({
                    "code": "media_codec_unavailable",
                    "message": "Windows Media Foundation cannot decode this media container or codec",
                }),
            );
        }
        Ok(())
    }
}

enum WinCmd {
    Load { src: String, audio_only: bool },
    SetPaused(bool),
    SetMuted(bool),
    SetVolume(f32),
    SetRate(f32),
    SetRepeat(bool),
    Seek(f64),
    Shutdown,
}

pub(crate) struct WindowsMfPlayer {
    tx: Option<Sender<WinCmd>>,
    worker: Option<JoinHandle<()>>,
}

impl WindowsMfPlayer {
    pub(crate) fn new(cx: ComponentContext, frame_slot: Arc<Mutex<FrameSlot>>) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("vibex-media-mf".to_string())
            .spawn(move || run_mf_worker(rx, cx, frame_slot))
            .ok();
        Self {
            tx: Some(tx),
            worker,
        }
    }

    fn send(&self, cmd: WinCmd) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(cmd);
        }
    }
}

impl PlatformMediaBackend for WindowsMfPlayer {
    fn load(&mut self, src: &str, audio_only: bool) {
        self.send(WinCmd::Load {
            src: src.to_string(),
            audio_only,
        });
    }
    fn set_paused(&mut self, paused: bool) {
        self.send(WinCmd::SetPaused(paused));
    }
    fn set_muted(&mut self, muted: bool) {
        self.send(WinCmd::SetMuted(muted));
    }
    fn set_volume(&mut self, volume: f32) {
        self.send(WinCmd::SetVolume(volume));
    }
    fn set_rate(&mut self, rate: f32) {
        self.send(WinCmd::SetRate(rate));
    }
    fn set_repeat(&mut self, repeat: bool) {
        self.send(WinCmd::SetRepeat(repeat));
    }
    fn seek(&mut self, seconds: f64) {
        self.send(WinCmd::Seek(seconds));
    }
    fn shutdown(&mut self) {
        self.send(WinCmd::Shutdown);
        self.tx = None;
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

struct MfEngineState {
    engine: IMFMediaEngine,
    d3d_device: ID3D11Device,
    d3d_ctx: ID3D11DeviceContext,
    rt_tex: Option<(u32, u32, ID3D11Texture2D, ID3D11Texture2D)>,
    audio_only: bool,
    event_rx: Receiver<u32>,
}

impl MfEngineState {
    fn create(cx: ComponentContext, audio_only: bool) -> windows::core::Result<Self> {
        unsafe {
            let mut d3d_device: Option<ID3D11Device> = None;
            let mut d3d_ctx: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_ctx),
            )?;
            let d3d_device = d3d_device.ok_or(windows::core::Error::from_win32())?;
            let d3d_ctx = d3d_ctx.ok_or(windows::core::Error::from_win32())?;

            let mut reset_token = 0u32;
            let mut dxgi_mgr = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_mgr)?;
            let dxgi_mgr = dxgi_mgr.ok_or(windows::core::Error::from_win32())?;
            dxgi_mgr.ResetDevice(&d3d_device, reset_token)?;

            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.ok_or(windows::core::Error::from_win32())?;

            let (event_tx, event_rx) = mpsc::channel();
            let notify: IMFMediaEngineNotify = MediaNotify { cx, event_tx }.into();
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_mgr)?;
            attrs.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;

            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = factory.CreateInstance(MF_MEDIA_ENGINE_REAL_TIME_MODE.0 as u32, &attrs)?;

            Ok(Self {
                engine,
                d3d_device,
                d3d_ctx,
                rt_tex: None,
                audio_only,
                event_rx,
            })
        }
    }

    fn pump_video_frame(&mut self, frame_slot: &Arc<Mutex<FrameSlot>>, cx: &ComponentContext) {
        if self.audio_only {
            return;
        }
        unsafe {
            let Ok(pts) = self.engine.OnVideoStreamTick() else {
                return;
            };
            if pts < 0 {
                return;
            }
            let mut w = 0u32;
            let mut h = 0u32;
            if self
                .engine
                .GetNativeVideoSize(Some(&mut w), Some(&mut h))
                .is_err()
                || w == 0
                || h == 0
                || w > 8192
                || h > 8192
            {
                return;
            }
            let needs_alloc = self
                .rt_tex
                .as_ref()
                .is_none_or(|(tw, th, _, _)| *tw != w || *th != h);
            if needs_alloc {
                let rt_desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut rt = None;
                if self
                    .d3d_device
                    .CreateTexture2D(&rt_desc, None, Some(&mut rt))
                    .is_err()
                {
                    return;
                }
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..rt_desc
                };
                let mut staging = None;
                if self
                    .d3d_device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                    .is_err()
                {
                    return;
                }
                if let (Some(rt), Some(staging)) = (rt, staging) {
                    self.rt_tex = Some((w, h, rt, staging));
                }
            }
            let Some((_, _, ref rt, ref staging)) = self.rt_tex else {
                return;
            };
            let rect = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            if self
                .engine
                .TransferVideoFrame(rt, None, &rect, None)
                .is_err()
            {
                return;
            }
            self.d3d_ctx.CopyResource(staging, rt);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .d3d_ctx
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .is_err()
            {
                return;
            }
            let row = (w as usize) * 4;
            let stride = mapped.RowPitch as usize;
            let mut pixels = Vec::with_capacity(row * h as usize);
            if !mapped.pData.is_null() && stride >= row {
                let src =
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * h as usize);
                for y in 0..(h as usize) {
                    pixels.extend_from_slice(&src[y * stride..y * stride + row]);
                }
            }
            self.d3d_ctx.Unmap(staging, 0);
            if let Some(rgba) = image::RgbaImage::from_raw(w, h, pixels) {
                let render_img = Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]));
                if let Ok(mut slot) = frame_slot.lock() {
                    slot.push_image(render_img);
                }
                cx.redraw();
            }
        }
    }
}

fn run_mf_worker(rx: Receiver<WinCmd>, cx: ComponentContext, frame_slot: Arc<Mutex<FrameSlot>>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            cx.emit(
                "error",
                json!({
                    "code": "media_codec_unavailable",
                    "message": "Windows Media Foundation failed to initialize",
                }),
            );
            CoUninitialize();
            return;
        }
    }

    let mut state: Option<MfEngineState> = None;
    let mut paused = true;
    let mut muted = false;
    let mut volume = 1.0_f64;
    let mut rate = 1.0_f64;
    let mut repeat = false;
    let mut last_progress = Instant::now();

    loop {
        let wait = if state.is_some() && !paused {
            Duration::from_millis(16)
        } else if state.is_some() {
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
                        WinCmd::Shutdown => {
                            if let Some(st) = state.take() {
                                unsafe {
                                    let _ = st.engine.Shutdown();
                                }
                            }
                            unsafe {
                                let _ = MFShutdown();
                                CoUninitialize();
                            }
                            return;
                        }
                        WinCmd::Load { src, audio_only } => {
                            if let Some(old) = state.take() {
                                unsafe {
                                    let _ = old.engine.Shutdown();
                                }
                            }
                            match MfEngineState::create(cx.clone(), audio_only) {
                                Ok(st) => {
                                    unsafe {
                                        let _ = st.engine.SetMuted(muted);
                                        let _ = st.engine.SetVolume(volume);
                                        let _ = st.engine.SetPlaybackRate(rate);
                                        let _ = st.engine.SetLoop(repeat);
                                        let bstr = BSTR::from(src.as_str());
                                        let _ = st.engine.SetSource(&bstr);
                                        let _ = st.engine.Load();
                                        if !paused {
                                            let _ = st.engine.Play();
                                        }
                                    }
                                    state = Some(st);
                                }
                                Err(err) => {
                                    cx.emit(
                                        "error",
                                        json!({
                                            "code": "media_codec_unavailable",
                                            "message": format!("Windows Media Foundation initialization failed: {err}"),
                                        }),
                                    );
                                }
                            }
                        }
                        WinCmd::SetPaused(p) => {
                            paused = p;
                            if let Some(st) = state.as_ref() {
                                unsafe {
                                    let _ = if paused {
                                        st.engine.Pause()
                                    } else {
                                        st.engine.Play()
                                    };
                                }
                            }
                        }
                        WinCmd::SetMuted(m) => {
                            muted = m;
                            if let Some(st) = state.as_ref() {
                                unsafe {
                                    let _ = st.engine.SetMuted(muted);
                                }
                            }
                        }
                        WinCmd::SetVolume(v) => {
                            volume = f64::from(v.clamp(0.0, 1.0));
                            if let Some(st) = state.as_ref() {
                                unsafe {
                                    let _ = st.engine.SetVolume(volume);
                                }
                            }
                        }
                        WinCmd::SetRate(r) => {
                            rate = f64::from(r.clamp(0.25, 4.0));
                            if let Some(st) = state.as_ref() {
                                unsafe {
                                    let _ = st.engine.SetPlaybackRate(rate);
                                }
                            }
                        }
                        WinCmd::SetRepeat(r) => {
                            repeat = r;
                            if let Some(st) = state.as_ref() {
                                unsafe {
                                    let _ = st.engine.SetLoop(repeat);
                                }
                            }
                        }
                        WinCmd::Seek(secs) => {
                            if let Some(st) = state.as_ref() {
                                unsafe {
                                    let _ = st.engine.SetCurrentTime(secs.max(0.0));
                                }
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(st) = state.take() {
                    unsafe {
                        let _ = st.engine.Shutdown();
                    }
                }
                unsafe {
                    let _ = MFShutdown();
                    CoUninitialize();
                }
                return;
            }
        }

        if let Some(st) = state.as_mut() {
            while let Ok(ev) = st.event_rx.try_recv() {
                if ev == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 {
                    unsafe {
                        let dur = st.engine.GetDuration();
                        let mut w = 0u32;
                        let mut h = 0u32;
                        let _ = st.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
                        cx.emit(
                            "load",
                            json!({
                                "duration": if dur.is_finite() { dur } else { 0.0 },
                                "width": w,
                                "height": h,
                            }),
                        );
                    }
                }
            }
            st.pump_video_frame(&frame_slot, &cx);
            if !paused && last_progress.elapsed() >= Duration::from_millis(200) {
                last_progress = Instant::now();
                unsafe {
                    let cur = st.engine.GetCurrentTime();
                    let dur = st.engine.GetDuration();
                    cx.emit(
                        "progress",
                        json!({
                            "currentTime": if cur.is_finite() { cur } else { 0.0 },
                            "duration": if dur.is_finite() { dur } else { 0.0 },
                        }),
                    );
                }
            }
        }
    }
}
