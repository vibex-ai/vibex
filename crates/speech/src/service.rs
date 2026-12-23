//! Global authoritative [`SpeechService`] owned by `DesktopRuntime`.
//!
//! Coordinates:
//! - Single microphone lease across Project Chat dictation, Bot Chat dictation,
//!   and Bot Live Co-Pilot continuous listening;
//! - Built-in offline GGUF model & `transcribe.cpp` runtime downloads, local
//!   file linking, deletion, hover pre-warming, and sliding idle auto-unload;
//! - Isolated `--speech-worker` inference (with Silero VAD silence filtering
//!   and streaming VAD probability scoring) plus HTTP fallback to Local Whisper
//!   or Provider STT.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use vibex_core::unix_timestamp_ms;
use vibex_desktop_model::{DEFAULT_SPEECH_IDLE_UNLOAD_SECS, SpeechAcceleration};
use vibex_realtime::{
    AudioBackend, CAPTURE_SAMPLE_RATE_HZ, ComposedSttEndpoint, SystemAudioBackend, pcm16_rms,
    transcribe_utterance,
};

use crate::capture::{CpalCaptureHandle, CpalInputProbe, probe_cpal_input};
use crate::catalog::{
    DEFAULT_MODEL_ID, SILERO_VAD_ARTIFACT, SpeechModelCatalogEntry, TRANSCRIBE_ENGINE_VERSION,
    curated_speech_models, current_host_runtime_artifact, find_speech_model,
};
use crate::store::{ModelInstallState, SpeechModelStore};
use crate::worker::SpeechWorkerClient;
use crate::{SpeechError, SpeechResult};

/// Maximum single dictation duration kept in memory (5 minutes @ 16 kHz = 9.6 MB).
const MAX_DICTATION_SAMPLES: usize = (CAPTURE_SAMPLE_RATE_HZ as usize) * 300;
const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(65);

/// Which UI surface initiated a dictation recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "surface", rename_all = "snake_case")]
pub enum SpeechDictationTarget {
    ProjectComposer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    BotComposer {
        scope_key: String,
    },
}

/// Live phase of composer voice dictation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum SpeechDictationPhase {
    #[default]
    Idle,
    PreparingModel {
        target: SpeechDictationTarget,
        model_id: String,
    },
    Recording {
        target: SpeechDictationTarget,
        started_at_ms: i64,
        level: f32,
        elapsed_ms: u64,
    },
    Transcribing {
        target: SpeechDictationTarget,
    },
}

/// Live progress snapshot of an active offline runtime / VAD / GGUF download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechDownloadProgress {
    pub model_id: String,
    /// `"runtime"` | `"vad"` | `"model"`
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Per-model row projected into Settings › Speech.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelStatusRow {
    pub entry: SpeechModelCatalogEntry,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_source: Option<String>,
    pub loaded: bool,
    pub downloading: bool,
}

/// Authoritative snapshot of local speech capabilities, models, worker memory,
/// and dictation state projected to desktop Settings and Composer UIs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechStatusSnapshot {
    pub runtime_installed: bool,
    pub runtime_version: String,
    pub runtime_supported: bool,
    pub vad_installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_backend: Option<String>,
    pub loaded_vad: bool,
    pub cpal_input_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_input_device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<SpeechDownloadProgress>,
    pub dictation: SpeechDictationPhase,
    pub models: Vec<SpeechModelStatusRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Broadcast events pushed from [`SpeechService`] to the desktop host.
#[derive(Debug, Clone)]
pub enum SpeechEvent {
    StatusChanged(Box<SpeechStatusSnapshot>),
    DictationLevel {
        target: SpeechDictationTarget,
        level: f32,
        elapsed_ms: u64,
    },
    DictationCompleted {
        target: SpeechDictationTarget,
        text: String,
        auto_send: bool,
    },
    DictationError {
        target: SpeechDictationTarget,
        message: String,
    },
}

/// Concrete transcription backend configuration passed by callers when running
/// dictation or Live Co-Pilot utterance transcription.
#[derive(Debug, Clone)]
pub enum SpeechTranscriptionSource {
    Builtin {
        model_id: String,
        acceleration: SpeechAcceleration,
        idle_unload_secs: Option<u32>,
        language: Option<String>,
    },
    HttpEndpoint(ComposedSttEndpoint),
}

enum ActiveMicCapture {
    Cpal(CpalCaptureHandle),
    Fallback(Box<SystemAudioBackend>),
}

struct ActiveDictationRecording {
    target: SpeechDictationTarget,
    source: SpeechTranscriptionSource,
    capture: ActiveMicCapture,
    pump_task: JoinHandle<()>,
    samples: Arc<Mutex<Vec<i16>>>,
}

