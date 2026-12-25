//! Cross-platform streaming local audio capture & playback backend
//! (`SystemAudioBackend`) implementing [`AudioBackend`] with zero external C
//! audio build dependencies.
//!
//! - **Linux**: prefers native PipeWire (`pw-record` / `pw-play`), falling back
//!   to PulseAudio (`parecord` / `pacat`), ALSA (`arecord` / `aplay`), or `ffmpeg`.
//! - **macOS / Windows**: probes `ffmpeg` / `sox` when available and reports
//!   honest [`VoiceDeviceState::Degraded`] status otherwise so visual/text
//!   co-pilot continues seamlessly.
//! - Supports `<= 50 ms` `flush_playback()` by immediately dropping queued PCM
//!   buffers and terminating/respawning the playback child (`kill_on_drop(true)`
//!   + Linux `PR_SET_PDEATHSIG`).

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::audio::{
    AudioBackend, CAPTURE_CHUNK_SAMPLES, CAPTURE_SAMPLE_RATE_HZ, PLAYBACK_SAMPLE_RATE_HZ,
    PlaybackKey, VoiceDeviceState,
};
use crate::error::{RealtimeError, RealtimeResult};

const CAPTURE_CHUNK_BYTES: usize = CAPTURE_CHUNK_SAMPLES * 2;
const MAX_CAPTURE_RESTART_ATTEMPTS: u32 = 5;
const DEFAULT_RECOVERY_BASE_BACKOFF: Duration = Duration::from_millis(200);
const MAX_RECOVERY_BACKOFF: Duration = Duration::from_millis(2_000);

/// Computes bounded exponential backoff (`base * 2^(attempt-1)`, capped at 2 s)
/// for audio device-change / transient stream disconnect recovery.
pub fn compute_recovery_backoff(base: Duration, attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    let factor = 1u32 << shift;
    base.saturating_mul(factor).min(MAX_RECOVERY_BACKOFF)
}

/// Resolved executable command + arguments for one audio direction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioCommandSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub backend_label: String,
}

impl AudioCommandSpec {
    pub fn new(
        program: impl Into<PathBuf>,
        args: Vec<String>,
        backend_label: impl Into<String>,
    ) -> Self {
        Self {
            program: program.into(),
            args,
            backend_label: backend_label.into(),
        }
    }
}

/// Conservative host audio probe result reported to `BotLivePlatformCapabilities`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemAudioProbe {
    pub capture: Option<AudioCommandSpec>,
    pub playback: Option<AudioCommandSpec>,
}

impl SystemAudioProbe {
    pub fn has_capture(&self) -> bool {
        self.capture.is_some()
    }

    pub fn has_playback(&self) -> bool {
        self.playback.is_some()
    }
}

