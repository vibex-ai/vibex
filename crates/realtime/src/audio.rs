//! Audio I/O contract, playback/capture device state, pure-Rust PCM resampling,
//! and time-ranged [`EchoGate`] acoustic echo suppression.

use std::collections::VecDeque;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::error::RealtimeResult;

/// Canonical microphone capture rate (16 kHz mono PCM16LE, 20 ms = 320 samples).
pub const CAPTURE_SAMPLE_RATE_HZ: u32 = 16_000;
/// Canonical speaker playback rate (24 kHz mono PCM16LE).
pub const PLAYBACK_SAMPLE_RATE_HZ: u32 = 24_000;
/// Samples in one 20 ms capture chunk at 16 kHz.
pub const CAPTURE_CHUNK_SAMPLES: usize = 320;

/// Health state of local microphone / speaker streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VoiceDeviceState {
    Healthy,
    Recovering { attempt: u32 },
    Degraded { reason: String },
}

/// Identifies a logical utterance/turn for playback buffer flushing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlaybackKey(pub u64);

/// Optional audio processing seam (future AEC3 / RNNoise hook).
pub trait AudioProcessor: Send + Sync {
    fn process_capture_16k(&mut self, samples: &mut [i16], now_ms: i64);
    fn observe_playback_24k(&mut self, samples: &[i16], now_ms: i64);
    fn flush_playback(&mut self);
}

/// Platform-neutral audio capture & playback contract.
#[async_trait]
pub trait AudioBackend: Send + Sync {
    async fn start_capture_16k(&mut self) -> RealtimeResult<mpsc::Receiver<Vec<i16>>>;
    async fn play_24k(&mut self, key: PlaybackKey, pcm: Vec<i16>) -> RealtimeResult<()>;
    async fn flush_playback(&mut self) -> RealtimeResult<()>;
    fn device_state(&self) -> VoiceDeviceState;
}

/// Deterministic no-op [`AudioBackend`] for offline tests, headless checks, and silent mode.
#[derive(Debug, Default)]
pub struct NullAudioBackend {
    pub flushed_count: usize,
    pub played_samples: usize,
}

#[async_trait]
impl AudioBackend for NullAudioBackend {
    async fn start_capture_16k(&mut self) -> RealtimeResult<mpsc::Receiver<Vec<i16>>> {
        let (_tx, rx) = mpsc::channel(16);
        Ok(rx)
    }

    async fn play_24k(&mut self, _key: PlaybackKey, pcm: Vec<i16>) -> RealtimeResult<()> {
        self.played_samples += pcm.len();
        Ok(())
    }

    async fn flush_playback(&mut self) -> RealtimeResult<()> {
        self.flushed_count += 1;
        Ok(())
    }

    fn device_state(&self) -> VoiceDeviceState {
        VoiceDeviceState::Degraded {
            reason: "null audio backend active (text/visual mode)".to_string(),
        }
    }
}

/// Configuration for [`EchoGate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EchoGateConfig {
    /// Acoustic reverberation tail after speaker playback ends (default 150 ms).
    pub echo_tail_ms: i64,
    /// Required near-end microphone power ratio above speaker power to break through
    /// during active TTS playback (default `2.25` ≈ `1.5×` RMS).
    pub barge_in_power_ratio: f64,
    /// Minimum normalized mic RMS floor required to consider near-end speech active.
    pub min_voice_rms: f64,
    /// Duration to keep the mic gate open after voice breaks through (default 400 ms).
    pub voice_hold_ms: i64,
}