struct ActiveDownloadJob {
    model_id: String,
    cancel: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MicLeaseOwner {
    Dictation,
    LiveCoPilot,
}

struct SpeechServiceInner {
    mic_lease: Option<MicLeaseOwner>,
    active_recording: Option<ActiveDictationRecording>,
    dictation_phase: SpeechDictationPhase,
    download_gen: u64,
    download_progress: Option<SpeechDownloadProgress>,
    active_download: Option<ActiveDownloadJob>,
    cached_cpal_probe: Option<CpalInputProbe>,
    idle_unload_task: Option<JoinHandle<()>>,
    last_error: Option<String>,
}

/// Global offline & remote Speech service owned by `DesktopRuntime`.
pub struct SpeechService {
    store: SpeechModelStore,
    worker: Arc<Mutex<Option<SpeechWorkerClient>>>,
    inner: Arc<Mutex<SpeechServiceInner>>,
    events: broadcast::Sender<SpeechEvent>,
}

impl SpeechService {
    pub fn new(home_dir: impl AsRef<Path>) -> Arc<Self> {
        let store = SpeechModelStore::new(home_dir);
        store.cleanup_stale_staging();
        let (events, _) = broadcast::channel(128);
        Arc::new(Self {
            store,
            worker: Arc::new(Mutex::new(None)),
            inner: Arc::new(Mutex::new(SpeechServiceInner {
                mic_lease: None,
                active_recording: None,
                dictation_phase: SpeechDictationPhase::Idle,
                download_gen: 0,
                download_progress: None,
                active_download: None,
                cached_cpal_probe: None,
                idle_unload_task: None,
                last_error: None,
            })),
            events,
        })
    }

