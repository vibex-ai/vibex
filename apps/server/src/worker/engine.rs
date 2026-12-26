//! The compute worker's ephemeral job engine (issue #45, Phase 2).
//!
//! A job is declared by `device.exec.submit`, receives its workspace snapshot
//! chunk by chunk into `<worker home>/jobs/<jobId>/snapshot/`, is materialised
//! into `jobs/<jobId>/ws/`, runs there with a private `HOME`/`TMPDIR` under the
//! same job directory and a scrubbed environment, and is wiped afterwards. The
//! wipe produces a [`ComputeWipeReceipt`], appended to `receipts.jsonl` and
//! returned to the runtime that owns the job. Nothing else outlives a job:
//! output stays in memory for a bounded time, and a worker restart wipes any
//! job directory it finds and reports the job `lost`, never re-running it.
//!
//! Every method takes the calling runtime's id (its pinned `serverId`); a job
//! is visible to, and controllable by, that runtime only.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt as _;
use tokio::sync::watch;
use vibex_core::{
    COMPUTE_JOB_CHUNK_BYTES, COMPUTE_JOB_MANIFEST_PART_ID, COMPUTE_JOB_MAX_IDEMPOTENCY_KEY_CHARS,
    COMPUTE_JOB_MAX_PARTS, COMPUTE_JOB_READ_MAX_BYTES, ComputeExecJobRequest,
    ComputeExecListJobsResponse, ComputeExecReadResponse, ComputeExecSubmitRequest,
    ComputeExecUploadChunkRequest, ComputeJobSpec, ComputeJobState, ComputeJobView,
    ComputeOutputStream, ComputeSnapshotPart, ComputeWipeReason, ComputeWipeReceipt,
    ComputeWorkerQueue, ErrorCategory, VibexError, VibexResult, compute_codes, hex_sha256,
    unix_timestamp_ms,
};

use super::config::WorkerConfig;
use super::jobfs::{self, WipeStats};
use super::output::OutputLog;
use super::platform::WorkerPlatform;
use super::process::{self, ExitInfo, SpawnPlan};

const JOBS_DIR: &str = "jobs";
const RECEIPTS_FILE: &str = "receipts.jsonl";
/// Per-job metadata lives beside the job directories, never inside one: a
/// job can rewrite anything in its own directory.
const JOBS_META_DIR: &str = "jobs-meta";
/// The receipt ledger is rewritten to its newest entries past this size.
const RECEIPTS_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum tail window read from `receipts.jsonl` during startup loading.
const RECEIPTS_LOAD_MAX_BYTES: u64 = 4 * 1024 * 1024;
const RECEIPTS_KEEP: usize = 500;
const JOB_META_MAX_BYTES: u64 = 4096;
/// Finished jobs remembered per runtime (without output past retention).
const FINISHED_KEEP_PER_CLIENT: usize = 64;
const FINISHED_FORGET_AFTER_MS: i64 = 24 * 60 * 60 * 1000;
const DISK_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const DISK_MAX_ENTRIES: u64 = 1_000_000;
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(5);
/// How long a `cancel` waits for the kill and the wipe.
const CANCEL_WAIT: Duration = Duration::from_secs(45);
const DRAIN_WAIT: Duration = Duration::from_secs(2);

fn job_error(code: &'static str, message: impl Into<String>) -> VibexError {
    VibexError::validation(code, message)
}

fn not_found() -> VibexError {
    // The same answer for a job that never existed and one that belongs to
    // another runtime: existence is not disclosed across runtimes.
    VibexError::new(
        ErrorCategory::Validation,
        compute_codes::JOB_NOT_FOUND,
        "no such job for this runtime",
    )
}

/// Whether a failure is worth retrying later as-is.
pub fn error_is_retryable(code: &str) -> bool {
    matches!(
        code,
        compute_codes::QUEUE_FULL
            | compute_codes::CLIENT_QUOTA_EXCEEDED
            | compute_codes::CHUNK_CORRUPT
    )
}

#[derive(Debug)]
struct PartProgress {
    part: ComputeSnapshotPart,
    received: Vec<bool>,
    received_count: u64,
}

impl PartProgress {
    fn complete(&self) -> bool {
        self.received_count == self.part.chunk_count
    }
}

struct Job {
    id: String,
    client: String,
    idempotency_key: String,
    fingerprint: String,
    spec: ComputeJobSpec,
    parts: Vec<PartProgress>,
    manifest_sha256: String,
    state: ComputeJobState,
    seq: u64,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    exit: ExitInfo,
    error_code: Option<String>,
    received_bytes: u64,
    expected_bytes: u64,
    output: Option<Arc<Mutex<OutputLog>>>,
    output_bytes: u64,
    stop: watch::Sender<Option<ComputeWipeReason>>,
    /// Held while a chunk is written and while the job is wiped, so the two
    /// never interleave.
    io: Arc<tokio::sync::Mutex<()>>,
    receipt: Option<ComputeWipeReceipt>,
    last_activity_ms: i64,
    /// A runner task owns this job's teardown.
    running: bool,
    /// Teardown has started; nobody else may start it.
    finishing: bool,
}

fn job_output_total_bytes(output: &Mutex<OutputLog>) -> u64 {
    output
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .total_bytes()
}

fn push_job_output(output: &Mutex<OutputLog>, stream: ComputeOutputStream, bytes: &[u8]) {
    output
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(stream, bytes);
}

impl Job {
    fn view(&self, queue_position: Option<u32>) -> ComputeJobView {
        let output_bytes = self
            .output
            .as_deref()
            .map(job_output_total_bytes)
            .unwrap_or(self.output_bytes);
        ComputeJobView {
            job_id: self.id.clone(),
            state: self.state,
            queue_position,
            created_at_ms: self.created_at_ms,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            exit_code: self.exit.code,
            signal: self.exit.signal,
            error_code: self.error_code.clone(),
            output_bytes,
            received_bytes: self.received_bytes,
            expected_bytes: self.expected_bytes,
            receipt: self.receipt.clone(),
        }
    }
}

#[derive(Default)]
struct State {
    jobs: HashMap<String, Job>,
    next_seq: u64,
    unhealthy: Option<String>,
    shutting_down: bool,
    connected: HashMap<String, bool>,
    connection_generation: HashMap<String, u64>,
    last_start: HashMap<String, u64>,
}

impl State {
    fn queue_position(&self, job: &Job) -> Option<u32> {
        (job.state == ComputeJobState::Queued).then(|| {
            let ahead = self
                .jobs
                .values()
                .filter(|other| {
                    other.state == ComputeJobState::Queued
                        && !other.finishing
                        && other.seq < job.seq
                })
                .count();
            u32::try_from(ahead).unwrap_or(u32::MAX)
        })
    }

    fn view(&self, job: &Job) -> ComputeJobView {
        job.view(self.queue_position(job))
    }
}

struct Inner {
    jobs_dir: PathBuf,
    meta_dir: PathBuf,
    receipts_path: PathBuf,
    /// Serialises every append to (and rotation of) `receipts.jsonl`.
    receipts_lock: Arc<Mutex<()>>,
    config: WorkerConfig,
    platform: Arc<dyn WorkerPlatform>,
    state: Mutex<State>,
    /// Bumped on every job state change.
    changed: watch::Sender<u64>,
}

/// Shared handle to the engine; cheap to clone.
#[derive(Clone)]
pub struct JobEngine {
    inner: Arc<Inner>,
}

/// On-disk metadata a crash sweep needs to attribute a job directory.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobMeta {
    job_id: String,
    client: String,
    manifest_sha256: String,
    created_at_ms: i64,
    #[serde(default)]
    pgid: Option<i32>,
}

/// One line of `receipts.jsonl`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReceiptLine {
    client: String,
    state: ComputeJobState,
    created_at_ms: i64,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    signal: Option<i32>,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    output_bytes: u64,
    receipt: ComputeWipeReceipt,
}

enum RunOutcome {
    Exited(ExitInfo),
    TimedOut,
    Stopped(ComputeWipeReason),
    DiskQuota,
}

fn stop_outcome(reason: ComputeWipeReason) -> (ComputeJobState, Option<&'static str>) {
    match reason {
        ComputeWipeReason::LimitExceeded => {
            (ComputeJobState::Failed, Some(compute_codes::UPLOAD_STALLED))
        }
        _ => (ComputeJobState::Cancelled, None),
    }
}

