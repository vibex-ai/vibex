//! Cross-platform native 16 kHz mono microphone capture backed by `cpal`
//! (WASAPI on Windows, CoreAudio on macOS, ALSA / PipeWire-ALSA on Linux),
//! with automatic graceful fallback to [`vibex_realtime::SystemAudioBackend`].
//!
//! Because `cpal::Stream` is `!Send` on some platforms, capture streams are
//! owned by a dedicated OS thread (`vibex-cpal-capture`) that converts native
//! sample formats/channels, resamples to 16 kHz mono `i16`, and forwards fixed
//! 20 ms (`320`-sample) chunks + RMS levels over an async channel.

#[cfg(feature = "native-capture")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "native-capture")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "native-capture")]
use std::thread::JoinHandle;
#[cfg(feature = "native-capture")]
use std::time::Duration;

use async_trait::async_trait;
#[cfg(feature = "native-capture")]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(feature = "native-capture")]
use cpal::{SampleFormat, Stream};
use tokio::sync::mpsc;
#[cfg(feature = "native-capture")]
use tracing::debug;
use tracing::warn;
use vibex_realtime::{
    AudioBackend, PlaybackKey, RealtimeError, RealtimeResult, SystemAudioBackend, VoiceDeviceState,
};
#[cfg(feature = "native-capture")]
use vibex_realtime::{
    CAPTURE_CHUNK_SAMPLES, CAPTURE_SAMPLE_RATE_HZ, pcm16_rms, resample_pcm16_mono,
};

use crate::{SpeechError, SpeechResult};

/// Probe summary of native `cpal` input device availability.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CpalInputProbe {
    pub available: bool,
    pub default_device_name: Option<String>,
}

/// Probes whether `cpal` sees a usable default microphone input device without
/// opening a capture stream.
#[cfg(feature = "native-capture")]
pub fn probe_cpal_input() -> CpalInputProbe {
    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        return CpalInputProbe::default();
    };
    let config_ok = device.default_input_config().is_ok();
    let name = device
        .description()
        .ok()
        .map(|d| d.name().to_string())
        .filter(|s| !s.trim().is_empty());
    CpalInputProbe {
        available: config_ok,
        default_device_name: name,
    }
}

/// Probes whether `cpal` sees a usable default microphone input device without
/// opening a capture stream. Returns unavailable when built without
/// `native-capture` (e.g. headless server builds).
#[cfg(not(feature = "native-capture"))]
pub fn probe_cpal_input() -> CpalInputProbe {
    CpalInputProbe::default()
}

/// One captured 20 ms 16 kHz mono PCM frame paired with normalized RMS level (`0.0..=1.0`).
#[derive(Debug, Clone)]
pub struct CapturedAudioChunk {
    pub pcm_16k: Vec<i16>,
    pub rms_level: f32,
}

/// Live handle to an active `cpal` native capture thread. Dropping or calling
/// [`stop`](Self::stop) terminates capture cleanly.
pub struct CpalCaptureHandle {
    #[cfg(feature = "native-capture")]
    stop_flag: Arc<AtomicBool>,
    #[cfg(feature = "native-capture")]
    thread: Option<JoinHandle<()>>,
    device_name: String,
}

impl CpalCaptureHandle {
    /// Starts capturing 16 kHz mono `i16` audio from the host default input device.
    #[cfg(feature = "native-capture")]
    pub fn start() -> SpeechResult<(Self, mpsc::Receiver<CapturedAudioChunk>)> {
        let (tx, rx) = mpsc::channel::<CapturedAudioChunk>(128);
        let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<Result<String, String>>(1);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop_flag);

        let thread = std::thread::Builder::new()
            .name("vibex-cpal-capture".to_string())
            .spawn(move || {
                run_cpal_capture_thread(tx, init_tx, stop_thread);
            })
            .map_err(|e| SpeechError::Audio(format!("failed to spawn cpal audio thread: {e}")))?;