    pub fn store(&self) -> &SpeechModelStore {
        &self.store
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<SpeechEvent> {
        self.events.subscribe()
    }

    /// Returns the active offline model download progress snapshot, if any,
    /// without blocking on audio device probing.
    pub async fn current_download_progress(&self) -> Option<SpeechDownloadProgress> {
        self.inner.lock().await.download_progress.clone()
    }

    /// Returns `true` when both the `transcribe.cpp` native runtime and the
    /// requested curated built-in GGUF model are installed and verified on disk.
    pub fn is_builtin_model_ready(&self, model_id: &str) -> bool {
        if self.store.resolve_installed_runtime().is_none() {
            return false;
        }
        let Some(entry) = find_speech_model(model_id) else {
            return false;
        };
        matches!(
            self.store.model_state(&entry),
            ModelInstallState::Installed { .. }
        )
    }

    /// Computes a fresh authoritative status snapshot of models, runtime, worker,
    /// microphone availability, and dictation state.
    pub async fn status_snapshot(&self) -> SpeechStatusSnapshot {
        self.status_snapshot_inner(true).await
    }

    async fn status_snapshot_inner(&self, refresh_audio_probe: bool) -> SpeechStatusSnapshot {
        let runtime_installed = self.store.resolve_installed_runtime().is_some();
        let runtime_supported = current_host_runtime_artifact().is_some();
        let vad_installed = self.store.resolve_installed_vad().is_some();

        let cached_probe = if refresh_audio_probe {
            None
        } else {
            self.inner.lock().await.cached_cpal_probe.clone()
        };
        let cpal_probe = match cached_probe {
            Some(probe) => probe,
            None => {
                let probe = tokio::task::spawn_blocking(probe_cpal_input)
                    .await
                    .unwrap_or_default();
                self.inner.lock().await.cached_cpal_probe = Some(probe.clone());
                probe
            }
        };

        let (loaded_model_id, loaded_backend, loaded_vad) = {
            let guard = self.worker.lock().await;
            match guard.as_ref().and_then(|w| w.loaded_info()) {
                Some(info) => (
                    Some(info.model_id.clone()),
                    Some(info.backend_used.clone()),
                    info.vad_loaded,
                ),
                None => (None, None, false),
            }
        };

        let (download, dictation, last_error) = {
            let guard = self.inner.lock().await;
            (
                guard.download_progress.clone(),
                guard.dictation_phase.clone(),
                guard.last_error.clone(),
            )
        };

        let active_dl_id = download.as_ref().map(|d| d.model_id.as_str());
        let models = curated_speech_models()
            .into_iter()
            .map(|entry| {
                let state = self.store.model_state(&entry);
                let (installed, linked_source) = match state {
                    ModelInstallState::NotInstalled => (false, None),
                    ModelInstallState::Installed { linked_source, .. } => (
                        true,
                        linked_source.map(|p| p.to_string_lossy().into_owned()),
                    ),
                };
                let loaded = loaded_model_id.as_deref() == Some(entry.id.as_str());
                let downloading = active_dl_id == Some(entry.id.as_str());
                SpeechModelStatusRow {
                    entry,
                    installed,
                    linked_source,
                    loaded,
                    downloading,
                }
            })
            .collect();

        SpeechStatusSnapshot {
            runtime_installed,
            runtime_version: TRANSCRIBE_ENGINE_VERSION.to_string(),
            runtime_supported,
            vad_installed,
            loaded_model_id,
            loaded_backend,
            loaded_vad,
            cpal_input_available: cpal_probe.available,
            default_input_device_name: cpal_probe.default_device_name,
            download,
            dictation,
            models,
            last_error,
        }
    }

    async fn broadcast_status(&self) {
        let snap = self.status_snapshot_inner(true).await;
        let _ = self.events.send(SpeechEvent::StatusChanged(Box::new(snap)));
    }

    async fn broadcast_status_fast(&self) {
        let snap = self.status_snapshot_inner(false).await;
        let _ = self.events.send(SpeechEvent::StatusChanged(Box::new(snap)));
    }

    /// Starts an asynchronous resumable download of the `transcribe.cpp` native
    /// runtime (if missing), Silero VAD v6.2 (if missing), and the specified GGUF
    /// model, streaming [`SpeechEvent::StatusChanged`] updates along the way.
    pub async fn start_model_download(
        self: &Arc<Self>,
        model_id: String,
    ) -> SpeechResult<SpeechStatusSnapshot> {
        let entry = find_speech_model(&model_id).ok_or_else(|| {
            SpeechError::InvalidConfig(format!("unknown speech model `{model_id}`"))
        })?;

        let job_gen = {
            let mut inner = self.inner.lock().await;
            if let Some(active) = inner.active_download.as_ref() {
                if active.model_id == entry.id && !active.task.is_finished() {
                    drop(inner);
                    return Ok(self.status_snapshot_inner(false).await);
                }
                active.cancel.store(true, Ordering::Release);
            }
            if let Some(prev) = inner.active_download.take() {
                prev.task.abort();
            }
            inner.download_gen = inner.download_gen.wrapping_add(1);
            let job_gen = inner.download_gen;
            inner.last_error = None;
            inner.download_progress = Some(SpeechDownloadProgress {
                model_id: entry.id.clone(),
                stage: "runtime".to_string(),
                downloaded_bytes: 0,
                total_bytes: entry.size_bytes,
            });
            job_gen
        };
        self.broadcast_status_fast().await;

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_task = Arc::clone(&cancel);
        let svc = Arc::clone(self);
        let entry_id = entry.id.clone();

        let task = tokio::spawn(async move {
            let (prog_tx, mut prog_rx) = mpsc::unbounded_channel::<SpeechDownloadProgress>();
            let svc_emit = Arc::clone(&svc);
            let emitter = tokio::spawn(async move {
                while let Some(mut progress) = prog_rx.recv().await {
                    // Coalesce bursty chunk notifications so status snapshots never pile up.
                    while let Ok(newer) = prog_rx.try_recv() {
                        progress = newer;
                    }
                    {
                        let mut inner = svc_emit.inner.lock().await;
                        if inner.download_gen != job_gen {
                            break;
                        }
                        inner.download_progress = Some(progress);
                    }
                    svc_emit.broadcast_status_fast().await;
                }
            });

            let outcome = svc
                .run_download_pipeline(&entry, &cancel_task, &prog_tx)
                .await;
            // Drain the ordered progress emitter completely before clearing
            // `download_progress`, so a trailing 100% progress event can never
            // resurrect `download_progress` after completion.
            drop(prog_tx);
            let _ = emitter.await;

            {
                let mut inner = svc.inner.lock().await;
                if inner.download_gen == job_gen {
                    inner.download_progress = None;
                    inner.active_download = None;
                    match outcome {
                        Ok(()) => inner.last_error = None,
                        Err(SpeechError::Cancelled) => {}
                        Err(err) => inner.last_error = Some(err.to_string()),
                    }
                }
            }
            svc.broadcast_status().await;
        });

        {
            let mut inner = self.inner.lock().await;
            if inner.download_gen == job_gen && inner.download_progress.is_some() {
                inner.active_download = Some(ActiveDownloadJob {
                    model_id: entry_id,
                    cancel,
                    task,
                });
            } else if inner.download_gen != job_gen {
                cancel.store(true, Ordering::Release);
                task.abort();
            }
        }

        Ok(self.status_snapshot_inner(false).await)
    }

    async fn run_download_pipeline(
        self: &Arc<Self>,
        entry: &SpeechModelCatalogEntry,
        cancel: &AtomicBool,
        prog_tx: &mpsc::UnboundedSender<SpeechDownloadProgress>,
    ) -> SpeechResult<()> {
        let mut last_emit = Instant::now() - Duration::from_secs(1);

        // 1. Ensure transcribe.cpp v0.6.0 native runtime.
        let rt_bytes = current_host_runtime_artifact()
            .map(|a| a.size_bytes)
            .unwrap_or(0);
        let need_rt = self.store.resolve_installed_runtime().is_none();
        let need_vad = self.store.resolve_installed_vad().is_none();
        let need_model = matches!(
            self.store.model_state(entry),
            ModelInstallState::NotInstalled
        );
        let grand_total = (if need_rt { rt_bytes } else { 0 })
            + (if need_vad {
                SILERO_VAD_ARTIFACT.size_bytes
            } else {
                0
            })
            + (if need_model { entry.size_bytes } else { 0 });
        let mut base_done = 0u64;

        if need_rt {
            let mid = entry.id.clone();
            self.store
                .ensure_runtime(cancel, |done, _total| {
                    if last_emit.elapsed() >= Duration::from_millis(120) {
                        last_emit = Instant::now();
                        let _ = prog_tx.send(SpeechDownloadProgress {
                            model_id: mid.clone(),
                            stage: "runtime".to_string(),
                            downloaded_bytes: base_done.saturating_add(done),
                            total_bytes: grand_total.max(1),
                        });
                    }
                })
                .await?;
            base_done = base_done.saturating_add(rt_bytes);
        }

        // 2. Ensure Silero VAD v6.2 (1.24 MB).
        if need_vad {
            let mid = entry.id.clone();
            self.store
                .ensure_vad_model(cancel, |done, _total| {
                    if last_emit.elapsed() >= Duration::from_millis(120) {
                        last_emit = Instant::now();
                        let _ = prog_tx.send(SpeechDownloadProgress {
                            model_id: mid.clone(),
                            stage: "vad".to_string(),
                            downloaded_bytes: base_done.saturating_add(done),
                            total_bytes: grand_total.max(1),
                        });
                    }
                })
                .await?;
            base_done = base_done.saturating_add(SILERO_VAD_ARTIFACT.size_bytes);
        }

        // 3. Ensure selected GGUF ASR model.
        if need_model {
            let mid = entry.id.clone();
            self.store
                .ensure_model(entry, cancel, |done, _total| {
                    if last_emit.elapsed() >= Duration::from_millis(120) {
                        last_emit = Instant::now();
                        let _ = prog_tx.send(SpeechDownloadProgress {
                            model_id: mid.clone(),
                            stage: "model".to_string(),
                            downloaded_bytes: base_done.saturating_add(done),
                            total_bytes: grand_total.max(1),
                        });
                    }
                })
                .await?;
        }
        Ok(())
    }

    pub async fn cancel_download(&self) -> SpeechStatusSnapshot {
        let prev = {
            let mut inner = self.inner.lock().await;
            inner.download_gen = inner.download_gen.wrapping_add(1);
            inner.download_progress = None;
            inner.active_download.take()
        };
        if let Some(job) = prev {
            job.cancel.store(true, Ordering::Release);
            job.task.abort();
        }
        self.broadcast_status_fast().await;
        self.status_snapshot_inner(false).await
    }

    pub async fn link_local_model(
        &self,
        model_id: &str,
        source_path: &Path,
    ) -> SpeechResult<SpeechStatusSnapshot> {
        self.store.link_local_model(model_id, source_path)?;
        self.inner.lock().await.last_error = None;
        self.broadcast_status().await;
        Ok(self.status_snapshot().await)
    }

    pub async fn delete_model(&self, model_id: &str) -> SpeechResult<SpeechStatusSnapshot> {
        let should_unload = {
            let guard = self.worker.lock().await;
            guard
                .as_ref()
                .and_then(|w| w.loaded_info())
                .is_some_and(|info| info.model_id == model_id)
        };
        if should_unload {
            self.unload_worker().await;
        }
        self.store.delete_model(model_id)?;
        self.broadcast_status().await;
        Ok(self.status_snapshot().await)
    }

    /// Immediately kills the isolated speech worker subprocess to free RAM/VRAM.
    pub async fn unload_worker(&self) -> SpeechStatusSnapshot {
        if let Some(timer) = self.inner.lock().await.idle_unload_task.take() {
            timer.abort();
        }
        let mut guard = self.worker.lock().await;
        if let Some(mut client) = guard.take() {
            client.kill_now().await;
        }
        drop(guard);
        self.broadcast_status().await;
        self.status_snapshot().await
    }

    /// Best-effort pre-warm triggered on mic hover/focus when the model & runtime
    /// are already installed on disk (never initiates network downloads).
    pub async fn prepare_model_if_installed(
        self: &Arc<Self>,
        model_id: &str,
        acceleration: SpeechAcceleration,
        idle_unload_secs: Option<u32>,
    ) {
        let Some(entry) = find_speech_model(model_id) else {
            return;
        };
        let Some(rt) = self.store.resolve_installed_runtime() else {
            return;
        };
        let ModelInstallState::Installed { path, .. } = self.store.model_state(&entry) else {
            return;
        };
        let vad_path = self.store.resolve_installed_vad();
        let _ = self
            .ensure_worker_loaded(
                &entry.id,
                &rt.artifact_dir,
                &rt.library_path,
                &path,
                vad_path.as_deref(),
                acceleration,
                idle_unload_secs,
            )
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn ensure_worker_loaded(
        self: &Arc<Self>,
        model_id: &str,
        artifact_dir: &Path,
        library_path: &Path,
        model_path: &Path,
        vad_path: Option<&Path>,
        acceleration: SpeechAcceleration,
        idle_unload_secs: Option<u32>,
    ) -> SpeechResult<()> {
        let mut guard = self.worker.lock().await;
        if let Some(existing) = guard.as_ref()
            && existing.matches(model_id, acceleration)
        {
            drop(guard);
            self.schedule_idle_unload(idle_unload_secs).await;
            return Ok(());
        }
        if let Some(mut old) = guard.take() {
            old.kill_now().await;
        }
        let client = SpeechWorkerClient::spawn_and_load(
            model_id.to_string(),
            artifact_dir,
            library_path,
            model_path,
            vad_path,
            acceleration,
        )
        .await?;
        *guard = Some(client);
        drop(guard);
        self.schedule_idle_unload(idle_unload_secs).await;
        self.broadcast_status().await;
        Ok(())
    }

    async fn schedule_idle_unload(self: &Arc<Self>, idle_unload_secs: Option<u32>) {
        let mut inner = self.inner.lock().await;
        if let Some(prev) = inner.idle_unload_task.take() {
            prev.abort();
        }
        let Some(secs) = idle_unload_secs else {
            return;
        };
        if secs == 0 {
            return;
        }
        let svc = Arc::clone(self);
        inner.idle_unload_task = Some(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(u64::from(secs))).await;
            // Do not unload mid-recording or mid-live session.
            if svc.inner.lock().await.mic_lease.is_some() {
                return;
            }
            debug!(secs, "idle auto-unload killing speech worker subprocess");
            let _ = svc.unload_worker().await;
        }));
    }