impl JobEngine {
    /// Opens the engine over `<home>/jobs`, sweeping whatever a previous run
    /// left behind: every job directory found is wiped (after killing a
    /// surviving process group that provably belongs to it) and reported as a
    /// `lost` job with a `crash_recovery` receipt.
    pub fn start(
        home: &Path,
        config: WorkerConfig,
        platform: Arc<dyn WorkerPlatform>,
    ) -> VibexResult<Self> {
        let jobs_dir = home.join(JOBS_DIR);
        let meta_dir = home.join(JOBS_META_DIR);
        jobfs::create_private_dir(home)
            .and_then(|()| jobfs::create_private_dir(&jobs_dir))
            .and_then(|()| jobfs::create_private_dir(&meta_dir))
            .map_err(|_| {
                VibexError::storage(
                    "worker_jobs_dir_failed",
                    "the compute worker job directory could not be created",
                )
            })?;
        let (changed, _) = watch::channel(0);
        let engine = Self {
            inner: Arc::new(Inner {
                receipts_path: home.join(RECEIPTS_FILE),
                receipts_lock: Arc::new(Mutex::new(())),
                jobs_dir,
                meta_dir,
                config,
                platform,
                state: Mutex::new(State::default()),
                changed,
            }),
        };
        engine.load_receipts();
        engine.sweep_crashed_jobs();
        engine.spawn_maintenance();
        Ok(engine)
    }

