//! Vibex offline & remote Speech-to-Text subsystem (`vibex-speech`).
//!
//! Provides:
//! - Cross-platform native 16 kHz mono microphone capture via `cpal`
//!   (WASAPI / CoreAudio / ALSA-PipeWire) with automatic `SystemAudioBackend` fallback;
//! - Curated single-file GGUF ASR catalog (`SenseVoice Small`, `Qwen3-ASR 0.6B`,
//!   `Parakeet Unified English 0.6B`, `Whisper Small`), MIT `Silero VAD v6.2`,
//!   and MIT `transcribe.cpp` v0.6.0 prebuilt runtime manager with resumable
//!   SHA-256 verified downloads and zero-copy local cache symlinking;
//! - Process-isolated `--speech-worker` subprocess running dynamic `libtranscribe`
//!   C-ABI inference with automatic GPU→CPU fallback and sliding idle auto-unload;
//! - Authoritative [`SpeechService`] shared by Project Chat dictation, Bot Chat
//!   dictation, and Bot Live Co-Pilot.

pub mod capture;
pub mod catalog;
pub mod ffi;
pub mod service;
pub mod store;
pub mod worker;

pub use capture::{CpalAudioBackend, CpalCaptureHandle, CpalInputProbe, probe_cpal_input};
pub use catalog::{
    DEFAULT_MODEL_ID, RUNTIME_ARTIFACTS, SILERO_VAD_ARTIFACT, SileroVadArtifact,
    SpeechModelCatalogEntry, TRANSCRIBE_ENGINE_VERSION, TranscribeRuntimeArtifact,
    curated_speech_models, current_host_runtime_artifact, find_speech_model, hf_resolve_url,
};
pub use service::{
    SpeechDictationPhase, SpeechDictationTarget, SpeechDownloadProgress, SpeechEvent,
    SpeechModelStatusRow, SpeechService, SpeechStatusSnapshot, SpeechTranscriptionSource,
};
pub use store::{ModelInstallState, ResolvedRuntimePaths, SpeechModelStore, sha256_file};
pub use worker::{
    SPEECH_WORKER_ARG, SpeechWorkerClient, WorkerLoadedInfo, WorkerTranscriptResult,
    run_speech_worker_stdio,
};

/// Errors produced by the Vibex Speech subsystem.
#[derive(Debug, thiserror::Error)]
pub enum SpeechError {
    #[error("invalid speech configuration: {0}")]
    InvalidConfig(String),
    #[error("speech download cancelled")]
    Cancelled,
    #[error("speech download failed: {0}")]
    Download(String),
    #[error("speech artifact verification failed: {0}")]
    Verification(String),
    #[error("speech storage error: {0}")]
    Storage(String),
    #[error("speech runtime not installed: {0}")]
    NotInstalled(String),
    #[error("speech platform unsupported: {0}")]
    UnsupportedPlatform(String),
    #[error("microphone audio error: {0}")]
    Audio(String),
    #[error("microphone busy: {0}")]
    Busy(String),
    #[error("speech worker runtime error: {0}")]
    Runtime(String),
}

pub type SpeechResult<T> = Result<T, SpeechError>;