    /// Claims the microphone lease for Bot Live Co-Pilot (failing cleanly if
    /// composer dictation is currently recording).
    pub async fn acquire_live_mic_lease(&self) -> SpeechResult<()> {
        let mut inner = self.inner.lock().await;
        match inner.mic_lease {
            None | Some(MicLeaseOwner::LiveCoPilot) => {
                inner.mic_lease = Some(MicLeaseOwner::LiveCoPilot);
                Ok(())
            }
            Some(MicLeaseOwner::Dictation) => Err(SpeechError::Busy(
                "microphone is currently recording composer dictation".to_string(),
            )),
        }
    }

    /// Releases the Bot Live Co-Pilot microphone lease.
    pub async fn release_live_mic_lease(&self) {
        let mut inner = self.inner.lock().await;
        if inner.mic_lease == Some(MicLeaseOwner::LiveCoPilot) {
            inner.mic_lease = None;
        }
    }

    /// Scores incoming 16 kHz mono `i16` samples through Silero VAD (when the
    /// built-in worker is loaded with VAD), returning `None` if VAD is unavailable
    /// so callers can gracefully fall back to energy RMS VAD.
    pub async fn score_live_vad_chunk(&self, pcm_16k: &[i16]) -> Option<Vec<f32>> {
        let mut guard = self.worker.lock().await;
        let client = guard.as_mut()?;
        if !client.loaded_info().is_some_and(|i| i.vad_loaded) {
            return None;
        }
        client.vad_feed(pcm_16k).await.ok()
    }