    pub fn config(&self) -> &WorkerConfig {
        &self.inner.config
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn notify(&self) {
        self.inner.changed.send_modify(|version| *version += 1);
    }

    fn job_dir(&self, job_id: &str) -> PathBuf {
        self.inner.jobs_dir.join(job_id)
    }

    // -----------------------------------------------------------------------
    // Status
    // -----------------------------------------------------------------------

    /// Why new jobs are refused, if they are.
    pub fn unavailable_reason(&self) -> Option<String> {
        let state = self.lock();
        if state.shutting_down {
            Some(compute_codes::WORKER_SHUTTING_DOWN.to_string())
        } else {
            state.unhealthy.clone()
        }
    }

    pub fn queue(&self, client: &str) -> ComputeWorkerQueue {
        let state = self.lock();
        let mut queue = ComputeWorkerQueue::default();
        for job in state.jobs.values().filter(|job| !job.state.is_terminal()) {
            if matches!(
                job.state,
                ComputeJobState::Running | ComputeJobState::Preparing | ComputeJobState::Wiping
            ) {
                queue.running += 1;
            } else {
                queue.queued += 1;
            }
            if job.client == client {
                queue.mine += 1;
            }
        }
        queue
    }

    // -----------------------------------------------------------------------
    // Submit and upload
    // -----------------------------------------------------------------------

    pub fn submit(
        &self,
        client: &str,
        request: ComputeExecSubmitRequest,
    ) -> VibexResult<ComputeJobView> {
        let key = request.idempotency_key.trim();
        if key.is_empty() || key.chars().count() > COMPUTE_JOB_MAX_IDEMPOTENCY_KEY_CHARS {
            return Err(job_error(
                compute_codes::JOB_SPEC_INVALID,
                "idempotencyKey must be 1..=160 characters",
            ));
        }
        self.check_spec(&request.job)?;
        let expected_bytes = self.check_parts(&request.parts)?;
        let fingerprint = {
            let value = serde_json::json!({ "job": request.job, "parts": request.parts });
            hex_sha256(&vibex_core::canonical_json_vec(&value).unwrap_or_default())
        };

        let mut state = self.lock();
        if let Some(existing) = state
            .jobs
            .values()
            .find(|job| job.client == client && job.idempotency_key == key)
        {
            if existing.fingerprint == fingerprint {
                return Ok(state.view(existing));
            }
            return Err(VibexError::conflict(
                compute_codes::IDEMPOTENCY_CONFLICT,
                "this idempotency key was already used for a different job",
            ));
        }
        if state.shutting_down {
            return Err(VibexError::capability(
                compute_codes::WORKER_SHUTTING_DOWN,
                "the worker is shutting down",
            ));
        }
        if let Some(reason) = state.unhealthy.clone() {
            return Err(VibexError::capability(
                compute_codes::WORKER_UNHEALTHY,
                "the worker stopped taking jobs after a wipe it could not verify; an operator must restart it",
            )
            .with_diagnostic("reason", reason));
        }
        let open = state.jobs.values().filter(|job| !job.state.is_terminal());
        let (mut total, mut waiting) = (0u32, 0u32);
        for job in open {
            total += 1;
            if job.client == client
                && matches!(
                    job.state,
                    ComputeJobState::Receiving | ComputeJobState::Queued
                )
            {
                waiting += 1;
            }
        }
        if total >= self.inner.config.max_queue {
            return Err(VibexError::capability(
                compute_codes::QUEUE_FULL,
                "the worker's queue is full; retry later",
            ));
        }
        if waiting >= self.inner.config.per_client_queued {
            return Err(VibexError::capability(
                compute_codes::CLIENT_QUOTA_EXCEEDED,
                "this runtime already has as many jobs waiting as the worker allows",
            ));
        }

        let job_id = vibex_core::RequestId::new().as_str().to_string();
        let job_dir = self.job_dir(&job_id);
        let manifest_sha256 = request.parts[0].sha256.clone();
        let created_at_ms = unix_timestamp_ms();
        let meta = JobMeta {
            job_id: job_id.clone(),
            client: client.to_string(),
            manifest_sha256: manifest_sha256.clone(),
            created_at_ms,
            pgid: None,
        };
        jobfs::create_private_dir(&job_dir.join("snapshot").join("parts"))
            .and_then(|()| write_meta(&self.inner.meta_dir, &meta))
            .map_err(|_| {
                let _ = std::fs::remove_dir_all(&job_dir);
                VibexError::storage(
                    "worker_job_dir_failed",
                    "the job directory could not be created",
                )
            })?;
        state.next_seq += 1;
        let (stop, _) = watch::channel(None);
        let job = Job {
            id: job_id.clone(),
            client: client.to_string(),
            idempotency_key: key.to_string(),
            fingerprint,
            spec: request.job,
            parts: request
                .parts
                .into_iter()
                .map(|part| PartProgress {
                    received: vec![false; usize::try_from(part.chunk_count).unwrap_or(0)],
                    received_count: 0,
                    part,
                })
                .collect(),
            manifest_sha256,
            state: ComputeJobState::Receiving,
            seq: state.next_seq,
            created_at_ms,
            started_at_ms: None,
            finished_at_ms: None,
            exit: ExitInfo::default(),
            error_code: None,
            received_bytes: 0,
            expected_bytes,
            output: None,
            output_bytes: 0,
            stop,
            io: Arc::new(tokio::sync::Mutex::new(())),
            receipt: None,
            last_activity_ms: created_at_ms,
            running: false,
            finishing: false,
        };
        let view = state.view(&job);
        state.jobs.insert(job_id, job);
        drop(state);
        self.notify();
        Ok(view)
    }

    fn check_spec(&self, spec: &ComputeJobSpec) -> VibexResult<()> {
        spec.validate()?;
        let limits = &self.inner.config.limits;
        if spec.timeout_ms > limits.max_timeout_ms
            || spec.max_output_bytes > limits.max_output_bytes
            || spec.max_disk_bytes > limits.max_disk_bytes
        {
            return Err(job_error(
                compute_codes::LIMIT_EXCEEDED,
                "the job asks for more than this worker allows",
            ));
        }
        let denied = spec
            .env
            .keys()
            .filter(|name| !self.inner.config.env_allowed(name))
            .cloned()
            .collect::<Vec<_>>();
        if !denied.is_empty() {
            return Err(job_error(
                compute_codes::ENV_DENIED,
                "the worker does not allow some environment variables",
            )
            .with_diagnostic("keys", denied.join(",")));
        }
        if let Some(shell) = spec.shell.as_deref()
            && !self
                .inner
                .platform
                .shells()
                .iter()
                .any(|offered| offered == shell)
        {
            return Err(job_error(
                compute_codes::JOB_SPEC_INVALID,
                "the worker does not offer that shell",
            ));
        }
        Ok(())
    }

    fn check_parts(&self, parts: &[ComputeSnapshotPart]) -> VibexResult<u64> {
        let invalid = |message: &str| job_error(compute_codes::UPLOAD_INVALID, message);
        if parts.is_empty() || parts.len() > COMPUTE_JOB_MAX_PARTS {
            return Err(invalid(
                "a job ships its manifest and at most 63 more parts",
            ));
        }
        if parts[0].part_id != COMPUTE_JOB_MANIFEST_PART_ID {
            return Err(invalid("the first part must be the manifest"));
        }
        let mut seen = std::collections::HashSet::new();
        let mut total = 0u64;
        for part in parts {
            if !part.is_well_formed() || !seen.insert(part.part_id.as_str()) {
                return Err(invalid("a part is malformed or declared twice"));
            }
            total = total.saturating_add(part.size);
        }
        let limits = &self.inner.config.limits;
        if total > limits.max_upload_bytes || total > limits.max_disk_bytes {
            return Err(job_error(
                compute_codes::LIMIT_EXCEEDED,
                "the snapshot is larger than this worker accepts",
            ));
        }
        Ok(total)
    }

    pub async fn upload_chunk(
        &self,
        client: &str,
        request: ComputeExecUploadChunkRequest,
    ) -> VibexResult<ComputeJobView> {
        let invalid = |message: &str| job_error(compute_codes::UPLOAD_INVALID, message);
        let max_encoded = usize::try_from(COMPUTE_JOB_CHUNK_BYTES.div_ceil(3) * 4 + 4).unwrap_or(0);
        if request.data_base64.len() > max_encoded {
            return Err(invalid("chunk is larger than the chunk size"));
        }
        let (io, offset, expected_len, path) = {
            let state = self.lock();
            let job = state
                .jobs
                .get(&request.job_id)
                .filter(|job| job.client == client)
                .ok_or_else(not_found)?;
            if job.state != ComputeJobState::Receiving || job.finishing {
                return Err(VibexError::conflict(
                    compute_codes::JOB_STATE_CONFLICT,
                    "the job is not receiving chunks",
                ));
            }
            let progress = job
                .parts
                .iter()
                .find(|progress| progress.part.part_id == request.part_id)
                .ok_or_else(|| invalid("unknown part"))?;
            if request.chunk_index >= progress.part.chunk_count {
                return Err(invalid("chunk index out of range"));
            }
            let offset = request.chunk_index * COMPUTE_JOB_CHUNK_BYTES;
            let expected_len =
                COMPUTE_JOB_CHUNK_BYTES.min(progress.part.size - offset.min(progress.part.size));
            (
                job.io.clone(),
                offset,
                expected_len,
                part_path(&self.job_dir(&job.id), &request.part_id),
            )
        };
        let data = base64::engine::general_purpose::STANDARD
            .decode(request.data_base64.as_bytes())
            .map_err(|_| invalid("chunk is not base64"))?;
        if data.len() as u64 != expected_len || hex_sha256(&data) != request.sha256 {
            return Err(VibexError::validation(
                compute_codes::CHUNK_CORRUPT,
                "chunk size or hash does not match; resend it",
            ));
        }

        let io_guard = io.lock().await;
        // Re-check under the I/O lock: a cancel may have started teardown.
        {
            let state = self.lock();
            let job = state
                .jobs
                .get(&request.job_id)
                .filter(|job| job.client == client)
                .ok_or_else(not_found)?;
            if job.state != ComputeJobState::Receiving || job.finishing {
                return Err(VibexError::conflict(
                    compute_codes::JOB_STATE_CONFLICT,
                    "the job is not receiving chunks",
                ));
            }
        }
        tokio::task::spawn_blocking(move || write_chunk(&path, offset, &data))
            .await
            .map_err(|_| invalid("chunk write was interrupted"))?
            .map_err(|_| {
                VibexError::storage("worker_chunk_write_failed", "the chunk could not be stored")
            })?;

        let complete = {
            let mut state = self.lock();
            let Some(job) = state
                .jobs
                .get_mut(&request.job_id)
                .filter(|job| job.client == client)
            else {
                return Err(not_found());
            };
            job.last_activity_ms = unix_timestamp_ms();
            if let Some(progress) = job
                .parts
                .iter_mut()
                .find(|progress| progress.part.part_id == request.part_id)
            {
                let index = usize::try_from(request.chunk_index).unwrap_or(usize::MAX);
                if let Some(slot) = progress.received.get_mut(index)
                    && !*slot
                {
                    *slot = true;
                    progress.received_count += 1;
                    job.received_bytes += expected_len;
                }
            }
            job.parts.iter().all(PartProgress::complete)
        };
        drop(io_guard);
        if complete {
            self.verify_and_enqueue(&request.job_id).await;
        }
        let state = self.lock();
        state
            .jobs
            .get(&request.job_id)
            .map(|job| state.view(job))
            .ok_or_else(not_found)
    }

    /// Checks every part's whole-file hash, then queues the job. A mismatch
    /// fails the job (every chunk was already verified, so it means the
    /// sender declared a wrong hash) and wipes it.
    async fn verify_and_enqueue(&self, job_id: &str) {
        let (job_dir, parts) = {
            let state = self.lock();
            let Some(job) = state.jobs.get(job_id) else {
                return;
            };
            if job.state != ComputeJobState::Receiving || job.finishing {
                return;
            }
            (
                self.job_dir(job_id),
                job.parts
                    .iter()
                    .map(|progress| progress.part.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let verified = tokio::task::spawn_blocking(move || {
            parts.iter().all(|part| {
                hash_file(&part_path(&job_dir, &part.part_id))
                    .is_ok_and(|(sha256, size)| size == part.size && sha256 == part.sha256)
            })
        })
        .await
        .unwrap_or(false);
        if !verified {
            self.begin_finish(
                job_id,
                ComputeJobState::Failed,
                ComputeWipeReason::Completed,
                Some(compute_codes::UPLOAD_INVALID),
            );
            return;
        }
        {
            let mut state = self.lock();
            if let Some(job) = state.jobs.get_mut(job_id)
                && job.state == ComputeJobState::Receiving
                && !job.finishing
            {
                job.state = ComputeJobState::Queued;
            }
        }
        self.notify();
        self.schedule();
    }

    // -----------------------------------------------------------------------
    // Scheduling and running
    // -----------------------------------------------------------------------

    /// Starts queued jobs while there is capacity: round-robin across
    /// runtimes (the one that started a job least recently goes first), FIFO
    /// within one runtime, never more than `perClientRunning` per runtime.
    fn schedule(&self) {
        let mut to_start = Vec::new();
        {
            let mut state = self.lock();
            if state.shutting_down {
                return;
            }
            loop {
                let running_by_client = state.jobs.values().filter(|job| job.running).fold(
                    HashMap::<&str, u32>::new(),
                    |mut counts, job| {
                        *counts.entry(job.client.as_str()).or_default() += 1;
                        counts
                    },
                );
                let running: u32 = running_by_client.values().sum();
                if running >= self.inner.config.max_concurrent_jobs {
                    break;
                }
                let candidate = state
                    .jobs
                    .values()
                    .filter(|job| job.state == ComputeJobState::Queued && !job.finishing)
                    .filter(|job| {
                        running_by_client
                            .get(job.client.as_str())
                            .copied()
                            .unwrap_or(0)
                            < self.inner.config.per_client_running
                    })
                    .min_by_key(|job| {
                        (
                            state.last_start.get(&job.client).copied().unwrap_or(0),
                            job.seq,
                        )
                    })
                    .map(|job| job.id.clone());
                let Some(job_id) = candidate else {
                    break;
                };
                state.next_seq += 1;
                let seq = state.next_seq;
                let Some(job) = state.jobs.get_mut(&job_id) else {
                    break;
                };
                job.state = ComputeJobState::Preparing;
                job.running = true;
                let client = job.client.clone();
                state.last_start.insert(client, seq);
                to_start.push(job_id);
            }
        }
        if to_start.is_empty() {
            return;
        }
        self.notify();
        for job_id in to_start {
            let engine = self.clone();
            tokio::spawn(async move { engine.run_job(job_id).await });
        }
    }

    async fn run_job(&self, job_id: String) {
        let Some((spec, mut stop, max_output)) = ({
            let state = self.lock();
            state.jobs.get(&job_id).map(|job| {
                (
                    job.spec.clone(),
                    job.stop.subscribe(),
                    job.spec.max_output_bytes,
                )
            })
        }) else {
            return;
        };
        let job_dir = self.job_dir(&job_id);
        let platform = self.inner.platform.clone();
        let materialized = {
            let job_dir = job_dir.clone();
            let spec = spec.clone();
            tokio::task::spawn_blocking(move || materialize(&job_dir, &spec, platform.as_ref()))
                .await
                .unwrap_or_else(|_| {
                    Err(job_error(
                        compute_codes::MATERIALIZE_FAILED,
                        "materialising the workspace was interrupted",
                    ))
                })
        };
        let stopped = *stop.borrow();
        if let Some(reason) = stopped {
            let (state, error) = stop_outcome(reason);
            return self
                .finish(
                    &job_id,
                    state,
                    reason,
                    error.map(str::to_string),
                    ExitInfo::default(),
                )
                .await;
        }
        let plan = match materialized {
            Ok(plan) => plan,
            Err(error) => {
                return self
                    .finish(
                        &job_id,
                        ComputeJobState::Failed,
                        ComputeWipeReason::Completed,
                        Some(error.code),
                        ExitInfo::default(),
                    )
                    .await;
            }
        };
        let mut spawned = match process::spawn(&plan) {
            Ok(spawned) => spawned,
            Err(error) => {
                return self
                    .finish(
                        &job_id,
                        ComputeJobState::Failed,
                        ComputeWipeReason::Completed,
                        Some(error.code),
                        ExitInfo::default(),
                    )
                    .await;
            }
        };
        if let Ok(mut meta) = read_meta(&self.inner.meta_dir, &job_id) {
            meta.pgid = Some(spawned.pgid);
            let _ = write_meta(&self.inner.meta_dir, &meta);
        }
        let output = Arc::new(Mutex::new(OutputLog::new(max_output)));
        {
            let mut state = self.lock();
            if let Some(job) = state.jobs.get_mut(&job_id) {
                job.state = ComputeJobState::Running;
                job.started_at_ms = Some(unix_timestamp_ms());
                job.output = Some(output.clone());
            }
        }
        self.notify();
        let readers =
            [
                spawned.child.stdout.take().map(|pipe| {
                    self.spawn_reader(pipe, ComputeOutputStream::Stdout, output.clone())
                }),
                spawned.child.stderr.take().map(|pipe| {
                    self.spawn_reader(pipe, ComputeOutputStream::Stderr, output.clone())
                }),
            ];

        let deadline = tokio::time::sleep(Duration::from_millis(spec.timeout_ms));
        tokio::pin!(deadline);
        let mut disk_tick = tokio::time::interval(DISK_CHECK_INTERVAL);
        disk_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let outcome = loop {
            tokio::select! {
                status = spawned.child.wait() => {
                    break RunOutcome::Exited(status.map(process::exit_info).unwrap_or_default());
                }
                () = &mut deadline => break RunOutcome::TimedOut,
                changed = stop.changed() => {
                    match changed {
                        Ok(()) => {
                            let stopped = *stop.borrow();
                            if let Some(reason) = stopped {
                                break RunOutcome::Stopped(reason);
                            }
                        }
                        Err(_) => break RunOutcome::Stopped(ComputeWipeReason::Shutdown),
                    }
                }
                _ = disk_tick.tick() => {
                    let dir = job_dir.clone();
                    let limit = spec.max_disk_bytes;
                    let within = tokio::task::spawn_blocking(move || {
                        jobfs::disk_usage(&dir, limit, DISK_MAX_ENTRIES).is_some()
                    })
                    .await
                    .unwrap_or(false);
                    if !within {
                        break RunOutcome::DiskQuota;
                    }
                }
            }
        };
        let exit = match &outcome {
            RunOutcome::Exited(exit) => {
                process::reap_group(spawned.pgid).await;
                *exit
            }
            _ => process::kill_tree(&mut spawned).await,
        };
        for reader in readers.into_iter().flatten() {
            if tokio::time::timeout(DRAIN_WAIT, reader).await.is_err() {
                // A process outside the group still holds the pipe; the
                // reader task is dropped with the job.
            }
        }
        let (state, reason, error) = match outcome {
            RunOutcome::Exited(exit) if exit.code == Some(0) => (
                ComputeJobState::Succeeded,
                ComputeWipeReason::Completed,
                None,
            ),
            RunOutcome::Exited(_) => (ComputeJobState::Failed, ComputeWipeReason::Completed, None),
            RunOutcome::TimedOut => (ComputeJobState::TimedOut, ComputeWipeReason::TimedOut, None),
            RunOutcome::Stopped(reason) => {
                let (state, error) = stop_outcome(reason);
                (state, reason, error)
            }
            RunOutcome::DiskQuota => (
                ComputeJobState::Failed,
                ComputeWipeReason::LimitExceeded,
                Some(compute_codes::DISK_QUOTA_EXCEEDED),
            ),
        };
        self.finish(&job_id, state, reason, error.map(str::to_string), exit)
            .await;
    }

    fn spawn_reader(
        &self,
        mut pipe: impl tokio::io::AsyncRead + Unpin + Send + 'static,
        stream: ComputeOutputStream,
        output: Arc<Mutex<OutputLog>>,
    ) -> tokio::task::JoinHandle<()> {
        let engine = self.clone();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 16 * 1024];
            loop {
                match pipe.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        push_job_output(&output, stream, &buffer[..read]);
                        engine.notify();
                    }
                }
            }
        })
    }

    // -----------------------------------------------------------------------
    // Teardown
    // -----------------------------------------------------------------------

    /// Asks a job to stop. A running job is stopped by its runner (which
    /// kills the tree first); a job that is not running yet is wiped here.
    fn request_stop(&self, job_id: &str, reason: ComputeWipeReason) {
        let start_teardown = {
            let state = self.lock();
            let Some(job) = state.jobs.get(job_id) else {
                return;
            };
            if job.state.is_terminal() || job.finishing {
                return;
            }
            if job.running {
                job.stop.send_replace(Some(reason));
                false
            } else {
                true
            }
        };
        if start_teardown {
            let (state, error) = stop_outcome(reason);
            self.begin_finish(job_id, state, reason, error);
        }
    }

    /// Starts the teardown of a job no runner owns.
    fn begin_finish(
        &self,
        job_id: &str,
        state: ComputeJobState,
        reason: ComputeWipeReason,
        error: Option<&'static str>,
    ) {
        {
            let mut guard = self.lock();
            let Some(job) = guard.jobs.get_mut(job_id) else {
                return;
            };
            if job.finishing || job.running || job.state.is_terminal() {
                return;
            }
            job.finishing = true;
            job.state = ComputeJobState::Wiping;
        }
        self.notify();
        let engine = self.clone();
        let job_id = job_id.to_string();
        tokio::spawn(async move {
            engine
                .finish(
                    &job_id,
                    state,
                    reason,
                    error.map(str::to_string),
                    ExitInfo::default(),
                )
                .await;
        });
    }

    /// Wipes the job directory, records the receipt, and settles the job.
    async fn finish(
        &self,
        job_id: &str,
        final_state: ComputeJobState,
        reason: ComputeWipeReason,
        error: Option<String>,
        exit: ExitInfo,
    ) {
        let (io, received_bytes, manifest_sha256) = {
            let mut state = self.lock();
            let Some(job) = state.jobs.get_mut(job_id) else {
                return;
            };
            job.finishing = true;
            job.state = ComputeJobState::Wiping;
            (
                job.io.clone(),
                job.received_bytes,
                job.manifest_sha256.clone(),
            )
        };
        self.notify();
        let io = io.lock().await;
        let job_dir = self.job_dir(job_id);
        let stats = tokio::task::spawn_blocking(move || jobfs::wipe_dir(&job_dir))
            .await
            .unwrap_or_default();
        drop(io);
        let receipt = receipt(
            job_id,
            reason,
            &stats,
            Some(manifest_sha256),
            received_bytes,
        );
        let line = {
            let mut state = self.lock();
            if !stats.verified_absent {
                state.unhealthy = Some(compute_codes::WIPE_UNVERIFIED.to_string());
            }
            let Some(job) = state.jobs.get_mut(job_id) else {
                return;
            };
            job.state = final_state;
            job.finished_at_ms = Some(receipt.wiped_at_ms);
            job.exit = exit;
            job.error_code = if stats.verified_absent {
                error
            } else {
                Some(compute_codes::WIPE_UNVERIFIED.to_string())
            };
            job.receipt = Some(receipt.clone());
            job.running = false;
            job.output_bytes = job
                .output
                .as_deref()
                .map(job_output_total_bytes)
                .unwrap_or(0);
            ReceiptLine {
                client: job.client.clone(),
                state: job.state,
                created_at_ms: job.created_at_ms,
                exit_code: job.exit.code,
                signal: job.exit.signal,
                error_code: job.error_code.clone(),
                output_bytes: job.output_bytes,
                receipt,
            }
        };
        let path = self.inner.receipts_path.clone();
        let lock = self.inner.receipts_lock.clone();
        let meta = meta_path(&self.inner.meta_dir, job_id);
        let _ = tokio::task::spawn_blocking(move || {
            let written = append_receipt(&path, &lock, &line);
            // The receipt is on disk; the job's metadata has done its job.
            let _ = std::fs::remove_file(meta);
            written
        })
        .await;
        self.notify();
        self.schedule();
    }

    // -----------------------------------------------------------------------
    // Reads and control
    // -----------------------------------------------------------------------

    pub fn read(
        &self,
        client: &str,
        request: &ComputeExecJobRequest,
    ) -> VibexResult<ComputeExecReadResponse> {
        let state = self.lock();
        let job = state
            .jobs
            .get(&request.job_id)
            .filter(|job| job.client == client)
            .ok_or_else(not_found)?;
        let view = state.view(job);
        let max = request
            .max_bytes
            .unwrap_or(COMPUTE_JOB_READ_MAX_BYTES)
            .clamp(1, COMPUTE_JOB_READ_MAX_BYTES) as usize;
        let (output, next_offset, truncated_before) = match job.output.as_ref() {
            Some(log) => {
                let log = log
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let (chunks, next) = log.read(request.after_offset, max, !job.state.is_terminal());
                (chunks, next, log.truncated_before())
            }
            None => (Vec::new(), view.output_bytes, view.output_bytes),
        };
        Ok(ComputeExecReadResponse {
            job: view,
            output,
            next_offset,
            truncated_before,
        })
    }

    /// Cancels a job and waits until its process tree is gone and its
    /// directory wiped; returns the settled job with its receipt.
    pub async fn cancel(&self, client: &str, job_id: &str) -> VibexResult<ComputeJobView> {
        {
            let state = self.lock();
            state
                .jobs
                .get(job_id)
                .filter(|job| job.client == client)
                .ok_or_else(not_found)?;
        }
        self.request_stop(job_id, ComputeWipeReason::Cancelled);
        self.wait_terminal(&[job_id.to_string()], CANCEL_WAIT).await;
        let state = self.lock();
        state
            .jobs
            .get(job_id)
            .map(|job| state.view(job))
            .ok_or_else(not_found)
    }

    pub fn list_jobs(&self, client: &str) -> ComputeExecListJobsResponse {
        let state = self.lock();
        let mut jobs = state
            .jobs
            .values()
            .filter(|job| job.client == client)
            .collect::<Vec<_>>();
        jobs.sort_by_key(|job| job.seq);
        ComputeExecListJobsResponse {
            jobs: jobs.into_iter().map(|job| state.view(job)).collect(),
        }
    }

    /// Drops a finished job's retained output; the summary and receipt stay
    /// listed for a while.
    pub fn release(&self, client: &str, job_id: &str) -> VibexResult<ComputeJobView> {
        let mut state = self.lock();
        let job = state
            .jobs
            .get_mut(job_id)
            .filter(|job| job.client == client)
            .ok_or_else(not_found)?;
        if !job.state.is_terminal() {
            return Err(VibexError::conflict(
                compute_codes::JOB_STATE_CONFLICT,
                "only a finished job can be released",
            ));
        }
        job.output = None;
        let job = &state.jobs[job_id];
        Ok(state.view(job))
    }

    async fn wait_terminal(&self, job_ids: &[String], limit: Duration) {
        let mut changes = self.inner.changed.subscribe();
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let done = {
                let state = self.lock();
                job_ids
                    .iter()
                    .all(|id| state.jobs.get(id).is_none_or(|job| job.state.is_terminal()))
            };
            if done {
                return;
            }
            if tokio::time::timeout_at(deadline, changes.changed())
                .await
                .is_err()
            {
                return;
            }
        }
    }

    /// Ids of a runtime's jobs that have not finished.
    fn open_jobs(&self, client: Option<&str>) -> Vec<String> {
        self.lock()
            .jobs
            .values()
            .filter(|job| !job.state.is_terminal())
            .filter(|job| client.is_none_or(|client| job.client == client))
            .map(|job| job.id.clone())
            .collect()
    }

    // -----------------------------------------------------------------------
    // Connections and lifecycle
    // -----------------------------------------------------------------------

    pub fn client_connected(&self, client: &str) {
        let mut state = self.lock();
        state.connected.insert(client.to_string(), true);
        *state
            .connection_generation
            .entry(client.to_string())
            .or_default() += 1;
    }

    /// A runtime's connection ended. Its jobs keep running for the grace
    /// period so a short network drop costs nothing; past it, they are
    /// cancelled and wiped (`disconnected` receipts).
    pub fn client_disconnected(&self, client: &str) {
        let generation = {
            let mut state = self.lock();
            state.connected.insert(client.to_string(), false);
            let generation = state
                .connection_generation
                .entry(client.to_string())
                .or_default();
            *generation += 1;
            *generation
        };
        let engine = self.clone();
        let client = client.to_string();
        let grace = self.inner.config.disconnect_grace;
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let still_gone = {
                let state = engine.lock();
                state.connection_generation.get(&client) == Some(&generation)
                    && state.connected.get(&client) == Some(&false)
            };
            if still_gone {
                for job_id in engine.open_jobs(Some(&client)) {
                    engine.request_stop(&job_id, ComputeWipeReason::Disconnected);
                }
            }
        });
    }

    /// The runtime revoked or deleted this worker: its jobs are cancelled and
    /// wiped now.
    pub async fn client_revoked(&self, client: &str) {
        let jobs = self.open_jobs(Some(client));
        for job_id in &jobs {
            self.request_stop(job_id, ComputeWipeReason::Revoked);
        }
        self.wait_terminal(&jobs, CANCEL_WAIT).await;
    }

    /// Stops taking jobs, cancels every open job and waits for the wipes.
    pub async fn shutdown(&self) {
        self.lock().shutting_down = true;
        let jobs = self.open_jobs(None);
        for job_id in &jobs {
            self.request_stop(job_id, ComputeWipeReason::Shutdown);
        }
        self.wait_terminal(&jobs, CANCEL_WAIT).await;
    }

    fn spawn_maintenance(&self) {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(MAINTENANCE_INTERVAL).await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                JobEngine { inner }.maintain();
            }
        });
    }

    /// Fails stalled uploads, drops expired output, forgets old summaries.
    fn maintain(&self) {
        let now = unix_timestamp_ms();
        let idle_ms =
            i64::try_from(self.inner.config.upload_idle_timeout.as_millis()).unwrap_or(i64::MAX);
        let retention_ms =
            i64::try_from(self.inner.config.retention.as_millis()).unwrap_or(i64::MAX);
        let stalled = {
            let mut state = self.lock();
            for job in state.jobs.values_mut() {
                if job.state.is_terminal()
                    && job.finished_at_ms.is_some_and(|at| now - at > retention_ms)
                {
                    job.output = None;
                }
            }
            state.jobs.retain(|_, job| {
                !(job.state.is_terminal()
                    && job
                        .finished_at_ms
                        .is_some_and(|at| now - at > FINISHED_FORGET_AFTER_MS))
            });
            let mut finished_by_client: HashMap<String, Vec<(u64, String)>> = HashMap::new();
            for job in state.jobs.values().filter(|job| job.state.is_terminal()) {
                finished_by_client
                    .entry(job.client.clone())
                    .or_default()
                    .push((job.seq, job.id.clone()));
            }
            for (_, mut jobs) in finished_by_client {
                if jobs.len() > FINISHED_KEEP_PER_CLIENT {
                    jobs.sort();
                    for (_, id) in jobs.iter().take(jobs.len() - FINISHED_KEEP_PER_CLIENT) {
                        state.jobs.remove(id);
                    }
                }
            }
            state
                .jobs
                .values()
                .filter(|job| {
                    job.state == ComputeJobState::Receiving
                        && !job.finishing
                        && now - job.last_activity_ms > idle_ms
                })
                .map(|job| job.id.clone())
                .collect::<Vec<_>>()
        };
        for job_id in stalled {
            self.request_stop(&job_id, ComputeWipeReason::LimitExceeded);
        }
    }

    // -----------------------------------------------------------------------
    // Startup
    // -----------------------------------------------------------------------

    fn load_receipts(&self) {
        let Ok(raw) = read_receipts_tail(&self.inner.receipts_path, RECEIPTS_LOAD_MAX_BYTES) else {
            return;
        };
        let now = unix_timestamp_ms();
        let mut state = self.lock();
        for line in raw.lines().rev().take(RECEIPTS_KEEP) {
            let Ok(entry) = serde_json::from_str::<ReceiptLine>(line) else {
                continue;
            };
            if now - entry.receipt.wiped_at_ms > FINISHED_FORGET_AFTER_MS
                || state.jobs.contains_key(&entry.receipt.job_id)
            {
                continue;
            }
            state.next_seq += 1;
            let seq = state.next_seq;
            let (stop, _) = watch::channel(None);
            let job_id = entry.receipt.job_id.clone();
            state.jobs.insert(
                job_id.clone(),
                Job {
                    id: job_id,
                    client: entry.client,
                    idempotency_key: String::new(),
                    fingerprint: String::new(),
                    spec: placeholder_spec(),
                    parts: Vec::new(),
                    manifest_sha256: entry.receipt.manifest_sha256.clone().unwrap_or_default(),
                    state: entry.state,
                    seq,
                    created_at_ms: entry.created_at_ms,
                    started_at_ms: None,
                    finished_at_ms: Some(entry.receipt.wiped_at_ms),
                    exit: ExitInfo {
                        code: entry.exit_code,
                        signal: entry.signal,
                    },
                    error_code: entry.error_code,
                    received_bytes: entry.receipt.received_bytes,
                    expected_bytes: entry.receipt.received_bytes,
                    output: None,
                    output_bytes: entry.output_bytes,
                    stop,
                    io: Arc::new(tokio::sync::Mutex::new(())),
                    receipt: Some(entry.receipt),
                    last_activity_ms: now,
                    running: false,
                    finishing: true,
                },
            );
        }
    }

    fn sweep_crashed_jobs(&self) {
        let Ok(entries) = std::fs::read_dir(&self.inner.jobs_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = read_meta(&self.inner.meta_dir, &name).ok();
            if let Some(pgid) = meta.as_ref().and_then(|meta| meta.pgid) {
                process::kill_orphaned_group(pgid, &path);
            }
            let stats = jobfs::wipe_dir(&path);
            let job_id = meta
                .as_ref()
                .map(|meta| meta.job_id.clone())
                .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
            let receipt = receipt(
                &job_id,
                ComputeWipeReason::CrashRecovery,
                &stats,
                meta.as_ref().map(|meta| meta.manifest_sha256.clone()),
                0,
            );
            let mut state = self.lock();
            if !stats.verified_absent {
                state.unhealthy = Some(compute_codes::WIPE_UNVERIFIED.to_string());
            }
            let Some(meta) = meta else {
                continue;
            };
            let error_code =
                (!stats.verified_absent).then(|| compute_codes::WIPE_UNVERIFIED.to_string());
            let line = ReceiptLine {
                client: meta.client.clone(),
                state: ComputeJobState::Lost,
                created_at_ms: meta.created_at_ms,
                exit_code: None,
                signal: None,
                error_code: error_code.clone(),
                output_bytes: 0,
                receipt: receipt.clone(),
            };
            state.next_seq += 1;
            let seq = state.next_seq;
            let (stop, _) = watch::channel(None);
            state.jobs.insert(
                job_id.clone(),
                Job {
                    id: job_id,
                    client: meta.client,
                    idempotency_key: String::new(),
                    fingerprint: String::new(),
                    spec: placeholder_spec(),
                    parts: Vec::new(),
                    manifest_sha256: meta.manifest_sha256,
                    state: ComputeJobState::Lost,
                    seq,
                    created_at_ms: meta.created_at_ms,
                    started_at_ms: None,
                    finished_at_ms: Some(receipt.wiped_at_ms),
                    exit: ExitInfo::default(),
                    error_code,
                    received_bytes: 0,
                    expected_bytes: 0,
                    output: None,
                    output_bytes: 0,
                    stop,
                    io: Arc::new(tokio::sync::Mutex::new(())),
                    receipt: Some(receipt),
                    last_activity_ms: unix_timestamp_ms(),
                    running: false,
                    finishing: true,
                },
            );
            drop(state);
            let _ = append_receipt(&self.inner.receipts_path, &self.inner.receipts_lock, &line);
            let _ = std::fs::remove_file(meta_path(&self.inner.meta_dir, &name));
        }
        // Metadata whose job directory is already gone: the receipt was
        // written before the crash, so only the leftover file goes.
        if let Ok(entries) = std::fs::read_dir(&self.inner.meta_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let job_dir = path.file_stem().map(|stem| self.inner.jobs_dir.join(stem));
                if job_dir.is_none_or(|dir| !dir.exists()) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

/// A spec standing in for jobs known only from a receipt; never run.
fn placeholder_spec() -> ComputeJobSpec {
    ComputeJobSpec {
        command: None,
        argv: Vec::new(),
        shell: None,
        cwd: String::new(),
        env: BTreeMap::new(),
        timeout_ms: 0,
        max_output_bytes: 0,
        max_disk_bytes: 0,
    }
}

fn receipt(
    job_id: &str,
    reason: ComputeWipeReason,
    stats: &WipeStats,
    manifest_sha256: Option<String>,
    received_bytes: u64,
) -> ComputeWipeReceipt {
    ComputeWipeReceipt {
        job_id: job_id.to_string(),
        reason,
        removed_files: stats.files,
        removed_dirs: stats.dirs,
        removed_symlinks: stats.symlinks,
        removed_bytes: stats.bytes,
        manifest_sha256: manifest_sha256.filter(|sha| !sha.is_empty()),
        received_bytes,
        verified_absent: stats.verified_absent,
        wiped_at_ms: unix_timestamp_ms(),
        error_code: (!stats.verified_absent).then(|| compute_codes::WIPE_UNVERIFIED.to_string()),
    }
}

fn part_path(job_dir: &Path, part_id: &str) -> PathBuf {
    let snapshot = job_dir.join("snapshot");
    if part_id == COMPUTE_JOB_MANIFEST_PART_ID {
        snapshot.join(vibex_workspace_snapshot::MANIFEST_FILE_NAME)
    } else {
        snapshot
            .join(vibex_workspace_snapshot::PARTS_DIR_NAME)
            .join(part_id)
    }
}

/// Streams a stored part through SHA-256 without following a link.
fn hash_file(path: &Path) -> std::io::Result<(String, u64)> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::other("part is not a regular file"));
    }
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok((hex, size))
}

