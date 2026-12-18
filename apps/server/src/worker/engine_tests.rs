//! Job engine tests. Tests that run a real process are Unix-only (`cfg(unix)`);
//! everything up to the spawn (admission, limits, uploads, cancel, wipe,
//! receipts, crash recovery, runtime isolation) runs on every platform, and on
//! Windows a fully shipped job fails cleanly with `compute_platform_unsupported`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use vibex_core::workspace_snapshot::{SnapshotGitMode, SnapshotLimits, SnapshotSelection};
use vibex_core::{
    COMPUTE_JOB_CHUNK_BYTES, ComputeExecJobRequest, ComputeExecSubmitRequest,
    ComputeExecUploadChunkRequest, ComputeJobSpec, ComputeJobState, ComputeSnapshotPart,
    ComputeWipeReason, RequestId, compute_codes, hex_sha256,
};

use super::*;

struct TestPlatform;

impl WorkerPlatform for TestPlatform {
    fn os(&self) -> String {
        std::env::consts::OS.to_string()
    }
    fn arch(&self) -> String {
        std::env::consts::ARCH.to_string()
    }
    fn shells(&self) -> Vec<String> {
        vec!["sh".to_string()]
    }
    fn cpus(&self) -> Option<u32> {
        Some(8)
    }
}