        match init_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(device_name)) => Ok((
                Self {
                    stop_flag,
                    thread: Some(thread),
                    device_name,
                },
                rx,
            )),
            Ok(Err(err)) => {
                stop_flag.store(true, Ordering::Release);
                let _ = thread.join();
                Err(SpeechError::Audio(err))
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Release);
                Err(SpeechError::Audio(
                    "timed out opening default microphone via cpal".to_string(),
                ))
            }
        }
    }

    /// Starts capturing 16 kHz mono `i16` audio from the host default input device.
    #[cfg(not(feature = "native-capture"))]
    pub fn start() -> SpeechResult<(Self, mpsc::Receiver<CapturedAudioChunk>)> {
        Err(SpeechError::Audio(
            "native cpal audio capture is disabled in this build".to_string(),
        ))
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn stop(&mut self) {
        #[cfg(feature = "native-capture")]
        {
            self.stop_flag.store(true, Ordering::Release);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for CpalCaptureHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(feature = "native-capture")]
fn run_cpal_capture_thread(
    tx: mpsc::Sender<CapturedAudioChunk>,
    init_tx: std::sync::mpsc::SyncSender<Result<String, String>>,
    stop_flag: Arc<AtomicBool>,
) {
    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        let _ = init_tx.send(Err("no default microphone input device found".to_string()));
        return;
    };
    let device_name = device
        .description()
        .ok()
        .map(|d| d.name().to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Default Microphone".to_string());

    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            let _ = init_tx.send(Err(format!(
                "failed to query microphone stream config: {err}"
            )));
            return;
        }
    };

    let sample_format = supported.sample_format();
    let channels = supported.channels().max(1) as usize;
    let src_rate = supported.sample_rate().max(8_000);
    let stream_cfg = supported.config();

    let chunk_acc = Arc::new(Mutex::new(Vec::<i16>::with_capacity(
        CAPTURE_CHUNK_SAMPLES * 4,
    )));
    let err_stop = Arc::clone(&stop_flag);
    let err_fn = move |err: cpal::Error| {
        if matches!(
            err.kind(),
            cpal::ErrorKind::DeviceChanged
                | cpal::ErrorKind::Xrun
                | cpal::ErrorKind::RealtimeDenied
        ) {
            debug!(error = %err, kind = ?err.kind(), "non-fatal cpal input stream notice");
            return;
        }
        warn!(error = %err, kind = ?err.kind(), "cpal input stream error");
        err_stop.store(true, Ordering::Release);
    };

    let stream: Result<Stream, cpal::Error> = match sample_format {
        SampleFormat::F32 => {
            let tx_cb = tx.clone();
            let acc = Arc::clone(&chunk_acc);
            device.build_input_stream(
                stream_cfg,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let mono = mix_f32_to_mono_i16(data, channels);
                    push_resampled_chunks(&mono, src_rate, &acc, &tx_cb);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::I16 => {
            let tx_cb = tx.clone();
            let acc = Arc::clone(&chunk_acc);
            device.build_input_stream(
                stream_cfg,
                move |data: &[i16], _: &cpal::InputCallbackInfo| {
                    let mono = mix_i16_to_mono_i16(data, channels);
                    push_resampled_chunks(&mono, src_rate, &acc, &tx_cb);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::U16 => {
            let tx_cb = tx.clone();
            let acc = Arc::clone(&chunk_acc);
            device.build_input_stream(
                stream_cfg,
                move |data: &[u16], _: &cpal::InputCallbackInfo| {
                    let mono = mix_u16_to_mono_i16(data, channels);
                    push_resampled_chunks(&mono, src_rate, &acc, &tx_cb);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::I32 => {
            let tx_cb = tx.clone();
            let acc = Arc::clone(&chunk_acc);
            device.build_input_stream(
                stream_cfg,
                move |data: &[i32], _: &cpal::InputCallbackInfo| {
                    let mono = mix_i32_to_mono_i16(data, channels);
                    push_resampled_chunks(&mono, src_rate, &acc, &tx_cb);
                },
                err_fn,
                None,
            )
        }
        other => {
            let _ = init_tx.send(Err(format!(
                "unsupported microphone sample format `{other:?}`"
            )));
            return;
        }
    };

    let stream = match stream {
        Ok(s) => s,
        Err(err) => {
            let _ = init_tx.send(Err(format!("failed to build cpal input stream: {err}")));
            return;
        }
    };

    if let Err(err) = stream.play() {
        let _ = init_tx.send(Err(format!("failed to start cpal input stream: {err}")));
        return;
    }

    debug!(
        device = %device_name,
        src_rate,
        channels,
        ?sample_format,
        "cpal native microphone capture started"
    );
    let _ = init_tx.send(Ok(device_name));

    while !stop_flag.load(Ordering::Acquire) && !tx.is_closed() {
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(stream);
}

#[cfg(feature = "native-capture")]
fn push_resampled_chunks(
    mono_src: &[i16],
    src_rate: u32,
    acc: &Arc<Mutex<Vec<i16>>>,
    tx: &mpsc::Sender<CapturedAudioChunk>,
) {
    if mono_src.is_empty() {
        return;
    }
    let samples_16k = if src_rate == CAPTURE_SAMPLE_RATE_HZ {
        mono_src.to_vec()
    } else {
        resample_pcm16_mono(mono_src, src_rate, CAPTURE_SAMPLE_RATE_HZ)
    };
    let Ok(mut guard) = acc.lock() else {
        return;
    };
    guard.extend_from_slice(&samples_16k);
    while guard.len() >= CAPTURE_CHUNK_SAMPLES {
        let chunk: Vec<i16> = guard.drain(..CAPTURE_CHUNK_SAMPLES).collect();
        let rms = (pcm16_rms(&chunk) * 3.5).clamp(0.0, 1.0) as f32;
        if tx
            .try_send(CapturedAudioChunk {
                pcm_16k: chunk,
                rms_level: rms,
            })
            .is_err()
        {
            break;
        }
    }
}

pub fn mix_f32_to_mono_i16(interleaved: &[f32], channels: usize) -> Vec<i16> {
    let ch = channels.max(1);
    let frames = interleaved.len() / ch;
    let mut out = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(ch) {
        let avg = frame.iter().copied().sum::<f32>() / (ch as f32);
        let scaled = (avg.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.push(scaled);
    }
    out
}

pub fn mix_i16_to_mono_i16(interleaved: &[i16], channels: usize) -> Vec<i16> {
    let ch = channels.max(1);
    if ch == 1 {
        return interleaved.to_vec();
    }
    let frames = interleaved.len() / ch;
    let mut out = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(ch) {
        let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
        out.push((sum / ch as i32).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
    }
    out
}

pub fn mix_u16_to_mono_i16(interleaved: &[u16], channels: usize) -> Vec<i16> {
    let ch = channels.max(1);
    let frames = interleaved.len() / ch;
    let mut out = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(ch) {
        let sum: i32 = frame.iter().map(|&s| i32::from(s) - 32768).sum();
        out.push((sum / ch as i32).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
    }
    out
}

pub fn mix_i32_to_mono_i16(interleaved: &[i32], channels: usize) -> Vec<i16> {
    let ch = channels.max(1);
    let frames = interleaved.len() / ch;
    let mut out = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(ch) {
        let sum: i64 = frame.iter().map(|&s| i64::from(s >> 16)).sum();
        out.push((sum / ch as i64).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16);
    }
    out
}

/// One-way [`AudioBackend`] implementation for Bot Live Co-Pilot using native
/// `cpal` capture (WASAPI / CoreAudio / ALSA-PipeWire) with automatic fallback
/// to [`SystemAudioBackend`] when `cpal` cannot open a device.
pub struct CpalAudioBackend {
    capture: Option<CpalCaptureHandle>,
    forwarder: Option<tokio::task::JoinHandle<()>>,
    fallback: Option<SystemAudioBackend>,
    state: VoiceDeviceState,
}

impl Default for CpalAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CpalAudioBackend {
    pub fn new() -> Self {
        let state = if probe_cpal_input().available {
            VoiceDeviceState::Healthy
        } else {
            VoiceDeviceState::Degraded {
                reason: "no native cpal microphone device detected".to_string(),
            }
        };
        Self {
            capture: None,
            forwarder: None,
            fallback: None,
            state,
        }
    }

    pub fn stop_capture(&mut self) {
        if let Some(task) = self.forwarder.take() {
            task.abort();
        }
        if let Some(mut handle) = self.capture.take() {
            handle.stop();
        }
        // Dropping `SystemAudioBackend` aborts its capture task and terminates child processes.
        let _ = self.fallback.take();
    }
}

impl Drop for CpalAudioBackend {
    fn drop(&mut self) {
        self.stop_capture();
    }
}

#[async_trait]
impl AudioBackend for CpalAudioBackend {
    async fn start_capture_16k(&mut self) -> RealtimeResult<mpsc::Receiver<Vec<i16>>> {
        self.stop_capture();
        match CpalCaptureHandle::start() {
            Ok((handle, mut chunk_rx)) => {
                let (pcm_tx, pcm_rx) = mpsc::channel::<Vec<i16>>(128);
                let forwarder = tokio::spawn(async move {
                    while let Some(chunk) = chunk_rx.recv().await {
                        if pcm_tx.send(chunk.pcm_16k).await.is_err() {
                            break;
                        }
                    }
                });
                self.capture = Some(handle);
                self.forwarder = Some(forwarder);
                self.state = VoiceDeviceState::Healthy;
                Ok(pcm_rx)
            }
            Err(err) => {
                warn!(error = %err, "cpal capture unavailable; falling back to SystemAudioBackend");
                let mut fb = SystemAudioBackend::discover();
                let rx = fb.start_capture_16k().await.map_err(|fb_err| {
                    RealtimeError::AudioUnavailable(format!("cpal: {err}; fallback: {fb_err}"))
                })?;
                self.state = fb.device_state();
                self.fallback = Some(fb);
                Ok(rx)
            }
        }
    }

    async fn play_24k(&mut self, key: PlaybackKey, pcm: Vec<i16>) -> RealtimeResult<()> {
        if let Some(fb) = self.fallback.as_mut() {
            return fb.play_24k(key, pcm).await;
        }
        // TTS playback is intentionally disabled in Vibex Phase 2 one-way capture mode.
        let _ = (key, pcm);
        Ok(())
    }

    async fn flush_playback(&mut self) -> RealtimeResult<()> {
        if let Some(fb) = self.fallback.as_mut() {
            return fb.flush_playback().await;
        }
        Ok(())
    }

    fn device_state(&self) -> VoiceDeviceState {
        self.state.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_mix_helpers_preserve_amplitude_and_length() {
        let stereo_f32 = [0.5_f32, 0.5, -0.5, -0.5, 1.0, 0.0];
        let mono = mix_f32_to_mono_i16(&stereo_f32, 2);
        assert_eq!(mono.len(), 3);
        assert!((mono[0] - 16384).abs() <= 1);
        assert!((mono[1] + 16384).abs() <= 1);
        assert!((mono[2] - 16384).abs() <= 1);

        let stereo_i16 = [1000i16, 3000, -2000, -4000];
        assert_eq!(mix_i16_to_mono_i16(&stereo_i16, 2), vec![2000, -3000]);
    }
}