impl Default for EchoGateConfig {
    fn default() -> Self {
        Self {
            echo_tail_ms: 150,
            barge_in_power_ratio: 2.25,
            min_voice_rms: 0.015,
            voice_hold_ms: 400,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PlaybackSpan {
    start_ms: i64,
    end_ms: i64,
    power: f64,
}

/// Decision returned by [`EchoGate::evaluate_mic_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EchoGateDecision {
    /// Whether the capture chunk should be forwarded to the Live Cortex / VAD.
    pub forward_audio: bool,
    /// True when near-end speech broke through active speaker playback (barge-in).
    pub barge_in_detected: bool,
    /// True while speaker audio (or its acoustic tail) is currently active.
    pub speaker_active: bool,
    pub mic_rms: f64,
    pub speaker_rms: f64,
}

/// Time-ranged acoustic echo gate preventing loudspeaker self-interruption while
/// preserving responsive human barge-in.
#[derive(Debug)]
pub struct EchoGate {
    config: EchoGateConfig,
    playback_spans: VecDeque<PlaybackSpan>,
    playback_cursor_ms: i64,
    voice_hold_until_ms: Option<i64>,
}

impl Default for EchoGate {
    fn default() -> Self {
        Self::new(EchoGateConfig::default())
    }
}

impl EchoGate {
    pub fn new(config: EchoGateConfig) -> Self {
        Self {
            config,
            playback_spans: VecDeque::new(),
            playback_cursor_ms: 0,
            voice_hold_until_ms: None,
        }
    }

    /// Records a queued/playing speaker chunk (`sample_rate_hz`, typically 24 kHz).
    pub fn record_playback_chunk(&mut self, pcm: &[i16], sample_rate_hz: u32, now_ms: i64) {
        if pcm.is_empty() || sample_rate_hz == 0 {
            return;
        }
        let duration_ms = ((pcm.len() as u64 * 1_000) / u64::from(sample_rate_hz)).max(1) as i64;
        let start_ms = self.playback_cursor_ms.max(now_ms);
        let end_ms = start_ms + duration_ms;
        self.playback_cursor_ms = end_ms;
        let power = pcm16_mean_square_power(pcm);
        self.playback_spans.push_back(PlaybackSpan {
            start_ms,
            end_ms,
            power,
        });
        self.prune_expired(now_ms);
    }

    /// Immediately clears all queued/in-flight playback spans (e.g. on barge-in flush).
    pub fn flush_playback(&mut self) {
        self.playback_spans.clear();
        self.playback_cursor_ms = 0;
    }

    /// Evaluates one microphone chunk at `now_ms` and returns whether it should be
    /// forwarded upstream or gated as loudspeaker echo.
    pub fn evaluate_mic_frame(&mut self, mic_pcm: &[i16], now_ms: i64) -> EchoGateDecision {
        self.prune_expired(now_ms);
        let mic_power = pcm16_mean_square_power(mic_pcm);
        let mic_rms = mic_power.sqrt();

        let speaker_power = self.active_speaker_power(now_ms);
        let speaker_active = speaker_power.is_some();
        let speaker_rms = speaker_power.unwrap_or(0.0).sqrt();

        if !speaker_active {
            if mic_rms >= self.config.min_voice_rms {
                self.voice_hold_until_ms = Some(now_ms + self.config.voice_hold_ms);
            }
            return EchoGateDecision {
                forward_audio: true,
                barge_in_detected: false,
                speaker_active: false,
                mic_rms,
                speaker_rms: 0.0,
            };
        }

        let spk_pwr = speaker_power.unwrap_or(0.0);
        let min_voice_pwr = self.config.min_voice_rms * self.config.min_voice_rms;
        let exceeds_margin =
            mic_power >= min_voice_pwr && mic_power >= spk_pwr * self.config.barge_in_power_ratio;

        if exceeds_margin {
            self.voice_hold_until_ms = Some(now_ms + self.config.voice_hold_ms);
            return EchoGateDecision {
                forward_audio: true,
                barge_in_detected: true,
                speaker_active: true,
                mic_rms,
                speaker_rms,
            };
        }

        let within_hold = self
            .voice_hold_until_ms
            .is_some_and(|until| now_ms <= until);
        EchoGateDecision {
            forward_audio: within_hold,
            barge_in_detected: false,
            speaker_active: true,
            mic_rms,
            speaker_rms,
        }
    }

    fn active_speaker_power(&self, now_ms: i64) -> Option<f64> {
        let mut max_power: Option<f64> = None;
        for span in &self.playback_spans {
            if now_ms >= span.start_ms && now_ms <= span.end_ms + self.config.echo_tail_ms {
                max_power = Some(match max_power {
                    Some(prev) => prev.max(span.power),
                    None => span.power,
                });
            }
        }
        max_power
    }

    fn prune_expired(&mut self, now_ms: i64) {
        while let Some(front) = self.playback_spans.front() {
            if now_ms > front.end_ms + self.config.echo_tail_ms {
                self.playback_spans.pop_front();
            } else {
                break;
            }
        }
    }
}

impl AudioProcessor for EchoGate {
    fn process_capture_16k(&mut self, samples: &mut [i16], now_ms: i64) {
        let decision = self.evaluate_mic_frame(samples, now_ms);
        if !decision.forward_audio {
            samples.fill(0);
        }
    }

    fn observe_playback_24k(&mut self, samples: &[i16], now_ms: i64) {
        self.record_playback_chunk(samples, PLAYBACK_SAMPLE_RATE_HZ, now_ms);
    }

    fn flush_playback(&mut self) {
        EchoGate::flush_playback(self);
    }
}

/// Normalized mean-square power (`0.0..=1.0`) of mono PCM16 samples.
pub fn pcm16_mean_square_power(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / 32_768.0;
            norm * norm
        })
        .sum();
    sum / samples.len() as f64
}