fn write_chunk(path: &Path, offset: u64, data: &[u8]) -> std::io::Result<()> {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(data)
}

fn meta_path(meta_dir: &Path, job_id: &str) -> PathBuf {
    meta_dir.join(format!("{job_id}.json"))
}

fn write_meta(meta_dir: &Path, meta: &JobMeta) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(meta).map_err(std::io::Error::other)?;
    let target = meta_path(meta_dir, &meta.job_id);
    let temporary = meta_dir.join(format!(
        ".{}.json.{}.tmp",
        meta.job_id,
        vibex_core::RequestId::new().as_str()
    ));
    if let Err(error) = jobfs::write_private_new(&temporary, &bytes) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary, &target) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    jobfs::sync_parent(&target);
    Ok(())
}

fn read_meta(meta_dir: &Path, job_id: &str) -> std::io::Result<JobMeta> {
    let path = meta_path(meta_dir, job_id);
    let raw = match crate::read_regular_file_bounded(&path, JOB_META_MAX_BYTES) {
        Ok(raw) => raw,
        Err(crate::BoundedReadError::NotFound) => {
            return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        }
        Err(crate::BoundedReadError::NotRegularFile | crate::BoundedReadError::TooLarge) => {
            return Err(std::io::Error::other(
                "job metadata is not a small regular file",
            ));
        }
        Err(crate::BoundedReadError::Io(error)) => return Err(error),
    };
    serde_json::from_slice(&raw).map_err(std::io::Error::other)
}