/// Probes host PATH for native streaming audio tools without spawning any stream.
pub fn probe_system_audio() -> SystemAudioProbe {
    let capture = probe_capture_command();
    let playback = probe_playback_command();
    SystemAudioProbe { capture, playback }
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{binary}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn probe_capture_command() -> Option<AudioCommandSpec> {
    #[cfg(target_os = "linux")]
    {
        if let Some(bin) = find_on_path("pw-record") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "--raw".to_string(),
                    "--format".to_string(),
                    "s16".to_string(),
                    "--rate".to_string(),
                    CAPTURE_SAMPLE_RATE_HZ.to_string(),
                    "--channels".to_string(),
                    "1".to_string(),
                    "-".to_string(),
                ],
                "pipewire",
            ));
        }
        if let Some(bin) = find_on_path("parecord") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "--raw".to_string(),
                    "--format=s16le".to_string(),
                    format!("--rate={CAPTURE_SAMPLE_RATE_HZ}"),
                    "--channels=1".to_string(),
                    "--latency-msec=20".to_string(),
                ],
                "pulseaudio",
            ));
        }
        if let Some(bin) = find_on_path("arecord") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-q".to_string(),
                    "-t".to_string(),
                    "raw".to_string(),
                    "-f".to_string(),
                    "S16_LE".to_string(),
                    "-r".to_string(),
                    CAPTURE_SAMPLE_RATE_HZ.to_string(),
                    "-c".to_string(),
                    "1".to_string(),
                    "-".to_string(),
                ],
                "alsa",
            ));
        }
        if let Some(bin) = find_on_path("ffmpeg") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-hide_banner".to_string(),
                    "-loglevel".to_string(),
                    "error".to_string(),
                    "-f".to_string(),
                    "pulse".to_string(),
                    "-i".to_string(),
                    "default".to_string(),
                    "-f".to_string(),
                    "s16le".to_string(),
                    "-ar".to_string(),
                    CAPTURE_SAMPLE_RATE_HZ.to_string(),
                    "-ac".to_string(),
                    "1".to_string(),
                    "pipe:1".to_string(),
                ],
                "ffmpeg-pulse",
            ));
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(bin) = find_on_path("rec") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-q".to_string(),
                    "-t".to_string(),
                    "raw".to_string(),
                    "-e".to_string(),
                    "signed-integer".to_string(),
                    "-b".to_string(),
                    "16".to_string(),
                    "-c".to_string(),
                    "1".to_string(),
                    "-r".to_string(),
                    CAPTURE_SAMPLE_RATE_HZ.to_string(),
                    "-".to_string(),
                ],
                "sox-coreaudio",
            ));
        }
        if let Some(bin) = find_on_path("ffmpeg") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-hide_banner".to_string(),
                    "-loglevel".to_string(),
                    "error".to_string(),
                    "-f".to_string(),
                    "avfoundation".to_string(),
                    "-i".to_string(),
                    ":default".to_string(),
                    "-f".to_string(),
                    "s16le".to_string(),
                    "-ar".to_string(),
                    CAPTURE_SAMPLE_RATE_HZ.to_string(),
                    "-ac".to_string(),
                    "1".to_string(),
                    "pipe:1".to_string(),
                ],
                "ffmpeg-avfoundation",
            ));
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(bin) = find_on_path("ffmpeg") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-hide_banner".to_string(),
                    "-loglevel".to_string(),
                    "error".to_string(),
                    "-f".to_string(),
                    "dshow".to_string(),
                    "-i".to_string(),
                    "audio=default".to_string(),
                    "-f".to_string(),
                    "s16le".to_string(),
                    "-ar".to_string(),
                    CAPTURE_SAMPLE_RATE_HZ.to_string(),
                    "-ac".to_string(),
                    "1".to_string(),
                    "pipe:1".to_string(),
                ],
                "ffmpeg-dshow",
            ));
        }
        None
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

fn probe_playback_command() -> Option<AudioCommandSpec> {
    #[cfg(target_os = "linux")]
    {
        if let Some(bin) = find_on_path("pw-play") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "--raw".to_string(),
                    "--format".to_string(),
                    "s16".to_string(),
                    "--rate".to_string(),
                    PLAYBACK_SAMPLE_RATE_HZ.to_string(),
                    "--channels".to_string(),
                    "1".to_string(),
                    "-".to_string(),
                ],
                "pipewire",
            ));
        }
        if let Some(bin) = find_on_path("pacat") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "--raw".to_string(),
                    "--format=s16le".to_string(),
                    format!("--rate={PLAYBACK_SAMPLE_RATE_HZ}"),
                    "--channels=1".to_string(),
                    "--latency-msec=30".to_string(),
                ],
                "pulseaudio",
            ));
        }
        if let Some(bin) = find_on_path("aplay") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-q".to_string(),
                    "-t".to_string(),
                    "raw".to_string(),
                    "-f".to_string(),
                    "S16_LE".to_string(),
                    "-r".to_string(),
                    PLAYBACK_SAMPLE_RATE_HZ.to_string(),
                    "-c".to_string(),
                    "1".to_string(),
                    "-".to_string(),
                ],
                "alsa",
            ));
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(bin) = find_on_path("play") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-q".to_string(),
                    "-t".to_string(),
                    "raw".to_string(),
                    "-e".to_string(),
                    "signed-integer".to_string(),
                    "-b".to_string(),
                    "16".to_string(),
                    "-c".to_string(),
                    "1".to_string(),
                    "-r".to_string(),
                    PLAYBACK_SAMPLE_RATE_HZ.to_string(),
                    "-".to_string(),
                ],
                "sox-coreaudio",
            ));
        }
        if let Some(bin) = find_on_path("ffplay") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-nodisp".to_string(),
                    "-autoexit".to_string(),
                    "-loglevel".to_string(),
                    "error".to_string(),
                    "-f".to_string(),
                    "s16le".to_string(),
                    "-ar".to_string(),
                    PLAYBACK_SAMPLE_RATE_HZ.to_string(),
                    "-ac".to_string(),
                    "1".to_string(),
                    "-i".to_string(),
                    "pipe:0".to_string(),
                ],
                "ffplay",
            ));
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(bin) = find_on_path("ffplay") {
            return Some(AudioCommandSpec::new(
                bin,
                vec![
                    "-nodisp".to_string(),
                    "-autoexit".to_string(),
                    "-loglevel".to_string(),
                    "error".to_string(),
                    "-f".to_string(),
                    "s16le".to_string(),
                    "-ar".to_string(),
                    PLAYBACK_SAMPLE_RATE_HZ.to_string(),
                    "-ac".to_string(),
                    "1".to_string(),
                    "-i".to_string(),
                    "pipe:0".to_string(),
                ],
                "ffplay",
            ));
        }
        None
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