    pub async fn reset_live_vad(&self) {
        let mut guard = self.worker.lock().await;
        if let Some(client) = guard.as_mut() {
            client.vad_reset().await;
        }
    }

    /// Transcribes one 16 kHz mono `i16` utterance using either the built-in
    /// offline `transcribe.cpp` worker or an HTTP STT endpoint (Local Whisper / Provider).
    pub async fn transcribe_pcm_16k(
        self: &Arc<Self>,
        pcm_16k: &[i16],
        source: &SpeechTranscriptionSource,
    ) -> SpeechResult<String> {
        if pcm_16k.is_empty() {
            return Ok(String::new());
        }
        match source {
            SpeechTranscriptionSource::HttpEndpoint(endpoint) => {
                transcribe_utterance(endpoint, pcm_16k)
                    .await
                    .map_err(|e| SpeechError::Runtime(e.to_string()))
            }
            SpeechTranscriptionSource::Builtin {
                model_id,
                acceleration,
                idle_unload_secs,
                language,
            } => {
                let resolved_id = if model_id.trim().is_empty() {
                    DEFAULT_MODEL_ID
                } else {
                    model_id.trim()
                };
                let entry = find_speech_model(resolved_id).ok_or_else(|| {
                    SpeechError::InvalidConfig(format!("unknown built-in model `{resolved_id}`"))
                })?;

                let rt = self.store.resolve_installed_runtime().ok_or_else(|| {
                    SpeechError::NotInstalled(format!(
                        "offline speech runtime ({}) is not downloaded yet",
                        TRANSCRIBE_ENGINE_VERSION
                    ))
                })?;
                let ModelInstallState::Installed {
                    path: model_path, ..
                } = self.store.model_state(&entry)
                else {
                    return Err(SpeechError::NotInstalled(format!(
                        "offline speech model `{}` is not downloaded yet",
                        entry.name
                    )));
                };
                let vad_path = self.store.resolve_installed_vad();

                self.ensure_worker_loaded(
                    &entry.id,
                    &rt.artifact_dir,
                    &rt.library_path,
                    &model_path,
                    vad_path.as_deref(),
                    *acceleration,
                    *idle_unload_secs,
                )
                .await?;

                let res = {
                    let mut guard = self.worker.lock().await;
                    let client = guard.as_mut().ok_or_else(|| {
                        SpeechError::Runtime("speech worker unavailable".to_string())
                    })?;
                    client.transcribe(pcm_16k, language.as_deref(), true).await
                };

                if *idle_unload_secs == Some(0) {
                    let _ = self.unload_worker().await;
                } else {
                    self.schedule_idle_unload(*idle_unload_secs).await;
                }

                match res {
                    Ok(out) => Ok(out.text),
                    Err(err) => {
                        // Kill potentially wedged worker so next turn starts fresh.
                        let _ = self.unload_worker().await;
                        Err(err)
                    }
                }
            }
        }
    }