fn scratch(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "vibex-engine-{label}-{}",
        RequestId::new().as_str()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn config() -> WorkerConfig {
    let mut config = WorkerConfig::defaults(Some(16));
    config.max_concurrent_jobs = 2;
    config
}

fn engine_with(home: &Path, config: WorkerConfig) -> JobEngine {
    JobEngine::start(home, config, Arc::new(TestPlatform)).unwrap()
}

/// A packed, `gitMode: none` snapshot of `files`, as parts ready to ship.
struct Shipment {
    parts: Vec<ComputeSnapshotPart>,
    paths: Vec<PathBuf>,
    _root: PathBuf,
}

fn ship(files: &[(&str, &[u8])]) -> Shipment {
    let root = scratch("source");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .expect("git is installed");
    assert!(status.success());
    for (path, bytes) in files {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let out = root.join("snapshot");
    let mut options = vibex_workspace_snapshot::PackOptions::new(root.join("staging"));
    options.selection = SnapshotSelection {
        git_mode: SnapshotGitMode::None,
        ..SnapshotSelection::default()
    };
    options.limits = SnapshotLimits::worker();
    let packed = vibex_workspace_snapshot::pack_workspace_snapshot(&repo, &out, &options).unwrap();
    let mut parts = Vec::new();
    let mut paths = Vec::new();
    let manifest_path = out.join("manifest.json");
    let manifest_bytes = std::fs::read(&manifest_path).unwrap();
    parts.push(part("manifest", &manifest_bytes));
    paths.push(manifest_path);
    for part_ref in &packed.manifest.parts {
        let path = out.join("parts").join(&part_ref.part_id);
        parts.push(part(&part_ref.part_id, &std::fs::read(&path).unwrap()));
        paths.push(path);
    }
    Shipment {
        parts,
        paths,
        _root: root,
    }
}

fn part(part_id: &str, bytes: &[u8]) -> ComputeSnapshotPart {
    ComputeSnapshotPart {
        part_id: part_id.to_string(),
        size: bytes.len() as u64,
        sha256: hex_sha256(bytes),
        chunk_count: (bytes.len() as u64)
            .div_ceil(COMPUTE_JOB_CHUNK_BYTES)
            .max(1),
    }
}

fn spec(command: &str) -> ComputeJobSpec {
    ComputeJobSpec {
        command: Some(command.to_string()),
        argv: Vec::new(),
        shell: None,
        cwd: String::new(),
        env: Default::default(),
        timeout_ms: 60_000,
        max_output_bytes: 1024 * 1024,
        max_disk_bytes: 64 * 1024 * 1024,
    }
}

fn submit(
    engine: &JobEngine,
    client: &str,
    key: &str,
    spec: ComputeJobSpec,
    shipment: &Shipment,
) -> ComputeJobView {
    engine
        .submit(
            client,
            ComputeExecSubmitRequest {
                idempotency_key: key.to_string(),
                job: spec,
                parts: shipment.parts.clone(),
            },
        )
        .unwrap()
}

async fn upload_all(
    engine: &JobEngine,
    client: &str,
    job_id: &str,
    shipment: &Shipment,
) -> ComputeJobView {
    let mut last = None;
    for (part, path) in shipment.parts.iter().zip(&shipment.paths) {
        let bytes = std::fs::read(path).unwrap();
        for index in 0..part.chunk_count {
            let start = (index * COMPUTE_JOB_CHUNK_BYTES) as usize;
            let end = (start + COMPUTE_JOB_CHUNK_BYTES as usize).min(bytes.len());
            let chunk = &bytes[start..end];
            last = Some(
                engine
                    .upload_chunk(
                        client,
                        ComputeExecUploadChunkRequest {
                            job_id: job_id.to_string(),
                            part_id: part.part_id.clone(),
                            chunk_index: index,
                            sha256: hex_sha256(chunk),
                            data_base64: base64::engine::general_purpose::STANDARD.encode(chunk),
                        },
                    )
                    .await
                    .unwrap(),
            );
        }
    }
    last.unwrap()
}

async fn wait_for(
    engine: &JobEngine,
    client: &str,
    job_id: &str,
    terminal: bool,
) -> ComputeJobView {
    for _ in 0..600 {
        let view = engine
            .read(
                client,
                &ComputeExecJobRequest {
                    job_id: job_id.to_string(),
                    ..Default::default()
                },
            )
            .unwrap()
            .job;
        if view.state.is_terminal() == terminal
            && (terminal || view.state == ComputeJobState::Running)
        {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job {job_id} did not reach the expected state");
}

#[cfg(unix)]
fn all_output(engine: &JobEngine, client: &str, job_id: &str) -> String {
    engine
        .read(
            client,
            &ComputeExecJobRequest {
                job_id: job_id.to_string(),
                ..Default::default()
            },
        )
        .unwrap()
        .output
        .into_iter()
        .map(|chunk| chunk.text)
        .collect()
}

fn receipt_lines(home: &Path) -> usize {
    std::fs::read_to_string(home.join("receipts.jsonl"))
        .map(|raw| raw.lines().count())
        .unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_checks_limits_env_quota_and_idempotency() {
    let home = scratch("admission");
    let mut config = config();
    config.per_client_queued = 2;
    config.limits.max_timeout_ms = 100_000;
    let engine = engine_with(&home, config);
    let shipment = ship(&[("a.txt", b"a")]);

    let mut denied_env = spec("true");
    denied_env
        .env
        .insert("AWS_SECRET_ACCESS_KEY".to_string(), "x".to_string());
    let error = engine
        .submit(
            "runtime-a",
            ComputeExecSubmitRequest {
                idempotency_key: "k0".to_string(),
                job: denied_env,
                parts: shipment.parts.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(error.code, compute_codes::ENV_DENIED);
    assert!(
        !format!("{error:?}").contains("\"x\""),
        "values are never echoed"
    );

    let mut reserved = spec("true");
    reserved
        .env
        .insert("LD_PRELOAD".to_string(), "/tmp/x.so".to_string());
    assert_eq!(
        engine
            .submit(
                "runtime-a",
                ComputeExecSubmitRequest {
                    idempotency_key: "k0".to_string(),
                    job: reserved,
                    parts: shipment.parts.clone(),
                }
            )
            .unwrap_err()
            .code,
        compute_codes::ENV_DENIED
    );

    let mut long = spec("true");
    long.timeout_ms = 200_000;
    assert_eq!(
        engine
            .submit(
                "runtime-a",
                ComputeExecSubmitRequest {
                    idempotency_key: "k0".to_string(),
                    job: long,
                    parts: shipment.parts.clone(),
                }
            )
            .unwrap_err()
            .code,
        compute_codes::LIMIT_EXCEEDED
    );

    let mut huge = shipment.parts.clone();
    huge[0].size = 64 * 1024 * 1024 * 1024;
    huge[0].chunk_count = huge[0].size.div_ceil(COMPUTE_JOB_CHUNK_BYTES);
    assert_eq!(
        engine
            .submit(
                "runtime-a",
                ComputeExecSubmitRequest {
                    idempotency_key: "k0".to_string(),
                    job: spec("true"),
                    parts: huge,
                }
            )
            .unwrap_err()
            .code,
        compute_codes::LIMIT_EXCEEDED
    );
    let mut no_manifest = shipment.parts.clone();
    no_manifest.remove(0);
    assert_eq!(
        engine
            .submit(
                "runtime-a",
                ComputeExecSubmitRequest {
                    idempotency_key: "k0".to_string(),
                    job: spec("true"),
                    parts: no_manifest,
                }
            )
            .unwrap_err()
            .code,
        compute_codes::UPLOAD_INVALID
    );

    // The same key and job is the same job; a different job under it is a
    // conflict.
    let first = submit(&engine, "runtime-a", "k1", spec("true"), &shipment);
    let again = submit(&engine, "runtime-a", "k1", spec("true"), &shipment);
    assert_eq!(first.job_id, again.job_id);
    assert_eq!(
        engine
            .submit(
                "runtime-a",
                ComputeExecSubmitRequest {
                    idempotency_key: "k1".to_string(),
                    job: spec("false"),
                    parts: shipment.parts.clone(),
                }
            )
            .unwrap_err()
            .code,
        compute_codes::IDEMPOTENCY_CONFLICT
    );
    // Keys are per runtime: another runtime's identical key is its own job.
    let other = submit(&engine, "runtime-b", "k1", spec("true"), &shipment);
    assert_ne!(other.job_id, first.job_id);

    // Per-runtime waiting quota.
    submit(&engine, "runtime-a", "k2", spec("true"), &shipment);
    let error = engine
        .submit(
            "runtime-a",
            ComputeExecSubmitRequest {
                idempotency_key: "k3".to_string(),
                job: spec("true"),
                parts: shipment.parts.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(error.code, compute_codes::CLIENT_QUOTA_EXCEEDED);
    assert!(error_is_retryable(&error.code));

    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_runtime_never_sees_or_controls_another_runtimes_job() {
    let home = scratch("isolation");
    let engine = engine_with(&home, config());
    let shipment = ship(&[("a.txt", b"a")]);
    let job = submit(&engine, "runtime-a", "k", spec("true"), &shipment);
    let request = ComputeExecJobRequest {
        job_id: job.job_id.clone(),
        ..Default::default()
    };
    assert_eq!(
        engine.read("runtime-b", &request).unwrap_err().code,
        compute_codes::JOB_NOT_FOUND
    );
    assert_eq!(
        engine
            .cancel("runtime-b", &job.job_id)
            .await
            .unwrap_err()
            .code,
        compute_codes::JOB_NOT_FOUND
    );
    assert_eq!(
        engine.release("runtime-b", &job.job_id).unwrap_err().code,
        compute_codes::JOB_NOT_FOUND
    );
    let chunk = ComputeExecUploadChunkRequest {
        job_id: job.job_id.clone(),
        part_id: "manifest".to_string(),
        chunk_index: 0,
        sha256: hex_sha256(b""),
        data_base64: String::new(),
    };
    assert_eq!(
        engine
            .upload_chunk("runtime-b", chunk)
            .await
            .unwrap_err()
            .code,
        compute_codes::JOB_NOT_FOUND
    );
    assert!(engine.list_jobs("runtime-b").jobs.is_empty());
    assert_eq!(engine.list_jobs("runtime-a").jobs.len(), 1);
    assert_eq!(engine.queue("runtime-b").mine, 0);
    assert_eq!(engine.queue("runtime-a").mine, 1);
    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_chunks_are_refused_and_a_cancel_while_receiving_wipes_with_a_receipt() {
    let home = scratch("receiving");
    let engine = engine_with(&home, config());
    let shipment = ship(&[("a.txt", b"hello")]);
    let job = submit(&engine, "runtime-a", "k", spec("true"), &shipment);
    assert_eq!(job.state, ComputeJobState::Receiving);
    let manifest = std::fs::read(&shipment.paths[0]).unwrap();
    let corrupt = ComputeExecUploadChunkRequest {
        job_id: job.job_id.clone(),
        part_id: "manifest".to_string(),
        chunk_index: 0,
        sha256: hex_sha256(b"something else"),
        data_base64: base64::engine::general_purpose::STANDARD.encode(&manifest),
    };
    let error = engine.upload_chunk("runtime-a", corrupt).await.unwrap_err();
    assert_eq!(error.code, compute_codes::CHUNK_CORRUPT);
    assert!(
        format!(
            "{:?}",
            ComputeExecUploadChunkRequest {
                job_id: job.job_id.clone(),
                part_id: "manifest".to_string(),
                chunk_index: 0,
                sha256: String::new(),
                data_base64: "c2VjcmV0".to_string(),
            }
        )
        .contains("data_base64_len")
    );
    let out_of_range = ComputeExecUploadChunkRequest {
        job_id: job.job_id.clone(),
        part_id: "manifest".to_string(),
        chunk_index: 99,
        sha256: hex_sha256(&manifest),
        data_base64: base64::engine::general_purpose::STANDARD.encode(&manifest),
    };
    assert_eq!(
        engine
            .upload_chunk("runtime-a", out_of_range)
            .await
            .unwrap_err()
            .code,
        compute_codes::UPLOAD_INVALID
    );
    // One good chunk lands on disk, then the job is cancelled.
    let good = ComputeExecUploadChunkRequest {
        job_id: job.job_id.clone(),
        part_id: "manifest".to_string(),
        chunk_index: 0,
        sha256: hex_sha256(&manifest),
        data_base64: base64::engine::general_purpose::STANDARD.encode(&manifest),
    };
    let view = engine.upload_chunk("runtime-a", good).await.unwrap();
    assert_eq!(view.received_bytes, manifest.len() as u64);

    let cancelled = engine.cancel("runtime-a", &job.job_id).await.unwrap();
    assert_eq!(cancelled.state, ComputeJobState::Cancelled);
    let receipt = cancelled.receipt.expect("a cancelled job has a receipt");
    assert_eq!(receipt.reason, ComputeWipeReason::Cancelled);
    assert!(receipt.verified_absent);
    assert!(
        receipt.removed_bytes >= manifest.len() as u64,
        "the manifest chunk and job metadata were removed"
    );
    assert_eq!(receipt.received_bytes, manifest.len() as u64);
    assert_eq!(
        receipt.manifest_sha256.as_deref(),
        Some(shipment.parts[0].sha256.as_str())
    );
    assert!(!home.join("jobs").join(&job.job_id).exists());
    assert_eq!(receipt_lines(&home), 1);
    // A cancelled job no longer takes chunks.
    let late = ComputeExecUploadChunkRequest {
        job_id: job.job_id.clone(),
        part_id: "manifest".to_string(),
        chunk_index: 0,
        sha256: hex_sha256(&manifest),
        data_base64: base64::engine::general_purpose::STANDARD.encode(&manifest),
    };
    assert_eq!(
        engine
            .upload_chunk("runtime-a", late)
            .await
            .unwrap_err()
            .code,
        compute_codes::JOB_STATE_CONFLICT
    );
    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(home);
}

/// Receipts from jobs finishing at the same time never interleave, and a
/// rotation racing with appends leaves only whole lines.
#[test]
fn concurrent_receipt_appends_and_rotation_keep_whole_lines() {
    let home = scratch("receipts");
    let path = home.join("receipts.jsonl");
    let lock = Arc::new(std::sync::Mutex::new(()));
    let threads = (0..8)
        .map(|thread| {
            let path = path.clone();
            let lock = lock.clone();
            std::thread::spawn(move || {
                for index in 0..40 {
                    let line = ReceiptLine {
                        client: format!("runtime-{thread}"),
                        state: ComputeJobState::Succeeded,
                        created_at_ms: index,
                        exit_code: Some(0),
                        signal: None,
                        error_code: None,
                        output_bytes: 0,
                        receipt: ComputeWipeReceipt {
                            job_id: format!("job-{thread}-{index}"),
                            reason: ComputeWipeReason::Completed,
                            removed_files: 1,
                            removed_dirs: 1,
                            removed_symlinks: 0,
                            removed_bytes: 1,
                            manifest_sha256: None,
                            received_bytes: 0,
                            verified_absent: true,
                            wiped_at_ms: index,
                            error_code: None,
                        },
                    };
                    append_receipt_bounded(&path, &lock, &line, 8 * 1024, 20).unwrap();
                }
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread.join().unwrap();
    }
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.ends_with('\n'));
    for line in raw.lines() {
        serde_json::from_str::<ReceiptLine>(line).unwrap_or_else(|_| panic!("torn line: {line}"));
    }
    let leftovers = std::fs::read_dir(&home)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        })
        .count();
    assert_eq!(leftovers, 0, "no temporary file is left behind");
    let _ = std::fs::remove_dir_all(home);
}

/// A worker that crashed leaves job directories behind. The next start wipes
/// each one, reports it as a `lost` job (never re-run) with a
/// `crash_recovery` receipt to the runtime that owned it, and remembers that
/// receipt across another restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_wipes_what_a_crash_left_and_reports_it_lost() {
    let home = scratch("crash");
    let job_dir = home.join("jobs").join("job-crashed");
    std::fs::create_dir_all(job_dir.join("ws/src")).unwrap();
    std::fs::write(job_dir.join("ws/src/main.rs"), b"fn main() {}").unwrap();
    std::fs::create_dir_all(home.join("jobs-meta")).unwrap();
    std::fs::write(
        home.join("jobs-meta").join("job-crashed.json"),
        serde_json::to_vec(&serde_json::json!({
            "jobId": "job-crashed",
            "client": "runtime-a",
            "manifestSha256": "ab".repeat(32),
            "createdAtMs": 1,
        }))
        .unwrap(),
    )
    .unwrap();
    // A stray directory without metadata is wiped too, attributed to nobody,
    // and metadata whose directory is already gone is dropped.
    std::fs::create_dir_all(home.join("jobs").join("stray")).unwrap();
    std::fs::write(home.join("jobs-meta").join("orphan.json"), b"{}").unwrap();

    let engine = engine_with(&home, config());
    assert!(!job_dir.exists());
    assert!(!home.join("jobs").join("stray").exists());
    let jobs = engine.list_jobs("runtime-a").jobs;
    assert_eq!(jobs.len(), 1);
    let lost = &jobs[0];
    assert_eq!(lost.state, ComputeJobState::Lost);
    let receipt = lost.receipt.as_ref().unwrap();
    assert_eq!(receipt.reason, ComputeWipeReason::CrashRecovery);
    assert!(receipt.verified_absent);
    assert_eq!(receipt.removed_files, 1);
    assert_eq!(receipt.removed_bytes, 12, "main.rs");
    assert_eq!(
        std::fs::read_dir(home.join("jobs-meta")).unwrap().count(),
        0,
        "no metadata survives the sweep"
    );
    assert!(engine.list_jobs("runtime-b").jobs.is_empty());
    assert!(engine.unavailable_reason().is_none());
    engine.shutdown().await;
    drop(engine);

    // Restarted again: the receipt is still reported, nothing is re-run.
    let engine = engine_with(&home, config());
    let jobs = engine.list_jobs("runtime-a").jobs;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].state, ComputeJobState::Lost);
    assert_eq!(
        jobs[0].receipt.as_ref().unwrap().reason,
        ComputeWipeReason::CrashRecovery
    );
    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_runtime_that_stays_away_past_the_grace_period_loses_its_jobs() {
    let home = scratch("disconnect");
    let mut config = config();
    config.disconnect_grace = Duration::from_millis(200);
    let engine = engine_with(&home, config);
    let shipment = ship(&[("a.txt", b"a")]);
    engine.client_connected("runtime-a");
    let job = submit(&engine, "runtime-a", "k", spec("true"), &shipment);
    // A short drop followed by a reconnect keeps the job.
    engine.client_disconnected("runtime-a");
    engine.client_connected("runtime-a");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        engine.list_jobs("runtime-a").jobs[0].state,
        ComputeJobState::Receiving
    );
    engine.client_disconnected("runtime-a");
    let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
    assert_eq!(view.state, ComputeJobState::Cancelled);
    assert_eq!(
        view.receipt.unwrap().reason,
        ComputeWipeReason::Disconnected
    );
    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revocation_stalls_and_shutdown_all_wipe_open_jobs() {
    let home = scratch("revoke");
    let mut config = config();
    config.upload_idle_timeout = Duration::from_millis(50);
    let engine = engine_with(&home, config);
    let shipment = ship(&[("a.txt", b"a")]);
    let revoked = submit(&engine, "runtime-a", "k", spec("true"), &shipment);
    engine.client_revoked("runtime-a").await;
    let view = wait_for(&engine, "runtime-a", &revoked.job_id, true).await;
    assert_eq!(view.receipt.unwrap().reason, ComputeWipeReason::Revoked);

    let stalled = submit(&engine, "runtime-b", "k", spec("true"), &shipment);
    tokio::time::sleep(Duration::from_millis(100)).await;
    engine.maintain();
    let view = wait_for(&engine, "runtime-b", &stalled.job_id, true).await;
    assert_eq!(view.state, ComputeJobState::Failed);
    assert_eq!(
        view.error_code.as_deref(),
        Some(compute_codes::UPLOAD_STALLED)
    );
    assert_eq!(
        view.receipt.unwrap().reason,
        ComputeWipeReason::LimitExceeded
    );

    let open = submit(&engine, "runtime-c", "k", spec("true"), &shipment);
    engine.shutdown().await;
    let view = wait_for(&engine, "runtime-c", &open.job_id, true).await;
    assert_eq!(view.receipt.unwrap().reason, ComputeWipeReason::Shutdown);
    assert_eq!(
        engine
            .submit(
                "runtime-c",
                ComputeExecSubmitRequest {
                    idempotency_key: "new".to_string(),
                    job: spec("true"),
                    parts: shipment.parts.clone(),
                }
            )
            .unwrap_err()
            .code,
        compute_codes::WORKER_SHUTTING_DOWN
    );
    assert_eq!(receipt_lines(&home), 3);
    let _ = std::fs::remove_dir_all(home);
}

/// On a platform without process-group support the whole pipeline up to the
/// spawn still runs, and the job ends `failed` with a clear code and a
/// verified wipe.
#[cfg(not(unix))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_unix_a_shipped_job_fails_cleanly_and_is_wiped() {
    let home = scratch("windows");
    let engine = engine_with(&home, config());
    let shipment = ship(&[("a.txt", b"hello"), ("src/lib.rs", b"pub fn f() {}")]);
    let job = submit(&engine, "runtime-a", "k", spec("type a.txt"), &shipment);
    upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
    let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
    assert_eq!(view.state, ComputeJobState::Failed);
    assert_eq!(
        view.error_code.as_deref(),
        Some(compute_codes::PLATFORM_UNSUPPORTED)
    );
    let receipt = view.receipt.unwrap();
    assert!(receipt.verified_absent);
    assert_eq!(receipt.reason, ComputeWipeReason::Completed);
    assert!(
        receipt.removed_files >= 2,
        "the materialised workspace was wiped"
    );
    assert!(!home.join("jobs").join(&job.job_id).exists());
    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(home);
}

#[cfg(unix)]
mod unix {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_job_runs_in_its_private_dir_streams_output_and_is_wiped() {
        let home = scratch("lifecycle");
        let engine = engine_with(&home, config());
        let shipment = ship(&[("a.txt", b"shipped"), ("src/lib.rs", b"pub fn f() {}")]);
        let mut job_spec = spec(
            "cat a.txt; echo; echo err >&2; pwd; echo \"home=$HOME\"; \
             echo \"secret=${AWS_SECRET_ACCESS_KEY:-unset}\"; echo \"$RUST_LOG\"; \
             mkdir -p out && echo built > out/x; exit 3",
        );
        job_spec
            .env
            .insert("RUST_LOG".to_string(), "debug".to_string());
        let job = submit(&engine, "runtime-a", "k", job_spec, &shipment);
        upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
        let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
        assert_eq!(view.state, ComputeJobState::Failed);
        assert_eq!(view.exit_code, Some(3));
        let output = all_output(&engine, "runtime-a", &job.job_id);
        assert!(output.contains("shipped"), "{output}");
        assert!(output.contains("err"), "{output}");
        let job_dir = home.join("jobs").join(&job.job_id);
        assert!(
            output.contains("/ws\n"),
            "runs in the job workspace: {output}"
        );
        assert!(
            output.contains("home=") && output.contains("/home"),
            "{output}"
        );
        assert!(
            output.contains("secret=unset"),
            "the worker's own environment is not inherited: {output}"
        );
        assert!(output.contains("debug"), "{output}");
        let receipt = view.receipt.unwrap();
        assert!(receipt.verified_absent);
        assert_eq!(receipt.reason, ComputeWipeReason::Completed);
        // a.txt, src/lib.rs, out/x
        assert!(receipt.removed_files >= 3, "{receipt:?}");
        assert!(
            !home
                .join("jobs-meta")
                .join(format!("{}.json", job.job_id))
                .exists(),
            "the job's metadata is gone with it"
        );
        assert!(!job_dir.exists());
        assert_eq!(
            engine.list_jobs("runtime-a").jobs[0].state,
            ComputeJobState::Failed
        );
        // Releasing drops the output; the receipt stays listed.
        let released = engine.release("runtime-a", &job.job_id).unwrap();
        assert!(released.receipt.is_some());
        assert!(all_output(&engine, "runtime-a", &job.job_id).is_empty());
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_wall_clock_limit_kills_the_tree_and_reports_timed_out() {
        let home = scratch("timeout");
        let engine = engine_with(&home, config());
        let shipment = ship(&[("a.txt", b"a")]);
        let mut job_spec = spec("sleep 30");
        job_spec.timeout_ms = 1_000;
        let job = submit(&engine, "runtime-a", "k", job_spec, &shipment);
        upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
        let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
        assert_eq!(view.state, ComputeJobState::TimedOut);
        assert_eq!(view.receipt.unwrap().reason, ComputeWipeReason::TimedOut);
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn output_beyond_the_limit_keeps_only_the_newest_bytes() {
        let home = scratch("output");
        let engine = engine_with(&home, config());
        let shipment = ship(&[("a.txt", b"a")]);
        let mut job_spec = spec("i=0; while [ $i -lt 400 ]; do echo line-$i; i=$((i+1)); done");
        job_spec.max_output_bytes = 512;
        let job = submit(&engine, "runtime-a", "k", job_spec, &shipment);
        upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
        let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
        assert_eq!(view.state, ComputeJobState::Succeeded);
        assert!(view.output_bytes > 512);
        let read = engine
            .read(
                "runtime-a",
                &ComputeExecJobRequest {
                    job_id: job.job_id.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(read.truncated_before, view.output_bytes - 512);
        let text: String = read
            .output
            .iter()
            .map(|chunk| chunk.text.as_str())
            .collect();
        assert!(text.ends_with("line-399\n"), "{text}");
        assert!(!text.contains("line-0\n"));
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn writing_past_the_disk_quota_fails_the_job() {
        let home = scratch("disk");
        let engine = engine_with(&home, config());
        let shipment = ship(&[("a.txt", b"a")]);
        let mut job_spec = spec("head -c 3000000 /dev/zero > big.bin; sleep 20");
        job_spec.max_disk_bytes = 1024 * 1024;
        let job = submit(&engine, "runtime-a", "k", job_spec, &shipment);
        upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
        let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
        assert_eq!(view.state, ComputeJobState::Failed);
        assert_eq!(
            view.error_code.as_deref(),
            Some(compute_codes::DISK_QUOTA_EXCEEDED)
        );
        let receipt = view.receipt.unwrap();
        assert_eq!(receipt.reason, ComputeWipeReason::LimitExceeded);
        // The sampler may stop `head` part-way through the 3 MB, so the wipe
        // only promises to have removed more than the quota that tripped it.
        assert!(
            receipt.removed_bytes > 1024 * 1024,
            "removed {} bytes",
            receipt.removed_bytes
        );
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(home);
    }

    /// Cancel kills the whole tree, grandchildren included, before the wipe.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_kills_the_process_tree_then_wipes() {
        let home = scratch("cancel");
        let engine = engine_with(&home, config());
        let shipment = ship(&[("a.txt", b"a")]);
        let job = submit(
            &engine,
            "runtime-a",
            "k",
            spec("sleep 300 & echo grandchild=$!; wait"),
            &shipment,
        );
        upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
        wait_for(&engine, "runtime-a", &job.job_id, false).await;
        let mut pid = None;
        for _ in 0..100 {
            let output = all_output(&engine, "runtime-a", &job.job_id);
            if let Some(value) = output
                .lines()
                .find_map(|line| line.strip_prefix("grandchild="))
            {
                pid = value.trim().parse::<i32>().ok();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let pid = pid.expect("the job printed its grandchild");
        let view = engine.cancel("runtime-a", &job.job_id).await.unwrap();
        assert_eq!(view.state, ComputeJobState::Cancelled);
        assert!(view.receipt.unwrap().verified_absent);
        // SAFETY: probing a pid with signal 0 sends nothing.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "the grandchild must be dead after cancel");
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cwd_that_escapes_through_a_link_is_refused() {
        let home = scratch("cwd");
        let engine = engine_with(&home, config());
        let root = scratch("link-source");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(repo.join("a.txt"), b"a").unwrap();
        std::os::unix::fs::symlink("/", repo.join("escape")).unwrap();
        let out = root.join("snapshot");
        let mut options = vibex_workspace_snapshot::PackOptions::new(root.join("staging"));
        options.selection = SnapshotSelection {
            git_mode: SnapshotGitMode::None,
            ..SnapshotSelection::default()
        };
        let packed =
            vibex_workspace_snapshot::pack_workspace_snapshot(&repo, &out, &options).unwrap();
        let mut shipment = Shipment {
            parts: Vec::new(),
            paths: Vec::new(),
            _root: root,
        };
        shipment.paths.push(out.join("manifest.json"));
        shipment.parts.push(part(
            "manifest",
            &std::fs::read(out.join("manifest.json")).unwrap(),
        ));
        for part_ref in &packed.manifest.parts {
            let path = out.join("parts").join(&part_ref.part_id);
            shipment
                .parts
                .push(part(&part_ref.part_id, &std::fs::read(&path).unwrap()));
            shipment.paths.push(path);
        }
        let mut job_spec = spec("ls");
        job_spec.cwd = "escape".to_string();
        let job = submit(&engine, "runtime-a", "k", job_spec, &shipment);
        upload_all(&engine, "runtime-a", &job.job_id, &shipment).await;
        let view = wait_for(&engine, "runtime-a", &job.job_id, true).await;
        assert_eq!(view.state, ComputeJobState::Failed);
        assert_eq!(
            view.error_code.as_deref(),
            Some(compute_codes::PATH_INVALID)
        );
        assert!(view.receipt.unwrap().verified_absent);
        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(home);
    }
}