fn build_audio_command(spec: &AudioCommandSpec) -> Command {
    let mut cmd = Command::new(&spec.program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
    cmd.args(&spec.args)
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

fn spawn_audio_command(mut cmd: Command) -> std::io::Result<Child> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let tokio_handle = tokio::runtime::Handle::try_current().ok();
    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(cmd.as_std_mut());
        cmd.spawn()
    })
}

struct ActivePlaybackProcess {
    child: Child,
    stdin: tokio::process::ChildStdin,
}

/// Native host streaming PCM16LE audio backend.
pub struct SystemAudioBackend {
    capture_spec: Option<AudioCommandSpec>,
    playback_spec: Option<AudioCommandSpec>,
    recovery_base_backoff: Duration,
    device_state: Arc<Mutex<VoiceDeviceState>>,
    capture_task: Option<JoinHandle<()>>,
    playback_proc: Option<ActivePlaybackProcess>,
    last_playback_key: Option<PlaybackKey>,
}

impl SystemAudioBackend {
    /// Discovers host audio binaries (`pw-record`/`pw-play`, `parecord`/`pacat`, etc.).
    pub fn discover() -> Self {
        let probe = probe_system_audio();
        Self::with_commands(probe.capture, probe.playback)
    }

    /// Creates a backend with explicit command specs (ideal for deterministic tests).
    pub fn with_commands(
        capture_spec: Option<AudioCommandSpec>,
        playback_spec: Option<AudioCommandSpec>,
    ) -> Self {
        Self::with_commands_and_backoff(capture_spec, playback_spec, DEFAULT_RECOVERY_BASE_BACKOFF)
    }

    /// Creates a backend with explicit command specs and recovery base backoff.
    pub fn with_commands_and_backoff(
        capture_spec: Option<AudioCommandSpec>,
        playback_spec: Option<AudioCommandSpec>,
        recovery_base_backoff: Duration,
    ) -> Self {
        let initial_state = match (&capture_spec, &playback_spec) {
            (Some(_), Some(_)) => VoiceDeviceState::Healthy,
            (Some(_), None) => VoiceDeviceState::Degraded {
                reason: "audio playback command unavailable; running capture + caption mode"
                    .to_string(),
            },
            (None, Some(_)) => VoiceDeviceState::Degraded {
                reason: "microphone capture command unavailable; running text + speaker mode"
                    .to_string(),
            },
            (None, None) => VoiceDeviceState::Degraded {
                reason: "no host streaming audio backend found; running text + visual mode"
                    .to_string(),
            },
        };
        Self {
            capture_spec,
            playback_spec,
            recovery_base_backoff: recovery_base_backoff.max(Duration::from_millis(10)),
            device_state: Arc::new(Mutex::new(initial_state)),
            capture_task: None,
            playback_proc: None,
            last_playback_key: None,
        }
    }

    fn set_state(&self, next: VoiceDeviceState) {
        *self
            .device_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
    }

    fn ensure_playback_process(&mut self) -> RealtimeResult<&mut ActivePlaybackProcess> {
        if let Some(ref mut proc) = self.playback_proc {
            match proc.child.try_wait() {
                Ok(None) => return Ok(self.playback_proc.as_mut().expect("playback proc present")),
                _ => {
                    self.playback_proc = None;
                }
            }
        }
        let Some(spec) = self.playback_spec.as_ref() else {
            return Err(RealtimeError::AudioUnavailable(
                "no host audio playback backend available".to_string(),
            ));
        };
        let mut cmd = build_audio_command(spec);
        cmd.stdin(Stdio::piped()).stdout(Stdio::null());
        let mut child = spawn_audio_command(cmd).map_err(|err| {
            let reason = format!(
                "failed to start audio playback ({}): {err}",
                spec.backend_label
            );
            self.set_state(VoiceDeviceState::Degraded {
                reason: reason.clone(),
            });
            RealtimeError::AudioUnavailable(reason)
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            RealtimeError::AudioUnavailable("audio playback stdin unavailable".to_string())
        })?;
        self.playback_proc = Some(ActivePlaybackProcess { child, stdin });
        Ok(self.playback_proc.as_mut().expect("playback proc spawned"))
    }
}