    /// Starts one-shot voice dictation for either Project Chat or Bot Chat composer.
    ///
    /// If `source` is `Builtin` and the model or runtime is not yet installed on
    /// disk, kicks off a background download automatically and returns
    /// `Ok(false)` (meaning download started; caller displays progress without error).
    /// Returns `Ok(true)` once live microphone capture has started.
    pub async fn start_dictation(
        self: &Arc<Self>,
        target: SpeechDictationTarget,
        source: SpeechTranscriptionSource,
    ) -> SpeechResult<bool> {
        // Check if built-in model needs initial one-time download.
        if let SpeechTranscriptionSource::Builtin { model_id, .. } = &source {
            let resolved_id = if model_id.trim().is_empty() {
                DEFAULT_MODEL_ID
            } else {
                model_id.trim()
            };
            let entry = find_speech_model(resolved_id).ok_or_else(|| {
                SpeechError::InvalidConfig(format!("unknown speech model `{resolved_id}`"))
            })?;
            let ready = self.store.resolve_installed_runtime().is_some()
                && matches!(
                    self.store.model_state(&entry),
                    ModelInstallState::Installed { .. }
                );
            if !ready {
                let _ = self.start_model_download(entry.id).await?;
                return Ok(false);
            }
        }

        // Acquire single microphone lease.
        {
            let mut inner = self.inner.lock().await;
            if inner.mic_lease == Some(MicLeaseOwner::LiveCoPilot) {
                return Err(SpeechError::Busy(
                    "microphone is currently in use by Bot SayGo".to_string(),
                ));
            }
            if inner.active_recording.is_some() {
                return Err(SpeechError::Busy(
                    "dictation recording is already active".to_string(),
                ));
            }
            inner.mic_lease = Some(MicLeaseOwner::Dictation);
            inner.last_error = None;
            inner.dictation_phase = match &source {
                SpeechTranscriptionSource::Builtin { model_id, .. } => {
                    SpeechDictationPhase::PreparingModel {
                        target: target.clone(),
                        model_id: model_id.clone(),
                    }
                }
                SpeechTranscriptionSource::HttpEndpoint(_) => SpeechDictationPhase::Recording {
                    target: target.clone(),
                    started_at_ms: unix_timestamp_ms(),
                    level: 0.0,
                    elapsed_ms: 0,
                },
            };
        }
        self.broadcast_status().await;

        // Pre-warm worker in background while recording starts so stop -> text is instant!
        if let SpeechTranscriptionSource::Builtin {
            model_id,
            acceleration,
            idle_unload_secs,
            ..
        } = &source
        {
            let svc_warm = Arc::clone(self);
            let mid = model_id.clone();
            let accel = *acceleration;
            let unload = *idle_unload_secs;
            tokio::spawn(async move {
                svc_warm
                    .prepare_model_if_installed(&mid, accel, unload)
                    .await;
            });
        }

        let samples = Arc::new(Mutex::new(Vec::<i16>::with_capacity(
            (CAPTURE_SAMPLE_RATE_HZ as usize) * 15,
        )));
        let started_at = Instant::now();
        let started_at_ms = unix_timestamp_ms();
        let events_tx = self.events.clone();
        let inner_arc = Arc::clone(&self.inner);
        let target_pump = target.clone();
        let samples_pump = Arc::clone(&samples);

        let (capture, pump_task) = match CpalCaptureHandle::start() {
            Ok((handle, mut rx)) => {
                let task = tokio::spawn(async move {
                    let mut last_emit = Instant::now() - LEVEL_EMIT_INTERVAL;
                    while let Some(chunk) = rx.recv().await {
                        {
                            let mut buf = samples_pump.lock().await;
                            let remaining = MAX_DICTATION_SAMPLES.saturating_sub(buf.len());
                            if remaining > 0 {
                                let take = remaining.min(chunk.pcm_16k.len());
                                buf.extend_from_slice(&chunk.pcm_16k[..take]);
                            }
                        }
                        if last_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                            last_emit = Instant::now();
                            let elapsed_ms = started_at.elapsed().as_millis() as u64;
                            {
                                let mut inner = inner_arc.lock().await;
                                if let SpeechDictationPhase::Recording {
                                    level: ref mut lvl,
                                    elapsed_ms: ref mut em,
                                    ..
                                } = inner.dictation_phase
                                {
                                    *lvl = chunk.rms_level;
                                    *em = elapsed_ms;
                                }
                            }
                            let _ = events_tx.send(SpeechEvent::DictationLevel {
                                target: target_pump.clone(),
                                level: chunk.rms_level,
                                elapsed_ms,
                            });
                        }
                    }
                });
                (ActiveMicCapture::Cpal(handle), task)
            }
            Err(cpal_err) => {
                warn!(error = %cpal_err, "cpal dictation capture failed; trying SystemAudioBackend");
                let mut fb = SystemAudioBackend::discover();
                match fb.start_capture_16k().await {
                    Ok(mut rx) => {
                        let task = tokio::spawn(async move {
                            let mut last_emit = Instant::now() - LEVEL_EMIT_INTERVAL;
                            while let Some(pcm) = rx.recv().await {
                                let level = (pcm16_rms(&pcm) * 3.5).clamp(0.0, 1.0) as f32;
                                {
                                    let mut buf = samples_pump.lock().await;
                                    let remaining = MAX_DICTATION_SAMPLES.saturating_sub(buf.len());
                                    if remaining > 0 {
                                        let take = remaining.min(pcm.len());
                                        buf.extend_from_slice(&pcm[..take]);
                                    }
                                }
                                if last_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                                    last_emit = Instant::now();
                                    let elapsed_ms = started_at.elapsed().as_millis() as u64;
                                    let _ = events_tx.send(SpeechEvent::DictationLevel {
                                        target: target_pump.clone(),
                                        level,
                                        elapsed_ms,
                                    });
                                }
                            }
                        });
                        (ActiveMicCapture::Fallback(Box::new(fb)), task)
                    }
                    Err(fb_err) => {
                        let mut inner = self.inner.lock().await;
                        inner.mic_lease = None;
                        inner.dictation_phase = SpeechDictationPhase::Idle;
                        let msg = format!(
                            "microphone capture unavailable (cpal: {cpal_err}; fallback: {fb_err})"
                        );
                        inner.last_error = Some(msg.clone());
                        drop(inner);
                        self.broadcast_status().await;
                        return Err(SpeechError::Audio(msg));
                    }
                }
            }
        };

        {
            let mut inner = self.inner.lock().await;
            inner.dictation_phase = SpeechDictationPhase::Recording {
                target: target.clone(),
                started_at_ms,
                level: 0.0,
                elapsed_ms: 0,
            };
            inner.active_recording = Some(ActiveDictationRecording {
                target,
                source,
                capture,
                pump_task,
                samples,
            });
        }
        self.broadcast_status().await;
        Ok(true)
    }

    /// Stops active dictation recording, runs transcription asynchronously, and
    /// emits [`SpeechEvent::DictationCompleted`] (or [`SpeechEvent::DictationError`]).
    pub async fn stop_dictation(self: &Arc<Self>, auto_send: bool) -> SpeechResult<()> {
        let Some(rec) = self.inner.lock().await.active_recording.take() else {
            return Ok(());
        };
        let ActiveDictationRecording {
            target,
            source,
            capture,
            pump_task,
            samples,
        } = rec;
        stop_capture_handles(capture, pump_task);

        {
            let mut inner = self.inner.lock().await;
            inner.mic_lease = None;
            inner.dictation_phase = SpeechDictationPhase::Transcribing {
                target: target.clone(),
            };
        }
        self.broadcast_status().await;

        let pcm = samples.lock().await.clone();
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = svc.transcribe_pcm_16k(&pcm, &source).await;
            {
                let mut inner = svc.inner.lock().await;
                inner.dictation_phase = SpeechDictationPhase::Idle;
                if let Err(ref err) = outcome {
                    inner.last_error = Some(err.to_string());
                } else {
                    inner.last_error = None;
                }
            }
            match outcome {
                Ok(text) => {
                    let _ = svc.events.send(SpeechEvent::DictationCompleted {
                        target,
                        text: text.trim().to_string(),
                        auto_send,
                    });
                }
                Err(err) => {
                    let _ = svc.events.send(SpeechEvent::DictationError {
                        target,
                        message: err.to_string(),
                    });
                }
            }
            svc.broadcast_status().await;
        });
        Ok(())
    }

    /// Cancels any active dictation recording without transcribing.
    pub async fn cancel_dictation(&self) {
        let rec = {
            let mut inner = self.inner.lock().await;
            if inner.mic_lease == Some(MicLeaseOwner::Dictation) {
                inner.mic_lease = None;
            }
            inner.dictation_phase = SpeechDictationPhase::Idle;
            inner.active_recording.take()
        };
        if let Some(rec) = rec {
            stop_capture_handles(rec.capture, rec.pump_task);
        }
        self.broadcast_status().await;
    }

    /// Terminates all background speech tasks and kills any running worker on runtime shutdown.
    pub async fn shutdown(&self) {
        self.cancel_dictation().await;
        let _ = self.cancel_download().await;
        let _ = self.unload_worker().await;
    }

    /// Default idle auto-unload duration helper for callers without custom UI state.
    pub const fn default_idle_unload_secs() -> Option<u32> {
        Some(DEFAULT_SPEECH_IDLE_UNLOAD_SECS)
    }
}