/// Reads at most the trailing `max_bytes` of `path` without following symlinks
/// on Unix. When the read starts mid-file (`offset > 0`), the partial leading
/// line up through the first `'\n'` is discarded so only complete lines remain.
fn read_receipts_tail(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    #[cfg(not(unix))]
    {
        let sym = std::fs::symlink_metadata(path)?;
        if sym.file_type().is_symlink() || !sym.file_type().is_file() {
            return Err(std::io::Error::other("receipts path is not a regular file"));
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::other("receipts path is not a regular file"));
    }
    let file_len = metadata.len();
    let offset = file_len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(offset))?;
    let to_read = file_len - offset;
    let mut buf = Vec::with_capacity(usize::try_from(to_read).unwrap_or(0));
    (&mut file).take(to_read).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    if offset > 0 {
        Ok(match text.split_once('\n') {
            Some((_, tail)) => tail.to_string(),
            None => String::new(),
        })
    } else {
        Ok(text.into_owned())
    }
}

/// Appends one receipt line. Appends and rotations are serialised by `lock`;
/// a rotation writes the kept lines to a fresh private temporary file, syncs
/// it, and renames it over the ledger, so a crash leaves either the old or
/// the new ledger, never a truncated one.
fn append_receipt(path: &Path, lock: &Mutex<()>, line: &ReceiptLine) -> std::io::Result<()> {
    append_receipt_bounded(path, lock, line, RECEIPTS_MAX_BYTES, RECEIPTS_KEEP)
}