/// Normalized RMS amplitude (`0.0..=1.0`) of mono PCM16 samples.
pub fn pcm16_rms(samples: &[i16]) -> f64 {
    pcm16_mean_square_power(samples).sqrt()
}

/// Lightweight linear mono PCM16 resampler (e.g. 48 kHz -> 16 kHz capture or 24 kHz -> 48 kHz playback).
pub fn resample_pcm16_mono(input: &[i16], from_hz: u32, to_hz: u32) -> Vec<i16> {
    if input.is_empty() || from_hz == 0 || to_hz == 0 {
        return Vec::new();
    }
    if from_hz == to_hz {
        return input.to_vec();
    }
    let out_len = ((input.len() as u64 * u64::from(to_hz)) / u64::from(from_hz)).max(1) as usize;
    let mut out = Vec::with_capacity(out_len);
    let ratio = f64::from(from_hz) / f64::from(to_hz);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = (src_pos.floor() as usize).min(input.len() - 1);
        let next = (idx + 1).min(input.len() - 1);
        let frac = src_pos - idx as f64;
        let sample = f64::from(input[idx]) * (1.0 - frac) + f64::from(input[next]) * frac;
        out.push(
            sample
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16,
        );
    }
    out
}

/// Encodes mono PCM16LE samples into a standard RIFF/WAV container in memory.
pub fn encode_pcm16_wav(samples: &[i16], sample_rate_hz: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // Mono
    wav.extend_from_slice(&sample_rate_hz.to_le_bytes());
    wav.extend_from_slice(&(sample_rate_hz * 2).to_le_bytes()); // Byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // Block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// Decodes an in-memory RIFF/WAVE PCM16LE buffer (mono or stereo) into
/// canonical 24 kHz mono PCM16 samples suitable for [`LiveCortexEvent::AudioOut24k`].
pub fn decode_pcm16_wav_to_24k(wav: &[u8]) -> Option<Vec<i16>> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut audio_format: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut pcm_bytes: Option<&[u8]> = None;

    while offset + 8 <= wav.len() {
        let chunk_id = &wav[offset..offset + 4];
        let chunk_len = u32::from_le_bytes([
            wav[offset + 4],
            wav[offset + 5],
            wav[offset + 6],
            wav[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
        let data_end = data_start.saturating_add(chunk_len).min(wav.len());
        if chunk_id == b"fmt " && data_end.saturating_sub(data_start) >= 16 {
            let f = &wav[data_start..data_end];
            audio_format = Some(u16::from_le_bytes([f[0], f[1]]));
            channels = Some(u16::from_le_bytes([f[2], f[3]]));
            sample_rate = Some(u32::from_le_bytes([f[4], f[5], f[6], f[7]]));
            bits_per_sample = Some(u16::from_le_bytes([f[14], f[15]]));
        } else if chunk_id == b"data" {
            pcm_bytes = Some(&wav[data_start..data_end]);
            break;
        }
        // RIFF chunks are word-aligned (padded to even byte boundary).
        let padded = chunk_len.saturating_add(chunk_len & 1);
        offset = data_start.saturating_add(padded);
    }

    let (1, Some(ch @ (1 | 2)), Some(hz), Some(16), Some(raw)) = (
        audio_format?,
        channels,
        sample_rate,
        bits_per_sample,
        pcm_bytes,
    ) else {
        return None;
    };
    if hz == 0 || raw.len() < 2 {
        return None;
    }

    let mono: Vec<i16> = if ch == 1 {
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| i16::from_le_bytes(pair))
            .collect()
    } else {
        raw.as_chunks::<4>()
            .0
            .iter()
            .map(|&quad| {
                let l = i32::from(i16::from_le_bytes([quad[0], quad[1]]));
                let r = i32::from(i16::from_le_bytes([quad[2], quad[3]]));
                ((l + r) / 2) as i16
            })
            .collect()
    };

    if mono.is_empty() {
        return None;
    }
    Some(resample_pcm16_mono(&mono, hz, PLAYBACK_SAMPLE_RATE_HZ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: i16, samples: usize) -> Vec<i16> {
        vec![amplitude; samples]
    }

    #[test]
    fn echo_gate_suppresses_echo_and_allows_loud_human_barge_in_with_hold_and_tail() {
        let mut gate = EchoGate::new(EchoGateConfig::default());

        // Speaker plays 100 ms of 24 kHz audio at amplitude 4000 starting at t=1000 ms.
        gate.record_playback_chunk(&tone(4_000, 2_400), 24_000, 1_000);

        // During playback (t=1050 ms): quiet echo at amplitude 3500 is suppressed.
        let echo = gate.evaluate_mic_frame(&tone(3_500, 320), 1_050);
        assert!(echo.speaker_active);
        assert!(!echo.forward_audio);
        assert!(!echo.barge_in_detected);

        // Inside 150 ms echo tail (t=1200 ms, playback ended at 1100 ms): still gated.
        let tail_echo = gate.evaluate_mic_frame(&tone(3_500, 320), 1_200);
        assert!(tail_echo.speaker_active);
        assert!(!tail_echo.forward_audio);

        // Human speaks loudly during tail (amplitude 7000 > 1.5x 4000 = 6000): barge-in!
        let barge = gate.evaluate_mic_frame(&tone(7_000, 320), 1_220);
        assert!(barge.forward_audio);
        assert!(barge.barge_in_detected);

        // Within 400 ms voice hold window (t=1500 ms), quieter trailing syllables pass even if speaker resumes.
        gate.record_playback_chunk(&tone(4_000, 2_400), 24_000, 1_450);
        let held = gate.evaluate_mic_frame(&tone(1_000, 320), 1_500);
        assert!(held.speaker_active);
        assert!(held.forward_audio);
        assert!(!held.barge_in_detected);

        // After echo tail expires (t=2000 ms), speaker is inactive and mic passes freely.
        let clear = gate.evaluate_mic_frame(&tone(500, 320), 2_000);
        assert!(!clear.speaker_active);
        assert!(clear.forward_audio);
    }

    #[test]
    fn resample_and_wav_header_are_valid() {
        let down = resample_pcm16_mono(&tone(1_000, 960), 48_000, 16_000);
        assert_eq!(down.len(), 320);
        assert_eq!(down[0], 1_000);

        let wav = encode_pcm16_wav(&down, 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 320 * 2);

        let decoded_24k = decode_pcm16_wav_to_24k(&wav).expect("valid wav decoded");
        assert_eq!(decoded_24k.len(), 480);
        assert_eq!(decoded_24k[0], 1_000);
        assert!(decode_pcm16_wav_to_24k(b"not-a-wav").is_none());
    }
}