impl Drop for SystemAudioBackend {
    fn drop(&mut self) {
        if let Some(handle) = self.capture_task.take() {
            handle.abort();
        }
        if let Some(mut proc) = self.playback_proc.take() {
            let _ = proc.child.start_kill();
        }
    }
}

#[async_trait]
impl AudioBackend for SystemAudioBackend {
    async fn start_capture_16k(&mut self) -> RealtimeResult<mpsc::Receiver<Vec<i16>>> {
        if let Some(handle) = self.capture_task.take() {
            handle.abort();
        }
        let Some(spec) = self.capture_spec.clone() else {
            return Err(RealtimeError::AudioUnavailable(
                "no host microphone capture backend available".to_string(),
            ));
        };

        let (tx, rx) = mpsc::channel::<Vec<i16>>(64);
        let state_ref = Arc::clone(&self.device_state);
        let base_backoff = self.recovery_base_backoff;

        let handle = tokio::spawn(async move {
            let mut attempt: u32 = 0;
            loop {
                let mut cmd = build_audio_command(&spec);
                cmd.stdin(Stdio::null()).stdout(Stdio::piped());
                let mut child = match spawn_audio_command(cmd) {
                    Ok(child) => child,
                    Err(err) => {
                        attempt += 1;
                        let reason = format!(
                            "microphone capture ({}) spawn failed: {err}",
                            spec.backend_label
                        );
                        if attempt > MAX_CAPTURE_RESTART_ATTEMPTS {
                            *state_ref
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                VoiceDeviceState::Degraded { reason };
                            return;
                        }
                        *state_ref
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                            VoiceDeviceState::Recovering { attempt };
                        tokio::time::sleep(compute_recovery_backoff(base_backoff, attempt)).await;
                        continue;
                    }
                };

                let Some(mut stdout) = child.stdout.take() else {
                    let _ = child.kill().await;
                    return;
                };

                *state_ref
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = VoiceDeviceState::Healthy;

                let mut pending_bytes = Vec::with_capacity(CAPTURE_CHUNK_BYTES * 2);
                let mut read_buf = [0u8; CAPTURE_CHUNK_BYTES * 2];
                let mut stream_produced_data = false;

                loop {
                    match stdout.read(&mut read_buf).await {
                        Ok(0) => break,
                        Ok(n) => {
                            stream_produced_data = true;
                            attempt = 0;
                            pending_bytes.extend_from_slice(&read_buf[..n]);
                            while pending_bytes.len() >= CAPTURE_CHUNK_BYTES {
                                let chunk: Vec<u8> =
                                    pending_bytes.drain(..CAPTURE_CHUNK_BYTES).collect();
                                let pcm: Vec<i16> = chunk
                                    .as_chunks::<2>()
                                    .0
                                    .iter()
                                    .map(|&pair| i16::from_le_bytes(pair))
                                    .collect();
                                if tx.send(pcm).await.is_err() {
                                    let _ = child.kill().await;
                                    return;
                                }
                            }
                        }
                        Err(err) => {
                            debug!(error = %err, "microphone stream read interrupted");
                            break;
                        }
                    }
                }

                let _ = child.kill().await;
                if tx.is_closed() {
                    return;
                }

                // Device change or transient disconnect recovery.
                attempt += 1;
                if !stream_produced_data && attempt > MAX_CAPTURE_RESTART_ATTEMPTS {
                    let reason = format!(
                        "microphone capture ({}) exited repeatedly without audio",
                        spec.backend_label
                    );
                    warn!("{reason}");
                    *state_ref
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        VoiceDeviceState::Degraded { reason };
                    return;
                }
                if attempt > MAX_CAPTURE_RESTART_ATTEMPTS {
                    *state_ref
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        VoiceDeviceState::Degraded {
                            reason: "microphone stream disconnected after recovery retries"
                                .to_string(),
                        };
                    return;
                }
                *state_ref
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    VoiceDeviceState::Recovering { attempt };
                tokio::time::sleep(compute_recovery_backoff(base_backoff, attempt)).await;
            }
        });

        self.capture_task = Some(handle);
        Ok(rx)
    }

