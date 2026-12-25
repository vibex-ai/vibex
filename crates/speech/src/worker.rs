//! Isolated subprocess worker for `transcribe.cpp` native inference.
//!
//! Native GGUF + Silero VAD execution NEVER runs inside the UI process:
//! - The host spawns `std::env::current_exe() --speech-worker` (overrideable via
//!   `VIBEX_SPEECH_WORKER_EXE`) speaking newline-delimited JSON over stdio.
//! - Cancellation, timeout, and idle-unload kill the child directly (`SIGKILL` /
//!   `TerminateProcess`) so the OS reclaims 100% of model RAM/VRAM instantly
//!   without risking native teardown faults.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use vibex_desktop_model::SpeechAcceleration;

use crate::ffi::TranscribeEngine;
use crate::{SpeechError, SpeechResult};

pub const SPEECH_WORKER_ARG: &str = "--speech-worker";
const WORKER_LOAD_TIMEOUT: Duration = Duration::from_secs(60);
const WORKER_TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(90);
const WORKER_VAD_TIMEOUT: Duration = Duration::from_secs(5);

fn spawn_worker_command(mut cmd: Command) -> std::io::Result<Child> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let tokio_handle = tokio::runtime::Handle::try_current().ok();
    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(cmd.as_std_mut());
        cmd.spawn()
    })
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WorkerRequest {
    Load {
        artifact_dir: String,
        library_path: String,
        model_path: String,
        vad_path: Option<String>,
        acceleration: SpeechAcceleration,
    },
    Transcribe {
        pcm_i16_b64: String,
        language: Option<String>,
        use_vad: bool,
    },
    VadFeed {
        pcm_i16_b64: String,
    },
    VadReset,
    Ping,
    Shutdown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum WorkerResponse {
    Loaded {
        backend_used: String,
        vad_loaded: bool,
        load_ms: u64,
    },
    Transcript {
        text: String,
        detected_language: Option<String>,
        duration_ms: u64,
        speech_detected: bool,
    },
    VadProbs {
        probs: Vec<f32>,
    },
    Ok,
    Error {
        code: String,
        message: String,
    },
}

/// Result returned when the isolated worker finishes loading a GGUF model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLoadedInfo {
    pub model_id: String,
    pub backend_used: String,
    pub vad_loaded: bool,
    pub load_ms: u64,
}

/// Result returned by one isolated worker transcription call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerTranscriptResult {
    pub text: String,
    pub detected_language: Option<String>,
    pub duration_ms: u64,
    pub speech_detected: bool,
}