fn stop_capture_handles(capture: ActiveMicCapture, pump_task: JoinHandle<()>) {
    pump_task.abort();
    match capture {
        ActiveMicCapture::Cpal(mut handle) => handle.stop(),
        ActiveMicCapture::Fallback(fb) => drop(fb),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn speech_service_reports_catalog_and_enforces_mic_lease_exclusivity() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = SpeechService::new(tmp.path());
        let snap = svc.status_snapshot().await;
        assert_eq!(snap.models.len(), 4);
        assert!(snap.models.iter().any(|m| m.entry.id == DEFAULT_MODEL_ID));
        assert!(matches!(snap.dictation, SpeechDictationPhase::Idle));

        svc.acquire_live_mic_lease().await.unwrap();
        let err = svc
            .start_dictation(
                SpeechDictationTarget::ProjectComposer { session_id: None },
                SpeechTranscriptionSource::HttpEndpoint(ComposedSttEndpoint {
                    base_url: "http://127.0.0.1:8178".to_string(),
                    model: "whisper-1".to_string(),
                    language: None,
                    bearer_token: None,
                    local_loopback_only: true,
                    timeout: Duration::from_secs(5),
                }),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, SpeechError::Busy(_)));

        svc.release_live_mic_lease().await;
        svc.shutdown().await;
    }

    #[tokio::test]
    async fn download_completion_and_cancel_never_resurrect_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = SpeechService::new(tmp.path());

        // Start a download and cancel immediately; generation guard must keep
        // `download_progress` cleared even if progress events were queued.
        let _ = svc
            .start_model_download(DEFAULT_MODEL_ID.to_string())
            .await
            .unwrap();
        let after_cancel = svc.cancel_download().await;
        assert!(after_cancel.download.is_none());

        tokio::time::sleep(Duration::from_millis(50)).await;
        let settled = svc.status_snapshot().await;
        assert!(settled.download.is_none());
        svc.shutdown().await;
    }
}