fn append_receipt_bounded(
    path: &Path,
    lock: &Mutex<()>,
    line: &ReceiptLine,
    max_bytes: u64,
    keep: usize,
) -> std::io::Result<()> {
    use std::io::Write as _;
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut encoded = serde_json::to_vec(line).map_err(std::io::Error::other)?;
    encoded.push(b'\n');
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            return Err(std::io::Error::other("receipts path is not a regular file"));
        }
        Ok(meta) if meta.len() > max_bytes => {
            let tail_budget = max_bytes
                .saturating_mul(2)
                .clamp(256 * 1024, 8 * 1024 * 1024);
            let existing = read_receipts_tail(path, tail_budget)?;
            let lines = existing.lines().collect::<Vec<_>>();
            let kept = lines[lines.len().saturating_sub(keep)..].join("\n");
            let mut rewritten = kept.into_bytes();
            if !rewritten.is_empty() {
                rewritten.push(b'\n');
            }
            rewritten.extend_from_slice(&encoded);
            let temporary = path.with_extension(format!(
                "jsonl.{}.tmp",
                vibex_core::RequestId::new().as_str()
            ));
            if let Err(error) = jobfs::write_private_new(&temporary, &rewritten) {
                let _ = std::fs::remove_file(&temporary);
                return Err(error);
            }
            if let Err(error) = std::fs::rename(&temporary, path) {
                let _ = std::fs::remove_file(&temporary);
                return Err(error);
            }
            jobfs::sync_parent(path);
            return Ok(());
        }
        Ok(_) => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("receipts path is not a regular file"));
    }
    file.write_all(&encoded)?;
    file.sync_data()
}