/// Entry point invoked by `vibex-desktop --speech-worker` / `vibex-server --speech-worker`
/// BEFORE initializing any GUI or runtime state.
pub fn run_speech_worker_stdio() -> Result<(), String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut engine: Option<TranscribeEngine> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("worker stdin read failed: {e}"))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: WorkerRequest = match serde_json::from_str(trimmed) {
            Ok(req) => req,
            Err(err) => {
                write_worker_response(
                    &mut writer,
                    &WorkerResponse::Error {
                        code: "invalid_request".to_string(),
                        message: format!("malformed worker request: {err}"),
                    },
                )?;
                continue;
            }
        };

        let response = match req {
            WorkerRequest::Ping => WorkerResponse::Ok,
            WorkerRequest::Shutdown => {
                let _ = write_worker_response(&mut writer, &WorkerResponse::Ok);
                break;
            }
            WorkerRequest::Load {
                artifact_dir,
                library_path,
                model_path,
                vad_path,
                acceleration,
            } => {
                engine = None;
                let started = Instant::now();
                match TranscribeEngine::load(
                    Path::new(&artifact_dir),
                    Path::new(&library_path),
                    Path::new(&model_path),
                    vad_path.as_deref().map(Path::new),
                    acceleration,
                ) {
                    Ok(loaded) => {
                        let backend_used = loaded.backend_used().to_string();
                        let vad_loaded = loaded.has_vad();
                        engine = Some(loaded);
                        WorkerResponse::Loaded {
                            backend_used,
                            vad_loaded,
                            load_ms: started.elapsed().as_millis() as u64,
                        }
                    }
                    Err(err) => WorkerResponse::Error {
                        code: "load_failed".to_string(),
                        message: err.to_string(),
                    },
                }
            }
            WorkerRequest::Transcribe {
                pcm_i16_b64,
                language,
                use_vad,
            } => match engine.as_mut() {
                None => WorkerResponse::Error {
                    code: "not_loaded".to_string(),
                    message: "speech model is not loaded in worker".to_string(),
                },
                Some(eng) => match decode_pcm_i16_b64(&pcm_i16_b64) {
                    Ok(pcm) => {
                        let started = Instant::now();
                        match eng.transcribe_i16(&pcm, language.as_deref(), use_vad) {
                            Ok(out) => WorkerResponse::Transcript {
                                text: out.text,
                                detected_language: out.detected_language,
                                duration_ms: started.elapsed().as_millis() as u64,
                                speech_detected: out.speech_detected,
                            },
                            Err(err) => WorkerResponse::Error {
                                code: "transcribe_failed".to_string(),
                                message: err.to_string(),
                            },
                        }
                    }
                    Err(err) => WorkerResponse::Error {
                        code: "invalid_audio".to_string(),
                        message: err.to_string(),
                    },
                },
            },
            WorkerRequest::VadFeed { pcm_i16_b64 } => match engine.as_mut() {
                None => WorkerResponse::VadProbs { probs: Vec::new() },
                Some(eng) => match decode_pcm_i16_b64(&pcm_i16_b64) {
                    Ok(pcm) => match eng.vad_feed_i16(&pcm) {
                        Ok(probs) => WorkerResponse::VadProbs { probs },
                        Err(err) => WorkerResponse::Error {
                            code: "vad_failed".to_string(),
                            message: err.to_string(),
                        },
                    },
                    Err(err) => WorkerResponse::Error {
                        code: "invalid_audio".to_string(),
                        message: err.to_string(),
                    },
                },
            },
            WorkerRequest::VadReset => {
                if let Some(eng) = engine.as_mut() {
                    eng.vad_reset();
                }
                WorkerResponse::Ok
            }
        };

        write_worker_response(&mut writer, &response)?;
    }

    drop(engine);
    Ok(())
}

fn write_worker_response(writer: &mut impl Write, resp: &WorkerResponse) -> Result<(), String> {
    let mut encoded = serde_json::to_string(resp).map_err(|e| e.to_string())?;
    encoded.push('\n');
    writer
        .write_all(encoded.as_bytes())
        .and_then(|()| writer.flush())
        .map_err(|e| format!("worker stdout write failed: {e}"))
}

/// Host-side client owning one isolated `--speech-worker` child process.
pub struct SpeechWorkerClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    loaded: Option<WorkerLoadedInfo>,
    loaded_acceleration: SpeechAcceleration,
}

impl SpeechWorkerClient {
    /// Spawns a fresh isolated worker process and loads the specified model.
    pub async fn spawn_and_load(
        model_id: String,
        artifact_dir: &Path,
        library_path: &Path,
        model_path: &Path,
        vad_path: Option<&Path>,
        acceleration: SpeechAcceleration,
    ) -> SpeechResult<Self> {
        let exe = std::env::var_os("VIBEX_SPEECH_WORKER_EXE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("vibex-desktop"))
            });