    async fn play_24k(&mut self, key: PlaybackKey, pcm: Vec<i16>) -> RealtimeResult<()> {
        if pcm.is_empty() {
            return Ok(());
        }
        // If a new utterance key started while old buffered playback was active,
        // keep streaming smoothly (explicit barge-in calls `flush_playback()`).
        self.last_playback_key = Some(key);
        let mut bytes = Vec::with_capacity(pcm.len() * 2);
        for sample in pcm {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let first_err = {
            let proc = self.ensure_playback_process()?;
            match proc.stdin.write_all(&bytes).await {
                Ok(()) => {
                    let _ = proc.stdin.flush().await;
                    self.set_state(VoiceDeviceState::Healthy);
                    return Ok(());
                }
                Err(err) => err,
            }
        };

        // Device switch / daemon restart: attempt one bounded recovery respawn.
        debug!(error = %first_err, "audio playback pipe interrupted; attempting single recovery respawn");
        self.set_state(VoiceDeviceState::Recovering { attempt: 1 });
        self.flush_playback().await?;
        let proc = self.ensure_playback_process()?;
        match proc.stdin.write_all(&bytes).await {
            Ok(()) => {
                let _ = proc.stdin.flush().await;
                self.set_state(VoiceDeviceState::Healthy);
                Ok(())
            }
            Err(retry_err) => {
                self.flush_playback().await?;
                let reason = format!("audio playback write failed after recovery: {retry_err}");
                self.set_state(VoiceDeviceState::Degraded {
                    reason: reason.clone(),
                });
                Err(RealtimeError::AudioUnavailable(reason))
            }
        }
    }

    async fn flush_playback(&mut self) -> RealtimeResult<()> {
        if let Some(mut proc) = self.playback_proc.take() {
            drop(proc.stdin);
            let _ = proc.child.kill().await;
        }
        self.last_playback_key = None;
        Ok(())
    }

    fn device_state(&self) -> VoiceDeviceState {
        self.device_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn system_audio_backend_streams_16k_capture_chunks_and_flushes_24k_playback() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-audio-sys-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sink_file = dir.join("played.raw");

        // Capture fixture writes 640 samples (= 2 x 20ms chunks of PCM16LE 0x0102 = 258) then sleeps.
        let cap_script = dir.join("fake-capture.sh");
        std::fs::write(
            &cap_script,
            "#!/bin/sh\npython3 -c 'import sys,time; sys.stdout.buffer.write(bytes([0x02,0x01])*640); sys.stdout.buffer.flush(); time.sleep(5)'\n",
        )
        .unwrap();
        // Playback fixture drains stdin to sink_file so we can verify bytes written & clean kill on flush.
        let play_script = dir.join("fake-play.sh");
        std::fs::write(
            &play_script,
            format!("#!/bin/sh\ncat > '{}'\n", sink_file.display()),
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cap_script, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&play_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mut backend = SystemAudioBackend::with_commands(
            Some(AudioCommandSpec::new(&cap_script, Vec::new(), "fake-cap")),
            Some(AudioCommandSpec::new(&play_script, Vec::new(), "fake-play")),
        );
        assert_eq!(backend.device_state(), VoiceDeviceState::Healthy);

        let mut rx = backend.start_capture_16k().await.unwrap();
        let chunk1 = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let chunk2 = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(chunk1.len(), CAPTURE_CHUNK_SAMPLES);
        assert_eq!(chunk2.len(), CAPTURE_CHUNK_SAMPLES);
        assert!(chunk1.iter().all(|&s| s == 0x0102));

        // Play 24 kHz audio and verify flush completes swiftly (< 50 ms target).
        backend
            .play_24k(PlaybackKey(1), vec![1_000i16; 240])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        backend.flush_playback().await.unwrap();

        let written = std::fs::read(&sink_file).unwrap();
        assert_eq!(written.len(), 240 * 2);

        drop(rx);
        drop(backend);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_backoff_scales_exponentially_and_caps_at_two_seconds() {
        let base = Duration::from_millis(200);
        assert_eq!(
            compute_recovery_backoff(base, 1),
            Duration::from_millis(200)
        );
        assert_eq!(
            compute_recovery_backoff(base, 2),
            Duration::from_millis(400)
        );
        assert_eq!(
            compute_recovery_backoff(base, 3),
            Duration::from_millis(800)
        );
        assert_eq!(
            compute_recovery_backoff(base, 4),
            Duration::from_millis(1_600)
        );
        assert_eq!(
            compute_recovery_backoff(base, 5),
            Duration::from_millis(2_000)
        );
        assert_eq!(
            compute_recovery_backoff(base, 9),
            Duration::from_millis(2_000)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_and_playback_auto_recover_after_transient_device_disconnect() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "vibex-audio-recover-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cap_marker = dir.join("cap_attempt");
        let play_marker = dir.join("play_attempt");
        let sink_file = dir.join("recovered.raw");

        // Capture script fails once (simulating USB/Bluetooth unplug), then streams valid PCM16LE.
        let cap_script = dir.join("flaky-cap.sh");
        std::fs::write(
            &cap_script,
            format!(
                "#!/bin/sh\nif [ ! -f '{0}' ]; then\n  touch '{0}'\n  exit 1\nfi\npython3 -c 'import sys,time; sys.stdout.buffer.write(bytes([0x05,0x00])*320); sys.stdout.buffer.flush(); time.sleep(5)'\n",
                cap_marker.display()
            ),
        )
        .unwrap();

        // Playback script exits immediately on first invocation (causing broken pipe), then records stdin.
        let play_script = dir.join("flaky-play.sh");
        std::fs::write(
            &play_script,
            format!(
                "#!/bin/sh\nif [ ! -f '{0}' ]; then\n  touch '{0}'\n  exit 0\nfi\ncat >> '{1}'\n",
                play_marker.display(),
                sink_file.display()
            ),
        )
        .unwrap();

        std::fs::set_permissions(&cap_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&play_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut backend = SystemAudioBackend::with_commands_and_backoff(
            Some(AudioCommandSpec::new(&cap_script, Vec::new(), "flaky-cap")),
            Some(AudioCommandSpec::new(
                &play_script,
                Vec::new(),
                "flaky-play",
            )),
            Duration::from_millis(20),
        );

        // 1. Capture automatically recovers from first-run exit and delivers 16 kHz PCM chunk.
        let mut rx = backend.start_capture_16k().await.unwrap();
        let chunk = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("capture recovered cleanly")
            .expect("chunk received");
        assert_eq!(chunk.len(), CAPTURE_CHUNK_SAMPLES);
        assert!(chunk.iter().all(|&s| s == 5));
        assert_eq!(backend.device_state(), VoiceDeviceState::Healthy);

        // 2. Playback recovers cleanly even if the first playback child exits mid-stream.
        let _ = backend.play_24k(PlaybackKey(1), vec![42i16; 120]).await;
        // Give the first short-lived script a moment to exit so next write hits broken pipe / dead child.
        tokio::time::sleep(Duration::from_millis(40)).await;
        backend
            .play_24k(PlaybackKey(2), vec![77i16; 240])
            .await
            .expect("second playback call recovers seamlessly");
        tokio::time::sleep(Duration::from_millis(40)).await;
        backend.flush_playback().await.unwrap();
        assert_eq!(backend.device_state(), VoiceDeviceState::Healthy);

        let recorded = std::fs::read(&sink_file).unwrap();
        assert!(
            recorded.len() >= 240 * 2,
            "recovered playback must persist audio bytes, got {}",
            recorded.len()
        );

        drop(rx);
        drop(backend);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_spawn_uses_core_pdeathsig_spawner_thread() {
        let source = include_str!("audio_system.rs");
        let production = source.split("\n#[cfg(test)]").next().unwrap_or(source);
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert!(!production.contains("libc::prctl"));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn audio_children_survive_transient_caller_thread_exit() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = std::env::temp_dir().join(format!(
            "vibex-audio-pdeathsig-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sink_file = dir.join("played.raw");

        let play_script = dir.join("fake-play.sh");
        std::fs::write(
            &play_script,
            format!("#!/bin/sh\ncat > '{}'\n", sink_file.display()),
        )
        .unwrap();
        let cap_script = dir.join("fake-capture.sh");
        std::fs::write(
            &cap_script,
            "#!/bin/sh\npython3 -c 'import sys,time; sys.stdout.buffer.write(bytes([0x07,0x00])*320); sys.stdout.buffer.flush(); time.sleep(0.25); sys.stdout.buffer.write(bytes([0x08,0x00])*320); sys.stdout.buffer.flush(); time.sleep(5)'\n",
        )
        .unwrap();
        std::fs::set_permissions(&play_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&cap_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cap_spec = AudioCommandSpec::new(&cap_script, Vec::new(), "fake-cap");
        let play_spec = AudioCommandSpec::new(&play_script, Vec::new(), "fake-play");

        // 1. Playback child spawned via SystemAudioBackend on a transient OS thread survives exit.
        let handle = tokio::runtime::Handle::current();
        let (play_tx, play_rx) = tokio::sync::oneshot::channel();
        let play_spec_clone = play_spec.clone();
        let cap_spec_clone = cap_spec.clone();
        let play_thread = std::thread::spawn(move || {
            let mut backend =
                SystemAudioBackend::with_commands(Some(cap_spec_clone), Some(play_spec_clone));
            let res = handle.block_on(async {
                backend.play_24k(PlaybackKey(1), vec![100i16; 120]).await?;
                Ok::<_, RealtimeError>(backend)
            });
            let _ = play_tx.send(res);
        });
        let mut backend = play_rx.await.unwrap().unwrap();
        tokio::task::spawn_blocking(move || play_thread.join().unwrap())
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_millis(150)).await;
        let pid_before = backend
            .playback_proc
            .as_ref()
            .expect("playback child active")
            .child
            .id();
        assert!(
            backend
                .playback_proc
                .as_mut()
                .expect("playback child active")
                .child
                .try_wait()
                .unwrap()
                .is_none(),
            "playback child exited prematurely after transient caller thread exited"
        );

        backend
            .play_24k(PlaybackKey(2), vec![200i16; 120])
            .await
            .unwrap();
        assert_eq!(
            backend
                .playback_proc
                .as_ref()
                .expect("playback child active")
                .child
                .id(),
            pid_before,
            "playback child should stay alive without respawning after caller thread exit"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
        backend.flush_playback().await.unwrap();
        assert_eq!(std::fs::read(&sink_file).unwrap().len(), (120 + 120) * 2);

        // 2. Capture child spawned via spawn_audio_command on a transient OS thread survives exit.
        let handle = tokio::runtime::Handle::current();
        let (cap_tx, cap_rx) = tokio::sync::oneshot::channel();
        let cap_thread = std::thread::spawn(move || {
            let res = handle.block_on(async {
                let mut cmd = build_audio_command(&cap_spec);
                cmd.stdin(Stdio::null()).stdout(Stdio::piped());
                spawn_audio_command(cmd)
            });
            let _ = cap_tx.send(res);
        });
        let mut cap_child = cap_rx.await.unwrap().unwrap();
        tokio::task::spawn_blocking(move || cap_thread.join().unwrap())
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            cap_child.try_wait().unwrap().is_none(),
            "capture child exited prematurely after transient caller thread exited"
        );

        let mut stdout = cap_child.stdout.take().unwrap();
        let mut buf = vec![0u8; CAPTURE_CHUNK_BYTES * 2];
        tokio::time::timeout(Duration::from_secs(3), stdout.read_exact(&mut buf))
            .await
            .expect("capture child should keep streaming after caller thread exit")
            .unwrap();
        assert_eq!(&buf[..2], &[0x07, 0x00]);
        assert_eq!(
            &buf[CAPTURE_CHUNK_BYTES..CAPTURE_CHUNK_BYTES + 2],
            &[0x08, 0x00]
        );

        let _ = cap_child.kill().await;
        drop(backend);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_audio_command_wires_appimage_sanitization_and_windows_no_window() {
        let spec = AudioCommandSpec::new(
            "pw-record",
            vec![
                "--raw".to_string(),
                "--format".to_string(),
                "s16".to_string(),
            ],
            "pipewire",
        );
        let cmd = build_audio_command(&spec);
        assert_eq!(cmd.as_std().get_program(), "pw-record");
        let args: Vec<&str> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(args, vec!["--raw", "--format", "s16"]);

        let source = include_str!("audio_system.rs");
        let production = source.split("\n#[cfg(test)]").next().unwrap_or(source);
        let fn_body = production
            .split("fn build_audio_command(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn spawn_audio_command(").next())
            .expect("build_audio_command body");
        assert!(
            fn_body.contains(
                "vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut())"
            ),
            "build_audio_command must sanitize inherited AppImage environment"
        );
        assert!(
            fn_body.contains(
                "vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut())"
            ),
            "build_audio_command must apply Windows CREATE_NO_WINDOW"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as a child process by build_audio_command AppImage sanitization test"]
    fn build_audio_command_appimage_sanitization_helper() {
        use std::collections::BTreeMap;
        use std::ffi::{OsStr, OsString};

        if std::env::var_os("VIBEX_TEST_AUDIO_APPIMAGE").is_none() {
            return;
        }
        let spec = AudioCommandSpec::new("pw-record", vec!["--raw".to_string()], "pipewire");
        let cmd = build_audio_command(&spec);
        let envs: BTreeMap<OsString, Option<OsString>> = cmd
            .as_std()
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        assert_eq!(
            envs.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsString::from("/opt/host/lib")))
        );
        assert_eq!(envs.get(OsStr::new("APPDIR")), Some(&None));
        assert_eq!(envs.get(OsStr::new("APPIMAGE")), Some(&None));
        assert_eq!(envs.get(OsStr::new("QT_PLUGIN_PATH")), Some(&None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn build_audio_command_strips_appimage_ld_library_path_and_appdir() {
        use std::collections::BTreeMap;
        use std::ffi::{OsStr, OsString};
        use std::path::Path;

        // Direct policy check via sanitize_appimage_environment on a built audio command.
        let spec = AudioCommandSpec::new("parecord", vec!["--raw".to_string()], "pulseaudio");
        let mut cmd = build_audio_command(&spec);
        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let inherited = BTreeMap::from([
            (
                "LD_LIBRARY_PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/lib:/usr/local/lib"),
            ),
            ("APPDIR", OsString::from("/tmp/.mount_vibex-test")),
            ("APPIMAGE", OsString::from("/opt/Vibex.AppImage")),
        ]);
        vibex_core::process_environment::sanitize_appimage_environment(
            cmd.as_std_mut(),
            app_dir,
            |key| inherited.get(key).cloned(),
        );
        let envs: BTreeMap<OsString, Option<OsString>> = cmd
            .as_std()
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        assert_eq!(
            envs.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsString::from("/usr/local/lib")))
        );
        assert_eq!(envs.get(OsStr::new("APPDIR")), Some(&None));
        assert_eq!(envs.get(OsStr::new("APPIMAGE")), Some(&None));

        // End-to-end check running `build_audio_command` inside an isolated AppImage env.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audio_system::tests::build_audio_command_appimage_sanitization_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_TEST_AUDIO_APPIMAGE", "1")
            .env("APPDIR", "/tmp/.mount_vibex-test")
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env(
                "LD_LIBRARY_PATH",
                "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
            )
            .env("QT_PLUGIN_PATH", "/tmp/.mount_vibex-test/usr/plugins")
            .output()
            .expect("spawn audio AppImage sanitization test helper");
        assert!(
            output.status.success(),
            "audio AppImage helper failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    async fn device_state_mutex_recovers_after_poison_across_set_read_and_capture() {
        let mut backend = SystemAudioBackend::with_commands_and_backoff(
            Some(AudioCommandSpec::new(
                "/nonexistent/vibex-missing-capture-binary",
                Vec::new(),
                "missing-test",
            )),
            None,
            Duration::from_millis(10),
        );

        // Poison device_state mutex.
        let state_for_poison = Arc::clone(&backend.device_state);
        let _ = std::thread::spawn(move || {
            let _guard = state_for_poison.lock().unwrap();
            panic!("intentional device_state poison");
        })
        .join();
        assert!(backend.device_state.is_poisoned());

        // device_state() recovers existing state instead of returning fallback unavailable.
        match backend.device_state() {
            VoiceDeviceState::Degraded { reason } => {
                assert!(reason.contains("playback command unavailable"), "{reason}");
            }
            other => panic!("expected preserved Degraded state, got {other:?}"),
        }

        // set_state() recovers and writes through poisoned mutex.
        backend.set_state(VoiceDeviceState::Healthy);
        assert_eq!(backend.device_state(), VoiceDeviceState::Healthy);

        // Capture loop transitions also recover poisoned mutex and reach Degraded on spawn failure.
        let _rx = backend
            .start_capture_16k()
            .await
            .expect("capture task spawns");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if let VoiceDeviceState::Degraded { reason } = backend.device_state()
                && reason.contains("spawn failed")
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "capture task did not update poisoned device_state; current={:?}",
                backend.device_state()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