/// Turns the received snapshot into the job workspace and plans the process.
///
/// Only a single-root, `gitMode: none` snapshot is accepted: a job never gets
/// a repository, and the declared file sizes must fit the job's disk quota
/// before anything is written. The snapshot crate verifies every part's hash
/// and size, bounds every size the manifest declares, rejects unsafe paths
/// (`..`, absolute, `.git` and its aliases), and never follows links.
fn materialize(
    job_dir: &Path,
    spec: &ComputeJobSpec,
    platform: &dyn WorkerPlatform,
) -> VibexResult<SpawnPlan> {
    let failed = |message: &str| job_error(compute_codes::MATERIALIZE_FAILED, message);
    let snapshot = job_dir.join("snapshot");
    let manifest = vibex_workspace_snapshot::read_manifest(&snapshot)?;
    if manifest
        .git
        .as_ref()
        .is_some_and(|git| git.mode != vibex_core::workspace_snapshot::SnapshotGitMode::None)
        || manifest.source.roots.len() != 1
    {
        return Err(failed(
            "a job snapshot must have one root and no git history",
        ));
    }
    let declared = manifest
        .files
        .iter()
        .flat_map(|root| root.entries.iter())
        .fold(0u64, |total, entry| total.saturating_add(entry.size));
    if declared > spec.max_disk_bytes {
        return Err(job_error(
            compute_codes::DISK_QUOTA_EXCEEDED,
            "the workspace is larger than the job's disk quota",
        ));
    }
    let ws = job_dir.join("ws");
    vibex_workspace_snapshot::restore_workspace_snapshot(
        &snapshot,
        &vibex_workspace_snapshot::RestoreOptions::new(&ws),
    )?;
    // The shipped parts are no longer needed; free their space now.
    let _ = jobfs::wipe_dir(&snapshot);
    let home = job_dir.join("home");
    let tmp = job_dir.join("tmp");
    jobfs::create_private_dir(&home)
        .and_then(|()| jobfs::create_private_dir(&tmp))
        .and_then(|()| jobfs::create_private_dir(&ws))
        .map_err(|_| failed("the job's private directories could not be created"))?;

    // The working directory must resolve inside the workspace even after
    // following any link the snapshot carried.
    let ws_real = ws
        .canonicalize()
        .map_err(|_| failed("the workspace could not be resolved"))?;
    let cwd = if spec.cwd.is_empty() {
        ws_real.clone()
    } else {
        ws.join(&spec.cwd).canonicalize().map_err(|_| {
            job_error(
                compute_codes::PATH_INVALID,
                "cwd does not exist in the workspace",
            )
        })?
    };
    if !cwd.starts_with(&ws_real) || !cwd.is_dir() {
        return Err(job_error(
            compute_codes::PATH_INVALID,
            "cwd must be a directory inside the workspace",
        ));
    }

    let mut env = BTreeMap::new();
    env.insert(
        "PATH".to_string(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_string()),
    );
    env.insert("HOME".to_string(), home.to_string_lossy().into_owned());
    env.insert("TMPDIR".to_string(), tmp.to_string_lossy().into_owned());
    env.insert("LANG".to_string(), "C.UTF-8".to_string());
    env.insert(
        "VIBEX_COMPUTE_JOB".to_string(),
        job_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    for (name, value) in &spec.env {
        env.insert(name.clone(), value.clone());
    }
    let (program, args) = match &spec.command {
        Some(command) => {
            let shell = spec.shell.as_deref().unwrap_or("sh");
            if !platform.shells().iter().any(|offered| offered == shell) {
                return Err(job_error(
                    compute_codes::JOB_SPEC_INVALID,
                    "the worker does not offer that shell",
                ));
            }
            let program = if shell == "sh" {
                "/bin/sh".to_string()
            } else {
                shell.to_string()
            };
            (program, vec!["-c".to_string(), command.clone()])
        }
        None => (spec.argv[0].clone(), spec.argv[1..].to_vec()),
    };
    Ok(SpawnPlan {
        program,
        args,
        cwd,
        env,
    })
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;

#[cfg(test)]
mod write_meta_tests {
    use super::*;

    fn scratch_meta_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vibex-worker-meta-{label}-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch meta dir");
        dir
    }

    fn dir_entry_names(dir: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(dir)
            .expect("read meta dir")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn write_meta_atomically_updates_existing_file_with_0600_and_leaves_no_tmp() {
        let meta_dir = scratch_meta_dir("atomic-update");
        let initial = JobMeta {
            job_id: "job-atomic-1".to_string(),
            client: "srv-1".to_string(),
            manifest_sha256: "abc123".to_string(),
            created_at_ms: 1_700_000_000_000,
            pgid: None,
        };
        write_meta(&meta_dir, &initial).expect("write initial meta");

        let target = meta_path(&meta_dir, &initial.job_id);
        assert!(target.is_file());
        let read_initial = read_meta(&meta_dir, &initial.job_id).expect("read initial meta");
        assert_eq!(read_initial.job_id, initial.job_id);
        assert_eq!(read_initial.pgid, None);
        assert_eq!(dir_entry_names(&meta_dir), vec!["job-atomic-1.json"]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(&target)
                .expect("stat initial meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let updated = JobMeta {
            pgid: Some(4242),
            ..initial
        };
        write_meta(&meta_dir, &updated).expect("atomically overwrite meta");

        let read_updated = read_meta(&meta_dir, &updated.job_id).expect("read updated meta");
        assert_eq!(read_updated.pgid, Some(4242));
        assert_eq!(dir_entry_names(&meta_dir), vec!["job-atomic-1.json"]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(&target)
                .expect("stat updated meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let _ = std::fs::remove_dir_all(&meta_dir);
    }

    #[test]
    fn write_meta_cleans_up_temp_file_on_rename_error() {
        let meta_dir = scratch_meta_dir("rename-fail");
        let target = meta_path(&meta_dir, "job-blocked");
        // Replacing a regular file onto an existing directory fails rename().
        std::fs::create_dir(&target).expect("create blocking directory at target path");

        let meta = JobMeta {
            job_id: "job-blocked".to_string(),
            client: "srv-1".to_string(),
            manifest_sha256: "def456".to_string(),
            created_at_ms: 1_700_000_000_000,
            pgid: Some(9001),
        };
        let err = write_meta(&meta_dir, &meta).expect_err("rename over directory must fail");
        assert!(err.raw_os_error().is_some() || err.kind() != std::io::ErrorKind::NotFound);

        let entries = dir_entry_names(&meta_dir);
        assert_eq!(
            entries,
            vec!["job-blocked.json"],
            "no sibling .tmp files may be left behind after rename failure"
        );

        let _ = std::fs::remove_dir_all(&meta_dir);
    }

    #[test]
    fn read_receipts_tail_returns_full_file_when_within_max_bytes() {
        let dir = scratch_meta_dir("receipts-full");
        let path = dir.join(RECEIPTS_FILE);
        let content = "{\"id\":1}\n{\"id\":2}\n{\"id\":3}\n";
        std::fs::write(&path, content).expect("write receipts");

        assert_eq!(
            read_receipts_tail(&path, content.len() as u64).unwrap(),
            content
        );
        assert_eq!(
            read_receipts_tail(&path, (content.len() as u64) + 1024).unwrap(),
            content
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_receipts_tail_discards_partial_leading_line_when_offset_is_nonzero() {
        let dir = scratch_meta_dir("receipts-tail");
        let path = dir.join(RECEIPTS_FILE);
        let line1 = "{\"id\":1,\"payload\":\"aaaaaaaaaaaaaaaaaaaa\"}\n";
        let line2 = "{\"id\":2,\"payload\":\"bbbbbbbbbb\"}\n";
        let line3 = "{\"id\":3,\"payload\":\"cccccccccc\"}\n";
        let content = format!("{line1}{line2}{line3}");
        std::fs::write(&path, &content).expect("write receipts");

        // Window covers the middle of line1 plus all of line2 and line3.
        let window = (line2.len() + line3.len() + 10) as u64;
        assert_eq!(
            read_receipts_tail(&path, window).unwrap(),
            format!("{line2}{line3}")
        );

        // Window smaller than the final line with no newline inside yields "".
        let single_long = format!("{{\"id\":9,\"payload\":\"{}\"}}", "x".repeat(200));
        let single_path = dir.join("single.jsonl");
        std::fs::write(&single_path, &single_long).expect("write single line");
        assert_eq!(read_receipts_tail(&single_path, 64).unwrap(), "");

        // Directories (non-regular files) are rejected.
        assert!(read_receipts_tail(&dir, RECEIPTS_LOAD_MAX_BYTES).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn read_receipts_tail_rejects_symlinks_on_unix() {
        use std::os::unix::fs::symlink;

        let dir = scratch_meta_dir("receipts-symlink");
        let target = dir.join("target.jsonl");
        std::fs::write(&target, "{\"id\":1}\n").expect("write target");
        let link = dir.join(RECEIPTS_FILE);
        symlink(&target, &link).expect("create symlink");

        assert!(
            read_receipts_tail(&link, RECEIPTS_LOAD_MAX_BYTES).is_err(),
            "O_NOFOLLOW must reject symlinked receipts.jsonl"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample_receipt_line(job_id: &str) -> ReceiptLine {
        ReceiptLine {
            client: "srv-1".to_string(),
            state: ComputeJobState::Succeeded,
            created_at_ms: 1_700_000_000_000,
            exit_code: Some(0),
            signal: None,
            error_code: None,
            output_bytes: 0,
            receipt: ComputeWipeReceipt {
                job_id: job_id.to_string(),
                reason: ComputeWipeReason::Completed,
                removed_files: 1,
                removed_dirs: 1,
                removed_symlinks: 0,
                removed_bytes: 16,
                manifest_sha256: None,
                received_bytes: 16,
                verified_absent: true,
                wiped_at_ms: 1_700_000_000_001,
                error_code: None,
            },
        }
    }

    #[test]
    fn append_receipt_bounded_rotates_via_bounded_tail_and_rejects_symlinks_and_dirs() {
        let dir = scratch_meta_dir("receipts-rotate");
        let path = dir.join(RECEIPTS_FILE);
        let lock = Mutex::new(());

        // Seed an oversized ledger (> 512 KiB, well above the 256 KiB minimum tail window)
        // with bulk prefix lines followed by 4 distinct trailing receipt lines.
        let mut content = String::new();
        let padding_line = format!(
            "{}\n",
            serde_json::to_string(&sample_receipt_line(&"p".repeat(1024))).unwrap()
        );
        while content.len() < 512 * 1024 {
            content.push_str(&padding_line);
        }
        for idx in 1..=4 {
            content.push_str(
                &serde_json::to_string(&sample_receipt_line(&format!("tail-{idx}"))).unwrap(),
            );
            content.push('\n');
        }
        std::fs::write(&path, &content).expect("write oversized receipts");

        let new_line = sample_receipt_line("tail-5");
        append_receipt_bounded(&path, &lock, &new_line, 1024, 3)
            .expect("rotation via bounded tail must succeed");

        let rotated = std::fs::read_to_string(&path).expect("read rotated receipts");
        let job_ids: Vec<String> = rotated
            .lines()
            .map(|line| {
                serde_json::from_str::<ReceiptLine>(line)
                    .expect("each rotated line must be valid JSON")
                    .receipt
                    .job_id
            })
            .collect();
        assert_eq!(job_ids, vec!["tail-2", "tail-3", "tail-4", "tail-5"]);

        // Directory at receipts path is rejected.
        let dir_path = dir.join("dir-receipts.jsonl");
        std::fs::create_dir(&dir_path).unwrap();
        assert!(append_receipt_bounded(&dir_path, &lock, &new_line, 1024, 3).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlink below max_bytes is rejected without touching target.
            let target_small = dir.join("target-small.jsonl");
            std::fs::write(&target_small, "keep-small\n").unwrap();
            let link_small = dir.join("link-small.jsonl");
            symlink(&target_small, &link_small).unwrap();
            assert!(append_receipt_bounded(&link_small, &lock, &new_line, 1024, 3).is_err());
            assert_eq!(
                std::fs::read_to_string(&target_small).unwrap(),
                "keep-small\n"
            );

            // Symlink above max_bytes is rejected without rotating or touching target.
            let target_large = dir.join("target-large.jsonl");
            let large_payload = "x".repeat(4096);
            std::fs::write(&target_large, &large_payload).unwrap();
            let link_large = dir.join("link-large.jsonl");
            symlink(&target_large, &link_large).unwrap();
            assert!(append_receipt_bounded(&link_large, &lock, &new_line, 1024, 3).is_err());
            assert_eq!(
                std::fs::read_to_string(&target_large).unwrap(),
                large_payload
            );
            assert!(
                std::fs::symlink_metadata(&link_large)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );

            // Dangling symlink is rejected without creating the missing target.
            let missing_target = dir.join("missing-target.jsonl");
            let dangling = dir.join("dangling.jsonl");
            symlink(&missing_target, &dangling).unwrap();
            assert!(append_receipt_bounded(&dangling, &lock, &new_line, 1024, 3).is_err());
            assert!(!missing_target.exists());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_meta_rejects_symlinks_dirs_and_oversized_files() {
        let meta_dir = scratch_meta_dir("read-meta-hardening");

        // Oversized regular file (> 4096 bytes) is rejected.
        let oversized_path = meta_path(&meta_dir, "job-oversized");
        std::fs::write(&oversized_path, vec![b' '; JOB_META_MAX_BYTES as usize + 1]).unwrap();
        assert!(read_meta(&meta_dir, "job-oversized").is_err());

        // Directory at metadata path is rejected.
        let dir_meta_path = meta_path(&meta_dir, "job-dir");
        std::fs::create_dir(&dir_meta_path).unwrap();
        assert!(read_meta(&meta_dir, "job-dir").is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let valid = JobMeta {
                job_id: "job-valid".to_string(),
                client: "srv-1".to_string(),
                manifest_sha256: "abc".to_string(),
                created_at_ms: 1,
                pgid: None,
            };
            let valid_bytes = serde_json::to_vec(&valid).unwrap();
            let outside = meta_dir.join("outside.json");
            std::fs::write(&outside, &valid_bytes).unwrap();
            symlink(&outside, meta_path(&meta_dir, "job-link")).unwrap();
            assert!(
                read_meta(&meta_dir, "job-link").is_err(),
                "O_NOFOLLOW must reject symlinked job metadata"
            );
        }

        let _ = std::fs::remove_dir_all(&meta_dir);
    }

    #[test]
    fn job_output_mutex_recovers_after_poison() {
        let output = Arc::new(Mutex::new(OutputLog::new(4096)));
        push_job_output(&output, ComputeOutputStream::Stdout, b"hello ");

        let poisoned_ref = Arc::clone(&output);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_ref.lock().unwrap();
            panic!("intentional poison");
        })
        .join();
        assert!(output.is_poisoned());

        push_job_output(&output, ComputeOutputStream::Stderr, b"world");
        assert_eq!(job_output_total_bytes(&output), 11);

        let (stop, _) = watch::channel(None);
        let job = Job {
            id: "job-poison".to_string(),
            client: "srv-1".to_string(),
            idempotency_key: String::new(),
            fingerprint: String::new(),
            spec: placeholder_spec(),
            parts: Vec::new(),
            manifest_sha256: String::new(),
            state: ComputeJobState::Running,
            seq: 1,
            created_at_ms: 0,
            started_at_ms: Some(1),
            finished_at_ms: None,
            exit: ExitInfo::default(),
            error_code: None,
            received_bytes: 0,
            expected_bytes: 0,
            output: Some(output),
            output_bytes: 0,
            stop,
            io: Arc::new(tokio::sync::Mutex::new(())),
            receipt: None,
            last_activity_ms: 0,
            running: true,
            finishing: false,
        };
        assert_eq!(job.view(None).output_bytes, 11);
    }
}