        Self::spawn_and_load_with_exe(
            &exe,
            model_id,
            artifact_dir,
            library_path,
            model_path,
            vad_path,
            acceleration,
        )
        .await
    }

    async fn spawn_and_load_with_exe(
        exe: &Path,
        model_id: String,
        artifact_dir: &Path,
        library_path: &Path,
        model_path: &Path,
        vad_path: Option<&Path>,
        acceleration: SpeechAcceleration,
    ) -> SpeechResult<Self> {
        let mut cmd = Command::new(exe);
        vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
        cmd.arg(SPEECH_WORKER_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut child = spawn_worker_command(cmd).map_err(|e| {
            SpeechError::Runtime(format!(
                "failed to spawn speech worker `{}`: {e}",
                exe.display()
            ))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| SpeechError::Runtime("speech worker stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SpeechError::Runtime("speech worker stdout unavailable".to_string()))?;

        let mut client = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            loaded: None,
            loaded_acceleration: acceleration,
        };

        let resp = client
            .rpc(
                &WorkerRequest::Load {
                    artifact_dir: artifact_dir.to_string_lossy().into_owned(),
                    library_path: library_path.to_string_lossy().into_owned(),
                    model_path: model_path.to_string_lossy().into_owned(),
                    vad_path: vad_path.map(|p| p.to_string_lossy().into_owned()),
                    acceleration,
                },
                WORKER_LOAD_TIMEOUT,
            )
            .await?;

        match resp {
            WorkerResponse::Loaded {
                backend_used,
                vad_loaded,
                load_ms,
            } => {
                client.loaded = Some(WorkerLoadedInfo {
                    model_id,
                    backend_used,
                    vad_loaded,
                    load_ms,
                });
                Ok(client)
            }
            WorkerResponse::Error { message, .. } => Err(SpeechError::Runtime(message)),
            _ => Err(SpeechError::Runtime(
                "unexpected response from speech worker during load".to_string(),
            )),
        }
    }

    pub fn loaded_info(&self) -> Option<&WorkerLoadedInfo> {
        self.loaded.as_ref()
    }

    pub fn matches(&self, model_id: &str, acceleration: SpeechAcceleration) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|info| info.model_id == model_id)
            && self.loaded_acceleration == acceleration
    }

    pub async fn transcribe(
        &mut self,
        pcm_16k: &[i16],
        language: Option<&str>,
        use_vad: bool,
    ) -> SpeechResult<WorkerTranscriptResult> {
        let resp = self
            .rpc(
                &WorkerRequest::Transcribe {
                    pcm_i16_b64: encode_pcm_i16_b64(pcm_16k),
                    language: language.map(str::to_string),
                    use_vad,
                },
                WORKER_TRANSCRIBE_TIMEOUT,
            )
            .await?;
        match resp {
            WorkerResponse::Transcript {
                text,
                detected_language,
                duration_ms,
                speech_detected,
            } => Ok(WorkerTranscriptResult {
                text,
                detected_language,
                duration_ms,
                speech_detected,
            }),
            WorkerResponse::Error { message, .. } => Err(SpeechError::Runtime(message)),
            _ => Err(SpeechError::Runtime(
                "unexpected response from speech worker during transcribe".to_string(),
            )),
        }
    }

    pub async fn vad_feed(&mut self, pcm_16k: &[i16]) -> SpeechResult<Vec<f32>> {
        let resp = self
            .rpc(
                &WorkerRequest::VadFeed {
                    pcm_i16_b64: encode_pcm_i16_b64(pcm_16k),
                },
                WORKER_VAD_TIMEOUT,
            )
            .await?;
        match resp {
            WorkerResponse::VadProbs { probs } => Ok(probs),
            WorkerResponse::Error { message, .. } => Err(SpeechError::Runtime(message)),
            _ => Ok(Vec::new()),
        }
    }

    pub async fn vad_reset(&mut self) {
        let _ = self.rpc(&WorkerRequest::VadReset, WORKER_VAD_TIMEOUT).await;
    }

    /// Immediately terminates the worker subprocess via `SIGKILL` / `TerminateProcess`
    /// so the OS reclaims model RAM/VRAM instantly without teardown crashes.
    pub async fn kill_now(&mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        self.loaded = None;
    }

    async fn rpc(
        &mut self,
        req: &WorkerRequest,
        timeout: Duration,
    ) -> SpeechResult<WorkerResponse> {
        let mut line =
            serde_json::to_string(req).map_err(|e| SpeechError::Runtime(e.to_string()))?;
        line.push('\n');

        let io_fut = async {
            self.stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|e| SpeechError::Runtime(format!("worker write failed: {e}")))?;
            self.stdin
                .flush()
                .await
                .map_err(|e| SpeechError::Runtime(format!("worker flush failed: {e}")))?;

            let mut resp_line = String::new();
            let n = self
                .stdout
                .read_line(&mut resp_line)
                .await
                .map_err(|e| SpeechError::Runtime(format!("worker read failed: {e}")))?;
            if n == 0 {
                return Err(SpeechError::Runtime(
                    "speech worker exited unexpectedly".to_string(),
                ));
            }
            serde_json::from_str::<WorkerResponse>(resp_line.trim())
                .map_err(|e| SpeechError::Runtime(format!("invalid JSON from speech worker: {e}")))
        };

        match tokio::time::timeout(timeout, io_fut).await {
            Ok(res) => res,
            Err(_) => {
                self.kill_now().await;
                Err(SpeechError::Runtime(
                    "speech worker timed out and was terminated".to_string(),
                ))
            }
        }
    }
}

pub fn encode_pcm_i16_b64(pcm: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(pcm.len() * 2);
    for &sample in pcm {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn decode_pcm_i16_b64(encoded: &str) -> SpeechResult<Vec<i16>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| SpeechError::InvalidConfig(format!("invalid base64 audio: {e}")))?;
    if !bytes.len().is_multiple_of(2) {
        return Err(SpeechError::InvalidConfig(
            "PCM16 byte buffer length must be even".to_string(),
        ));
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_i16_b64_round_trips_samples() {
        let samples = vec![-32768i16, -1234, 0, 567, 32767];
        let b64 = encode_pcm_i16_b64(&samples);
        assert_eq!(decode_pcm_i16_b64(&b64).unwrap(), samples);
    }

    #[test]
    fn worker_spawn_uses_core_pdeathsig_spawner_thread() {
        let source = include_str!("worker.rs");
        let production = source.split("\n#[cfg(test)]").next().unwrap_or(source);
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert!(!production.contains("PR_SET_PDEATHSIG"));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn speech_worker_survives_transient_caller_thread_exit() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-speech-worker.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"op":"load"'*)
      printf '{"status":"loaded","backend_used":"mock","vad_loaded":false,"load_ms":1}\n'
      ;;
    *'"op":"transcribe"'*)
      printf '{"status":"transcript","text":"worker-alive","detected_language":"en","duration_ms":1,"speech_detected":true}\n'
      ;;
    *)
      printf '{"status":"ok"}\n'
      ;;
  esac
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let artifact_dir = dir.path().to_path_buf();
        let lib_path = dir.path().join("libtranscribe.so");
        let model_path = dir.path().join("model.gguf");
        let exe_path = script.clone();

        let handle = tokio::runtime::Handle::current();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let caller_thread = std::thread::spawn(move || {
            let res = handle.block_on(SpeechWorkerClient::spawn_and_load_with_exe(
                &exe_path,
                "mock-model".to_string(),
                &artifact_dir,
                &lib_path,
                &model_path,
                None,
                SpeechAcceleration::Cpu,
            ));
            let _ = tx.send(res);
        });

        let mut client = rx.await.unwrap().unwrap();
        // Wait until the transient OS thread that called spawn_and_load has fully exited.
        tokio::task::spawn_blocking(move || caller_thread.join().unwrap())
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            client.child.try_wait().unwrap().is_none(),
            "speech worker exited prematurely after transient caller thread exited"
        );

        let transcript = client
            .transcribe(&[0i16; 160], Some("en"), false)
            .await
            .expect("speech worker should remain responsive after caller thread exit");
        assert_eq!(transcript.text, "worker-alive");

        client.kill_now().await;
    }
}
