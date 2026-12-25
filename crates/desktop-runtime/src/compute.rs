//! Runtime side of the compute worker (issue #45, Phase 2).
//!
//! `ComputeRuntime` lets an Agent session run a command on a paired compute
//! worker through `vibex_remote_exec`/`vibex_remote_job`/
//! `vibex_remote_job_cancel`, and feeds the desktop's compute status view.
//! For every job it:
//!
//! 1. packs the session's checkout (tracked and untracked files, no `.git`, no
//!    ignored files) with the workspace snapshot crate into a private staging
//!    directory under `<runtime home>/compute-jobs/<jobId>/`;
//! 2. raises a human approval card naming the worker, the command, the
//!    directory, the environment keys, the files and any secret findings —
//!    unless the human already allowed this worker for this session;
//! 3. submits the job and uploads the snapshot over reverse device RPCs
//!    (`device.exec.submit`/`upload_chunk`), then deletes the staging copy;
//! 4. mirrors the job's state and output (`device.exec.read`) until the
//!    worker reports it settled with a wipe receipt, then releases it.
//!
//! Every job is a row in the `compute_jobs` ledger; submits, denials, cancels
//! and receipts are written to the remote audit log per call. A worker must be
//! enabled for agents by a human first; a fresh pairing is never usable by an
//! Agent on its own.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;
use vibex_core::workspace_snapshot::{SnapshotGitMode, SnapshotLimits, SnapshotSelection};
use vibex_core::{
    AgentSession, COMPUTE_JOB_CHUNK_BYTES, COMPUTE_JOB_DEFAULT_DISK_BYTES,
    COMPUTE_JOB_DEFAULT_OUTPUT_BYTES, COMPUTE_JOB_DEFAULT_TIMEOUT_MS, COMPUTE_JOB_MANIFEST_PART_ID,
    COMPUTE_JOB_MAX_IDEMPOTENCY_KEY_CHARS, COMPUTE_JOB_READ_MAX_BYTES, ComputeExecJobRequest,
    ComputeExecListJobsResponse, ComputeExecMethod, ComputeExecReadResponse,
    ComputeExecStatusResponse, ComputeExecSubmitRequest, ComputeExecUploadChunkRequest,
    ComputeJobSpec, ComputeJobView, ComputeSnapshotPart, ComputeWipeReceipt, DeviceId,
    ErrorCategory, PermissionActionDetail, PermissionRequest, PermissionRequestStatus,
    PermissionResponseKind, PermissionRiskCategory, REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1,
    RemoteAuditAction, RemoteAuditOutcome, RemoteAuditRecord, RemoteAuditTargetKind,
    RemoteDeviceRole, RemoteDeviceRpcRequestV2, RemoteDeviceStatus, RequestId, VibexError,
    VibexResult, VibexSessionId, VibexUseRef, VibexUseResourceKind, compute_codes, hex_sha256,
    unix_timestamp_ms, vibex_use_codes,
};
use vibex_db::{
    ComputeJobLedgerRecord, ComputeJobRepository, PermissionRepository, RemoteAuditRepository,
    RemoteDeviceRepository,
};
use vibex_remote::{ConnectedDeviceCapabilitySnapshot, RemoteGateway};

use vibex_agent::AgentManager;

const COMPUTE_WORKERS_FILE: &str = "compute-workers.json";
const COMPUTE_JOBS_DIR: &str = "compute-jobs";
const APPROVAL_TTL_MS: i64 = 10 * 60 * 1000;
const APPROVAL_POLL: Duration = Duration::from_millis(250);
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const RPC_TIMEOUT_MS: u32 = 30_000;
const CANCEL_TIMEOUT_MS: u32 = 60_000;
/// How long a job whose worker is unreachable is kept waiting for it.
const RECONNECT_WINDOW_MS: i64 = 15 * 60 * 1000;
/// Output kept per job on the runtime for agents and the status view.
const MIRROR_BYTES: u64 = 4 * 1024 * 1024;
/// Live jobs (with output) are kept this long after they settle.
const LIVE_RETENTION_MS: i64 = 30 * 60 * 1000;
const COMMAND_SUMMARY_CHARS: usize = 200;
const TOOL_OUTPUT_DEFAULT_CHARS: usize = 16_000;
const TOOL_OUTPUT_MAX_CHARS: usize = 64_000;
const TOOL_MAX_WAIT_MS: u64 = 25_000;
const TOOL_CANCEL_WAIT: Duration = Duration::from_secs(20);
const CHUNK_ATTEMPTS: u32 = 3;

/// Runtime-side states before and after the worker's own states.
pub mod job_states {
    pub const PACKING: &str = "packing";
    pub const AWAITING_APPROVAL: &str = "awaiting_approval";
    pub const UPLOADING: &str = "uploading";
    pub const DENIED: &str = "denied";
    pub const ERROR: &str = "error";
    pub const CANCELLED: &str = "cancelled";
    pub const LOST: &str = "lost";

    /// Whether the job will not change any more.
    pub fn is_terminal(state: &str) -> bool {
        matches!(
            state,
            "succeeded" | "failed" | "cancelled" | "timed_out" | "lost" | "denied" | "error"
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedComputeWorkers {
    #[serde(default)]
    enabled_device_ids: Vec<String>,
}

/// One paired compute worker, for the status view and tool routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerSummary {
    pub device_id: String,
    pub display_name: String,
    pub active: bool,
    pub connected: bool,
    /// The connection advertises `compute_exec.jobs.v1`.
    pub runs_jobs: bool,
    /// A human allowed agents to use this worker.
    pub enabled: bool,
    pub status: Option<ComputeExecStatusResponse>,
}

impl ComputeWorkerSummary {
    pub fn usable(&self) -> bool {
        self.active && self.connected && self.runs_jobs && self.enabled
    }
}

/// One job, for the status view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeJobSummary {
    pub job_id: String,
    pub session_id: String,
    pub device_id: String,
    pub worker_name: String,
    pub command: String,
    pub state: String,
    pub exit_code: Option<i64>,
    pub error_code: Option<String>,
    pub created_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub output_bytes: u64,
    pub receipt: Option<ComputeWipeReceipt>,
    /// The worker is unreachable; the job waits for it.
    pub disconnected: bool,
}

impl ComputeJobSummary {
    pub fn is_terminal(&self) -> bool {
        job_states::is_terminal(&self.state)
    }
}

/// Mirror of a job's output, by worker offset.
///
/// Offsets and sizes always count the worker's raw bytes (`len`), never the
/// decoded text: a chunk with invalid UTF-8 decodes to more bytes of text
/// than it covers, and mixing the two would make offsets drift.
#[derive(Debug, Default)]
struct OutputMirror {
    /// `(offset, raw byte length, text)`.
    chunks: VecDeque<(u64, u64, String)>,
    /// Bytes the runtime has read so far (the next worker offset to ask for).
    end: u64,
    /// Output before this offset is gone (dropped by the worker or here).
    start: u64,
    retained: u64,
}

impl OutputMirror {
    fn push(&mut self, offset: u64, len: u64, text: String) {
        if offset > self.end {
            // The worker dropped output we never saw.
            self.chunks.clear();
            self.retained = 0;
            self.start = offset;
        }
        self.end = offset + len;
        self.retained += len;
        self.chunks.push_back((offset, len, text));
        while self.retained > MIRROR_BYTES {
            let Some((_, dropped, _)) = self.chunks.pop_front() else {
                break;
            };
            self.retained = self.retained.saturating_sub(dropped);
            self.start = self
                .chunks
                .front()
                .map_or(self.end, |(offset, _, _)| *offset);
        }
    }

    /// Text after `after`, at most `max_chars` characters; returns the text,
    /// the offset it starts at, and the offset to read from next. A chunk
    /// whose text is not byte-for-byte its raw bytes (it held invalid UTF-8)
    /// is never split: it is returned whole or left for the next read.
    fn read(&self, after: u64, max_chars: usize) -> (String, u64, u64) {
        let begin = after.max(self.start);
        let mut out = String::new();
        let mut next = begin;
        let mut budget = max_chars;
        for (offset, len, text) in &self.chunks {
            let chunk_end = offset + len;
            if chunk_end <= next {
                continue;
            }
            if budget == 0 {
                break;
            }
            if text.len() as u64 == *len {
                let mut skip = usize::try_from(next.saturating_sub(*offset)).unwrap_or(0);
                while skip < text.len() && !text.is_char_boundary(skip) {
                    skip += 1;
                }
                let rest = &text[skip.min(text.len())..];
                let taken = rest.chars().take(budget).collect::<String>();
                budget -= taken.chars().count();
                next = offset + (skip + taken.len()) as u64;
                out.push_str(&taken);
                if next < chunk_end {
                    break;
                }
            } else {
                let chars = text.chars().count();
                if !out.is_empty() && chars > budget {
                    break;
                }
                budget = budget.saturating_sub(chars);
                next = chunk_end;
                out.push_str(text);
            }
        }
        let started = if out.is_empty() { next } else { begin };
        (out, started, next.max(begin).min(self.end.max(begin)))
    }
}

struct LiveJob {
    state: StdMutex<LiveState>,
    cancel: watch::Sender<bool>,
}

struct LiveState {
    record: ComputeJobLedgerRecord,
    worker_name: String,
    view: Option<ComputeJobView>,
    output: OutputMirror,
    disconnected: bool,
    error_message: Option<String>,
}

/// Everything the job driver needs, fixed when the job is accepted.
struct DrivePlan {
    job_id: String,
    session_id: VibexSessionId,
    workspace_id: Option<vibex_core::WorkspaceId>,
    workspace_root: PathBuf,
    device_id: DeviceId,
    worker_name: String,
    worker_status: Option<ComputeExecStatusResponse>,
    idempotency_key: String,
    spec: ComputeJobSpec,
}

/// A packed snapshot ready to ship.
struct PackedJob {
    parts: Vec<(ComputeSnapshotPart, PathBuf)>,
    file_count: usize,
    total_bytes: u64,
    secret_findings: Vec<String>,
    /// The first few shipped paths, for the approval card.
    sample_paths: Vec<String>,
    /// The checkout actually packed (the session root or a parent of it).
    root_path: PathBuf,
    /// The session root's path inside the shipped checkout ("" when the
    /// session works at the checkout's top level).
    root_prefix: String,
}

/// What a finished drive settles the ledger to.
struct Settled {
    state: String,
    error_code: Option<String>,
    error_message: Option<String>,
}

impl Settled {
    fn error(error: &VibexError) -> Self {
        Self {
            state: job_states::ERROR.to_string(),
            error_code: Some(error.code.clone()),
            error_message: Some(error.message.clone()),
        }
    }
}

pub struct ComputeRuntime {
    home_dir: PathBuf,
    db_path: PathBuf,
    manager: Arc<AgentManager>,
    gateway: RemoteGateway,
    enabled: StdMutex<BTreeSet<String>>,
    /// `(session, worker)` pairs a human allowed for the whole session.
    session_grants: StdMutex<HashSet<(String, String)>>,
    jobs: StdMutex<HashMap<String, Arc<LiveJob>>>,
    statuses: StdMutex<HashMap<String, ComputeExecStatusResponse>>,
    changed: watch::Sender<u64>,
    /// Set once the ledger's migrations ran; every later open skips them.
    migrated: Arc<AtomicBool>,
}

/// Opens the runtime database, applying migrations only the first time.
fn open_database(db_path: &Path, migrated: &AtomicBool) -> VibexResult<vibex_db::DbConnection> {
    let mut conn = vibex_db::open_database(db_path)?;
    if !migrated.load(Ordering::Acquire) {
        vibex_db::apply_migrations(&mut conn)?;
        migrated.store(true, Ordering::Release);
    }
    Ok(conn)
}

/// Writes one per-call audit row against the worker device. The audit
/// vocabulary is not unknown-safe on older clients, so jobs reuse the existing
/// `mutation_*` actions with a `compute_job:<id>` target.
fn write_audit(
    conn: &vibex_db::DbConnection,
    device_id: &DeviceId,
    job_id: Option<&str>,
    action: RemoteAuditAction,
    outcome: RemoteAuditOutcome,
    summary: &str,
) {
    let record = RemoteAuditRecord {
        audit_id: RequestId::new(),
        device_id: Some(device_id.clone()),
        action,
        target_kind: RemoteAuditTargetKind::Device,
        target_id: Some(job_id.map_or_else(
            || "compute_worker".to_string(),
            |id| format!("compute_job:{id}"),
        )),
        outcome,
        redacted_summary: vibex_bot::redaction::redact_secrets(summary).sanitized,
        request_id: None,
        correlation_id: None,
        created_at_ms: unix_timestamp_ms(),
        event_count: 1,
    };
    if let Err(error) = RemoteAuditRepository::insert(conn, &record) {
        tracing::warn!(target: "vibex_compute", code = %error.code, "compute audit row was not written");
    }
}

/// Paired compute workers as the ledger, the gateway and the caches see them.
fn worker_summaries(
    conn: &vibex_db::DbConnection,
    connected: &[ConnectedDeviceCapabilitySnapshot],
    enabled: &BTreeSet<String>,
    statuses: &HashMap<String, ComputeExecStatusResponse>,
) -> VibexResult<Vec<ComputeWorkerSummary>> {
    Ok(RemoteDeviceRepository::list(conn)?
        .into_iter()
        .filter(|record| record.device_role == RemoteDeviceRole::ComputeWorker)
        .map(|record| {
            let device_id = record.detail.device_id.as_str().to_string();
            let mine = connected
                .iter()
                .filter(|device| device.device_id == record.detail.device_id)
                .collect::<Vec<_>>();
            ComputeWorkerSummary {
                display_name: record.detail.display_name.clone(),
                active: record.detail.status == RemoteDeviceStatus::Active,
                connected: !mine.is_empty(),
                runs_jobs: mine.iter().any(|device| {
                    device
                        .capabilities
                        .iter()
                        .any(|capability| capability == REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1)
                }),
                enabled: enabled.contains(&device_id),
                status: statuses.get(&device_id).cloned(),
                device_id,
            }
        })
        .collect())
}

fn not_found() -> VibexError {
    VibexError::new(
        ErrorCategory::Permission,
        vibex_use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
        "no such job in this session",
    )
}

static COMPUTE_WORKERS_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_private_compute_workers_temp(
    path: &Path,
    file_name: &str,
) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = COMPUTE_WORKERS_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary compute workers file for {}",
            path.display()
        ),
    ))
}

fn rename_compute_workers_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_compute_workers_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "compute workers path must include a file name",
            )
        })?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let (tmp_path, mut file) = create_unique_private_compute_workers_temp(path, &file_name)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_compute_workers_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

fn storage(error: impl std::fmt::Display) -> VibexError {
    VibexError::storage("compute_storage_failed", "compute job storage failed")
        .with_diagnostic("error", error.to_string())
}

const MAX_COMPUTE_WORKERS_FILE_BYTES: usize = 256 * 1024;

fn load_enabled_compute_workers(home_dir: &Path) -> BTreeSet<String> {
    crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
        &home_dir.join(COMPUTE_WORKERS_FILE),
        MAX_COMPUTE_WORKERS_FILE_BYTES,
    )
    .ok()
    .and_then(|raw| serde_json::from_str::<PersistedComputeWorkers>(&raw).ok())
    .map(|file| file.enabled_device_ids.into_iter().collect())
    .unwrap_or_default()
}

impl ComputeRuntime {
    pub fn new(home_dir: PathBuf, manager: Arc<AgentManager>, gateway: RemoteGateway) -> Arc<Self> {
        let db_path = manager.database_path().to_path_buf();
        let enabled = load_enabled_compute_workers(&home_dir);
        let (changed, _) = watch::channel(0);
        Arc::new(Self {
            home_dir,
            db_path,
            manager,
            gateway,
            enabled: StdMutex::new(enabled),
            session_grants: StdMutex::new(HashSet::new()),
            jobs: StdMutex::new(HashMap::new()),
            statuses: StdMutex::new(HashMap::new()),
            changed,
            migrated: Arc::new(AtomicBool::new(false)),
        })
    }

    fn open(&self) -> VibexResult<vibex_db::DbConnection> {
        open_database(&self.db_path, &self.migrated)
    }

    /// Runs `work` on a blocking thread with its own connection, so SQLite
    /// never blocks a Tokio worker.
    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&vibex_db::DbConnection) -> VibexResult<T> + Send + 'static,
    ) -> VibexResult<T> {
        let db_path = self.db_path.clone();
        let migrated = self.migrated.clone();
        tokio::task::spawn_blocking(move || work(&open_database(&db_path, &migrated)?))
            .await
            .map_err(|_| storage("a compute ledger task was interrupted"))?
    }

    /// Writes `record` to the ledger off the async thread.
    async fn save(&self, record: ComputeJobLedgerRecord) {
        let _ = self
            .blocking(move |conn| ComputeJobRepository::update(conn, &record))
            .await;
    }

    /// Writes an audit row off the async thread.
    async fn audit_async(
        &self,
        device_id: &DeviceId,
        job_id: Option<&str>,
        action: RemoteAuditAction,
        outcome: RemoteAuditOutcome,
        summary: String,
    ) {
        let device_id = device_id.clone();
        let job_id = job_id.map(str::to_string);
        let _ = self
            .blocking(move |conn| {
                write_audit(
                    conn,
                    &device_id,
                    job_id.as_deref(),
                    action,
                    outcome,
                    &summary,
                );
                Ok(())
            })
            .await;
    }

    fn cached_inputs(
        &self,
    ) -> (
        Vec<ConnectedDeviceCapabilitySnapshot>,
        BTreeSet<String>,
        HashMap<String, ComputeExecStatusResponse>,
    ) {
        (
            self.gateway.connected_device_capabilities(),
            self.enabled
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            self.statuses
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        )
    }

    async fn workers(&self) -> VibexResult<Vec<ComputeWorkerSummary>> {
        let (connected, enabled, statuses) = self.cached_inputs();
        self.blocking(move |conn| worker_summaries(conn, &connected, &enabled, &statuses))
            .await
    }

    fn notify(&self) {
        self.changed.send_modify(|version| *version += 1);
    }

    /// Wakes whenever a job's state or output changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Settles jobs a previous run left unfinished: the worker cancels and
    /// wipes them once this runtime stays disconnected past its grace period,
    /// and its receipt ledger keeps the proof. They are never resumed.
    pub fn start(self: &Arc<Self>) -> VibexResult<usize> {
        let _ = std::fs::remove_dir_all(self.home_dir.join(COMPUTE_JOBS_DIR));
        // The only place the ledger's migrations run; later opens skip them.
        let conn = self.open()?;
        let unfinished = ComputeJobRepository::list_unfinished(&conn)?;
        let count = unfinished.len();
        for mut record in unfinished {
            let now = unix_timestamp_ms();
            record.state = job_states::LOST.to_string();
            record.error_code = Some("compute_runtime_restarted".to_string());
            record.updated_at_ms = now;
            record.finished_at_ms = Some(now);
            ComputeJobRepository::update(&conn, &record)?;
        }
        Ok(count)
    }

    // -----------------------------------------------------------------------
    // Workers
    // -----------------------------------------------------------------------

    /// Paired compute workers with their connection state.
    pub fn list_workers(&self) -> VibexResult<Vec<ComputeWorkerSummary>> {
        let (connected, enabled, statuses) = self.cached_inputs();
        worker_summaries(&self.open()?, &connected, &enabled, &statuses)
    }

    /// Asks every connected worker for its status and caches the answers.
    /// The probes run concurrently, so one slow worker does not hold up
    /// the others.
    pub async fn refresh_worker_statuses(&self) -> VibexResult<Vec<ComputeWorkerSummary>> {
        let probes = self
            .workers()
            .await?
            .into_iter()
            .filter(|worker| worker.connected)
            .filter_map(|worker| {
                let device_id = DeviceId::parse(&worker.device_id).ok()?;
                Some(async move { (worker.device_id, self.worker_status(&device_id).await) })
            })
            .collect::<Vec<_>>();
        for (device_id, status) in futures_util::future::join_all(probes).await {
            if let Ok(status) = status {
                self.statuses
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(device_id, status);
            }
        }
        self.workers().await
    }

    async fn worker_status(&self, device_id: &DeviceId) -> VibexResult<ComputeExecStatusResponse> {
        self.call(device_id, ComputeExecMethod::Status, json!({}), 10_000)
            .await
    }

    /// Lets agents use (or stops them using) a worker. Audited.
    pub fn set_worker_enabled(&self, device_id: &str, enabled: bool) -> VibexResult<()> {
        let parsed = DeviceId::parse(device_id)?;
        let conn = self.open()?;
        let record = RemoteDeviceRepository::list(&conn)?
            .into_iter()
            .find(|record| {
                record.detail.device_id == parsed
                    && record.device_role == RemoteDeviceRole::ComputeWorker
            })
            .ok_or_else(|| {
                VibexError::validation("compute_worker_unknown", "no such compute worker")
            })?;
        let ids = {
            let mut set = self
                .enabled
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if enabled {
                set.insert(device_id.to_string());
            } else {
                set.remove(device_id);
            }
            set.iter().cloned().collect::<Vec<_>>()
        };
        if !enabled {
            // A worker that is switched off and on again asks for approval
            // again in every session.
            self.session_grants
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .retain(|(_, worker)| worker != device_id);
        }
        let encoded = serde_json::to_vec_pretty(&PersistedComputeWorkers {
            enabled_device_ids: ids,
        })
        .map_err(storage)?;
        write_compute_workers_atomic(&self.home_dir.join(COMPUTE_WORKERS_FILE), &encoded)
            .map_err(storage)?;
        write_audit(
            &conn,
            &parsed,
            None,
            RemoteAuditAction::MutationAllowed,
            RemoteAuditOutcome::Allowed,
            &format!(
                "Compute worker '{}' {} for agent jobs",
                record.detail.display_name,
                if enabled { "enabled" } else { "disabled" }
            ),
        );
        self.notify();
        Ok(())
    }

    /// Whether a session can start a job, and whether it has jobs to read.
    pub fn availability(&self, session_id: &VibexSessionId) -> (bool, bool) {
        let exec = self
            .list_workers()
            .map(|workers| workers.iter().any(ComputeWorkerSummary::usable))
            .unwrap_or(false);
        let jobs = self
            .open()
            .and_then(|conn| ComputeJobRepository::session_has_jobs(&conn, session_id.as_str()))
            .unwrap_or(false);
        (exec, jobs)
    }

    // -----------------------------------------------------------------------
    // Device RPC plumbing
    // -----------------------------------------------------------------------

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        device_id: &DeviceId,
        method: ComputeExecMethod,
        params: Value,
        timeout_ms: u32,
    ) -> VibexResult<T> {
        let outcome = self
            .gateway
            .call_device_rpc(
                device_id,
                RemoteDeviceRpcRequestV2::new(method.name(), Some(params), timeout_ms, None),
            )
            .await?;
        if !outcome.response.ok {
            let error = outcome
                .response
                .error
                .unwrap_or(vibex_core::RemoteDeviceRpcErrorV2 {
                    code: "compute_worker_error".to_string(),
                    message: "the worker refused the request".to_string(),
                    retryable: false,
                });
            return Err(VibexError::new(
                ErrorCategory::Remote,
                error.code,
                error.message,
            ));
        }
        serde_json::from_value(outcome.response.result.unwrap_or(Value::Null)).map_err(|_| {
            VibexError::new(
                ErrorCategory::Remote,
                "compute_worker_response_invalid",
                "the worker's answer could not be read",
            )
        })
    }

    // -----------------------------------------------------------------------
    // Agent tools
    // -----------------------------------------------------------------------

    /// `vibex_remote_exec`.
    pub async fn exec(
        self: &Arc<Self>,
        session: &AgentSession,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let invalid =
            |message: &str| VibexError::validation(vibex_use_codes::REQUEST_INVALID, message);
        let key = arguments
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|key| {
                !key.is_empty() && key.chars().count() <= COMPUTE_JOB_MAX_IDEMPOTENCY_KEY_CHARS
            })
            .ok_or_else(|| invalid("idempotencyKey must be 1..=160 characters"))?
            .to_string();
        let wait_ms = arguments
            .get("waitMs")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(TOOL_MAX_WAIT_MS);
        // The fingerprint is the request itself (how long to wait aside), so a
        // retry is recognised before any worker is contacted.
        let fingerprint = {
            let mut request = arguments.clone();
            if let Some(object) = request.as_object_mut() {
                object.remove("waitMs");
            }
            hex_sha256(&vibex_core::canonical_json_vec(&request).unwrap_or_default())
        };
        let session_key = (session.id.as_str().to_string(), key.clone());
        if let Some(existing) = self
            .blocking(move |conn| {
                ComputeJobRepository::get_by_key(conn, &session_key.0, &session_key.1)
            })
            .await?
        {
            return self.replay(existing, &fingerprint, wait_ms).await;
        }
        let worker = self
            .resolve_worker(arguments.get("workerRef").and_then(Value::as_str))
            .await?;
        let device_id = DeviceId::parse(&worker.device_id)?;
        let limits = worker.status.as_ref().and_then(|status| status.limits);
        let env = match arguments.get("env") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(Value::Object(map)) => map
                .iter()
                .map(|(name, value)| {
                    value
                        .as_str()
                        .map(|value| (name.clone(), value.to_string()))
                        .ok_or_else(|| invalid("env values must be strings"))
                })
                .collect::<VibexResult<_>>()?,
            Some(_) => return Err(invalid("env must be an object of strings")),
        };
        let argv = match arguments.get("argv") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| invalid("argv items must be strings"))
                })
                .collect::<VibexResult<_>>()?,
            Some(_) => return Err(invalid("argv must be an array of strings")),
        };
        let spec = ComputeJobSpec {
            command: arguments
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_string),
            argv,
            shell: arguments
                .get("shell")
                .and_then(Value::as_str)
                .map(str::to_string),
            cwd: arguments
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_matches('/')
                .to_string(),
            env,
            timeout_ms: arguments
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .unwrap_or(COMPUTE_JOB_DEFAULT_TIMEOUT_MS),
            max_output_bytes: arguments
                .get("maxOutputBytes")
                .and_then(Value::as_u64)
                .unwrap_or(COMPUTE_JOB_DEFAULT_OUTPUT_BYTES),
            max_disk_bytes: limits.map_or(COMPUTE_JOB_DEFAULT_DISK_BYTES, |limits| {
                limits.max_disk_bytes.min(COMPUTE_JOB_DEFAULT_DISK_BYTES)
            }),
        };
        spec.validate()?;
        if let Some(status) = worker.status.as_ref()
            && !status.env_allowlist.is_empty()
        {
            let denied = spec
                .env
                .keys()
                .filter(|name| !status.env_allowlist.contains(name))
                .cloned()
                .collect::<Vec<_>>();
            if !denied.is_empty() {
                return Err(VibexError::validation(
                    compute_codes::ENV_DENIED,
                    "the worker does not allow some environment variables",
                )
                .with_diagnostic("keys", denied.join(",")));
            }
        }
        let now = unix_timestamp_ms();
        let record = ComputeJobLedgerRecord {
            job_id: RequestId::new().as_str().to_string(),
            session_id: session.id.as_str().to_string(),
            device_id: device_id.as_str().to_string(),
            worker_job_id: None,
            idempotency_key: key.clone(),
            spec_fingerprint: fingerprint.clone(),
            command_summary: vibex_bot::redaction::redact_secrets(
                &spec.display_command(COMMAND_SUMMARY_CHARS),
            )
            .sanitized,
            state: job_states::PACKING.to_string(),
            exit_code: None,
            error_code: None,
            receipt_json: None,
            created_at_ms: now,
            updated_at_ms: now,
            finished_at_ms: None,
        };
        let (stored, inserted) = self
            .blocking(move |conn| ComputeJobRepository::insert_or_get(conn, &record))
            .await?;
        if !inserted {
            // A concurrent call with the same key won the insert.
            return self.replay(stored, &fingerprint, wait_ms).await;
        }

        let (cancel, _) = watch::channel(false);
        let live = Arc::new(LiveJob {
            state: StdMutex::new(LiveState {
                record: stored.clone(),
                worker_name: worker.display_name.clone(),
                view: None,
                output: OutputMirror::default(),
                disconnected: false,
                error_message: None,
            }),
            cancel,
        });
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(stored.job_id.clone(), live.clone());
        let plan = DrivePlan {
            job_id: stored.job_id.clone(),
            session_id: session.id.clone(),
            workspace_id: Some(session.workspace_id.clone()),
            workspace_root: PathBuf::from(&session.workspace_root),
            device_id,
            worker_name: worker.display_name,
            worker_status: worker.status,
            idempotency_key: key,
            spec,
        };
        let runtime = Arc::clone(self);
        tokio::spawn(async move { runtime.drive(live, plan).await });
        self.notify();
        self.wait_and_view(&stored.job_id, 0, TOOL_OUTPUT_DEFAULT_CHARS, wait_ms, true)
            .await
    }

    async fn replay(
        &self,
        existing: ComputeJobLedgerRecord,
        fingerprint: &str,
        wait_ms: u64,
    ) -> VibexResult<Value> {
        if existing.spec_fingerprint != fingerprint {
            return Err(VibexError::conflict(
                vibex_use_codes::IDEMPOTENCY_PAYLOAD_CONFLICT,
                "this idempotency key was already used for a different job",
            )
            .with_diagnostic("jobRef", job_ref(&existing.job_id).as_uri()));
        }
        let mut view = self
            .wait_and_view(
                &existing.job_id,
                0,
                TOOL_OUTPUT_DEFAULT_CHARS,
                wait_ms,
                true,
            )
            .await?;
        view["replayed"] = json!(true);
        Ok(view)
    }

    /// `vibex_remote_job`.
    pub async fn job(&self, session_id: &VibexSessionId, arguments: &Value) -> VibexResult<Value> {
        let job_id = self.session_job(session_id, arguments).await?;
        let after = arguments
            .get("afterOffset")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let max_chars = arguments.get("maxChars").and_then(Value::as_u64).map_or(
            TOOL_OUTPUT_DEFAULT_CHARS,
            |value| {
                usize::try_from(value)
                    .unwrap_or(TOOL_OUTPUT_MAX_CHARS)
                    .clamp(1, TOOL_OUTPUT_MAX_CHARS)
            },
        );
        let wait_ms = arguments
            .get("waitMs")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(TOOL_MAX_WAIT_MS);
        self.wait_and_view(&job_id, after, max_chars, wait_ms, false)
            .await
    }

    /// `vibex_remote_job_cancel`.
    pub async fn cancel_for_session(
        &self,
        session_id: &VibexSessionId,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let job_id = self.session_job(session_id, arguments).await?;
        let reason = arguments
            .get("reason")
            .and_then(Value::as_str)
            .map(|reason| reason.chars().take(200).collect::<String>());
        // Inside the 30 s tool budget; a slower kill-and-wipe finishes in the
        // background and `vibex_remote_job` reports it.
        self.cancel(
            &job_id,
            reason.as_deref().unwrap_or("cancelled by the agent"),
            TOOL_CANCEL_WAIT,
        )
        .await?;
        self.view_json(&job_id, 0, TOOL_OUTPUT_DEFAULT_CHARS, true)
    }

    async fn session_job(
        &self,
        session_id: &VibexSessionId,
        arguments: &Value,
    ) -> VibexResult<String> {
        let reference = arguments
            .get("jobRef")
            .and_then(Value::as_str)
            .and_then(VibexUseRef::parse)
            .filter(|reference| reference.kind == VibexUseResourceKind::Job)
            .ok_or_else(|| {
                VibexError::validation(
                    vibex_use_codes::REQUEST_INVALID,
                    "jobRef must be vibex://job/<id>",
                )
            })?;
        let record = self
            .blocking(move |conn| ComputeJobRepository::get(conn, &reference.id))
            .await?
            .ok_or_else(not_found)?;
        if record.session_id != session_id.as_str() {
            return Err(not_found());
        }
        Ok(record.job_id)
    }

    async fn resolve_worker(&self, reference: Option<&str>) -> VibexResult<ComputeWorkerSummary> {
        let wanted = match reference {
            Some(reference) => Some(
                VibexUseRef::parse(reference)
                    .filter(|reference| reference.kind == VibexUseResourceKind::Worker)
                    .ok_or_else(|| {
                        VibexError::validation(
                            vibex_use_codes::REQUEST_INVALID,
                            "workerRef must be vibex://worker/<deviceId>",
                        )
                    })?
                    .id,
            ),
            None => None,
        };
        let mut worker = self
            .workers()
            .await?
            .into_iter()
            .filter(|worker| wanted.as_ref().is_none_or(|id| *id == worker.device_id))
            .find(ComputeWorkerSummary::usable)
            .ok_or_else(|| {
                VibexError::capability(
                    vibex_use_codes::CAPABILITY_UNAVAILABLE,
                    "no compute worker that a human enabled for agents is connected and running jobs",
                )
            })?;
        let device_id = DeviceId::parse(&worker.device_id)?;
        if let Ok(status) = self.worker_status(&device_id).await {
            self.statuses
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(worker.device_id.clone(), status.clone());
            worker.status = Some(status);
        }
        if let Some(reason) = worker
            .status
            .as_ref()
            .and_then(|status| status.jobs_unavailable_reason.clone())
        {
            return Err(VibexError::capability(
                reason,
                "the compute worker is not taking jobs right now",
            ));
        }
        Ok(worker)
    }

    /// Waits up to `wait_ms` for the job to change (or, for `until_terminal`,
    /// to finish), then renders it.
    async fn wait_and_view(
        &self,
        job_id: &str,
        after: u64,
        max_chars: usize,
        wait_ms: u64,
        until_terminal: bool,
    ) -> VibexResult<Value> {
        if wait_ms > 0 {
            let mut changes = self.changed.subscribe();
            let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
            let initial = self.summary(job_id)?;
            loop {
                let current = self.summary(job_id)?;
                if current.is_terminal()
                    || (!until_terminal
                        && (current.state != initial.state || current.output_bytes > after))
                {
                    break;
                }
                if tokio::time::timeout_at(deadline, changes.changed())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
        self.view_json(job_id, after, max_chars, until_terminal)
    }

    fn view_json(
        &self,
        job_id: &str,
        after: u64,
        max_chars: usize,
        tail: bool,
    ) -> VibexResult<Value> {
        let summary = self.summary(job_id)?;
        let live = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(job_id)
            .cloned();
        let (text, offset, next, truncated_before, error_message) = match live {
            Some(live) => {
                let state = live
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let output = &state.output;
                let after = if tail {
                    // The tail, ending at what has been read so far.
                    output
                        .end
                        .saturating_sub(max_chars as u64)
                        .max(output.start)
                        .max(after)
                } else {
                    after
                };
                let (text, offset, next) = output.read(after, max_chars);
                (
                    text,
                    offset,
                    next,
                    output.start,
                    state.error_message.clone(),
                )
            }
            None => (
                String::new(),
                summary.output_bytes,
                summary.output_bytes,
                summary.output_bytes,
                None,
            ),
        };
        let mut view = json!({
            "jobRef": job_ref(job_id).as_uri(),
            "workerRef": VibexUseRef::new(VibexUseResourceKind::Worker, summary.device_id.clone()).as_uri(),
            "worker": summary.worker_name,
            "state": summary.state,
            "output": text,
            "outputOffset": offset,
            "nextOffset": next,
            "outputBytes": summary.output_bytes,
            "truncatedBefore": truncated_before,
            "more": next < summary.output_bytes,
            "disconnected": summary.disconnected,
        });
        if let Some(code) = summary.exit_code {
            view["exitCode"] = json!(code);
        }
        if let Some(code) = summary.error_code {
            view["errorCode"] = json!(code);
        }
        if let Some(message) = error_message {
            view["errorMessage"] = json!(message);
        }
        if let Some(receipt) = summary.receipt {
            view["receipt"] = serde_json::to_value(receipt).unwrap_or(Value::Null);
        }
        if summary.state == job_states::AWAITING_APPROVAL {
            view["hint"] = json!("waiting for a human to approve the run; poll vibex_remote_job");
        }
        Ok(view)
    }

    // -----------------------------------------------------------------------
    // Status view
    // -----------------------------------------------------------------------

    /// One job, live state first, the ledger otherwise.
    fn summary(&self, job_id: &str) -> VibexResult<ComputeJobSummary> {
        let live = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(job_id)
            .cloned();
        if let Some(live) = live {
            let state = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            return Ok(summary_of(
                &state.record,
                &state.worker_name,
                state.view.as_ref(),
                state.disconnected,
            ));
        }
        let record = ComputeJobRepository::get(&self.open()?, job_id)?.ok_or_else(not_found)?;
        let name = self.worker_name(&record.device_id);
        Ok(summary_of(&record, &name, None, false))
    }

    fn worker_name(&self, device_id: &str) -> String {
        self.open()
            .ok()
            .and_then(|conn| RemoteDeviceRepository::list(&conn).ok())
            .and_then(|records| {
                records
                    .into_iter()
                    .find(|record| record.detail.device_id.as_str() == device_id)
                    .map(|record| record.detail.display_name)
            })
            .unwrap_or_else(|| device_id.to_string())
    }

    /// The most recent jobs, newest first: one ledger read on a blocking
    /// thread, live state where a job is still driven.
    pub async fn list_jobs(&self, limit: usize) -> VibexResult<Vec<ComputeJobSummary>> {
        let limit = i64::try_from(limit).unwrap_or(50);
        let (records, names) = self
            .blocking(move |conn| {
                let records = ComputeJobRepository::list_recent(conn, limit)?;
                let names = RemoteDeviceRepository::list(conn)?
                    .into_iter()
                    .map(|record| {
                        (
                            record.detail.device_id.as_str().to_string(),
                            record.detail.display_name,
                        )
                    })
                    .collect::<HashMap<_, _>>();
                Ok((records, names))
            })
            .await?;
        let live = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Ok(records
            .into_iter()
            .map(|record| {
                if let Some(job) = live.get(&record.job_id) {
                    let state = job
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    return summary_of(
                        &state.record,
                        &state.worker_name,
                        state.view.as_ref(),
                        state.disconnected,
                    );
                }
                let name = names
                    .get(&record.device_id)
                    .cloned()
                    .unwrap_or_else(|| record.device_id.clone());
                summary_of(&record, &name, None, false)
            })
            .collect())
    }

    /// Cancels a job (from the status view or an agent). Returns once the
    /// worker reports the job settled, or after `wait` (the cancel goes on in
    /// the background either way).
    pub async fn cancel(
        &self,
        job_id: &str,
        reason: &str,
        wait: Duration,
    ) -> VibexResult<ComputeJobSummary> {
        let live = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(job_id)
            .cloned();
        let Some(live) = live else {
            // Nothing drives the job any more; it is already settled.
            return self.summary(job_id);
        };
        let device_id = {
            let state = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            DeviceId::parse(&state.record.device_id).ok()
        };
        if let Some(device_id) = device_id.as_ref() {
            self.audit_async(
                device_id,
                Some(job_id),
                RemoteAuditAction::MutationAllowed,
                RemoteAuditOutcome::Allowed,
                format!("Compute job {job_id} cancel requested: {reason}"),
            )
            .await;
        }
        live.cancel.send_replace(true);
        let mut changes = self.changed.subscribe();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if self.summary(job_id)?.is_terminal() {
                break;
            }
            if tokio::time::timeout_at(deadline, changes.changed())
                .await
                .is_err()
            {
                break;
            }
        }
        self.summary(job_id)
    }

    // -----------------------------------------------------------------------
    // The job driver
    // -----------------------------------------------------------------------

    async fn drive(self: Arc<Self>, live: Arc<LiveJob>, plan: DrivePlan) {
        let staging = self.home_dir.join(COMPUTE_JOBS_DIR).join(&plan.job_id);
        let settled = self.drive_inner(&live, &plan, &staging).await;
        let _ = tokio::task::spawn_blocking({
            let staging = staging.clone();
            move || std::fs::remove_dir_all(staging)
        })
        .await;
        let now = unix_timestamp_ms();
        // The settled record is written and audited before anyone can see the
        // job as finished, so a reader that sees it finished finds its row.
        let (record, receipt) = {
            let state = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut record = state.record.clone();
            record.state = settled.state.clone();
            if settled.error_code.is_some() {
                record.error_code = settled.error_code.clone();
            }
            record.updated_at_ms = now;
            record.finished_at_ms = Some(now);
            (
                record,
                state.view.as_ref().and_then(|view| view.receipt.clone()),
            )
        };
        self.save(record.clone()).await;
        {
            if record.worker_job_id.is_some() {
                let summary = match receipt.as_ref() {
                    Some(receipt) => format!(
                        "Compute job {} on worker '{}' ended {} (exit {}); wipe receipt: {} files, {} dirs, {} links, {} bytes removed, verified absent: {}, reason {:?}, manifest sha256 {}",
                        record.job_id,
                        plan.worker_name,
                        record.state,
                        record
                            .exit_code
                            .map_or_else(|| "none".to_string(), |code| code.to_string()),
                        receipt.removed_files,
                        receipt.removed_dirs,
                        receipt.removed_symlinks,
                        receipt.removed_bytes,
                        receipt.verified_absent,
                        receipt.reason,
                        receipt.manifest_sha256.as_deref().unwrap_or("none"),
                    ),
                    None => format!(
                        "Compute job {} on worker '{}' ended {} without a wipe receipt ({})",
                        record.job_id,
                        plan.worker_name,
                        record.state,
                        record
                            .error_code
                            .as_deref()
                            .unwrap_or("no receipt reported"),
                    ),
                };
                let verified = receipt
                    .as_ref()
                    .is_some_and(|receipt| receipt.verified_absent);
                self.audit_async(
                    &plan.device_id,
                    Some(&record.job_id),
                    if verified {
                        RemoteAuditAction::MutationAllowed
                    } else {
                        RemoteAuditAction::MutationDenied
                    },
                    if verified {
                        RemoteAuditOutcome::Allowed
                    } else {
                        RemoteAuditOutcome::Failed
                    },
                    summary,
                )
                .await;
            }
        }
        {
            let mut state = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.record = record;
            state.disconnected = false;
            if settled.error_message.is_some() {
                state.error_message = settled.error_message;
            }
        }
        self.notify();
        // Keep the output readable for a while, then forget the live job.
        let runtime = Arc::clone(&self);
        let job_id = plan.job_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(LIVE_RETENTION_MS as u64)).await;
            runtime
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&job_id);
        });
    }

    async fn set_state(&self, live: &LiveJob, state: &str) {
        let record = {
            let mut guard = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.record.state = state.to_string();
            guard.record.updated_at_ms = unix_timestamp_ms();
            guard.record.clone()
        };
        self.save(record).await;
        self.notify();
    }

    fn worker_still_enabled(&self, device_id: &DeviceId) -> bool {
        self.enabled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(device_id.as_str())
    }

    fn cancelled(live: &LiveJob) -> bool {
        *live.cancel.borrow()
    }

    async fn drive_inner(&self, live: &LiveJob, plan: &DrivePlan, staging: &Path) -> Settled {
        let cancelled_early = || Settled {
            state: job_states::CANCELLED.to_string(),
            error_code: None,
            error_message: Some("cancelled before anything was shipped".to_string()),
        };
        // 1. Pack the session's checkout.
        let packed = {
            let root = plan.workspace_root.clone();
            let dir = staging.to_path_buf();
            match tokio::task::spawn_blocking(move || pack_job_snapshot(&root, &dir)).await {
                Ok(Ok(packed)) => packed,
                Ok(Err(error)) => return Settled::error(&error),
                Err(_) => {
                    return Settled::error(&VibexError::process(
                        "compute_pack_failed",
                        "packing the workspace was interrupted",
                    ));
                }
            }
        };
        if Self::cancelled(live) {
            return cancelled_early();
        }

        // 2. Approval. A session grant covers runs that ship nothing that
        // looks like a secret; a run with secret findings always asks.
        self.set_state(live, job_states::AWAITING_APPROVAL).await;
        let grant = (
            plan.session_id.as_str().to_string(),
            plan.device_id.as_str().to_string(),
        );
        let granted = packed.secret_findings.is_empty()
            && self
                .session_grants
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(&grant);
        if !granted {
            match self.request_approval(live, plan, &packed).await {
                Approval::Once => {}
                Approval::ForSession => {
                    self.session_grants
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(grant);
                }
                Approval::Denied => {
                    self.audit_async(
                        &plan.device_id,
                        Some(&plan.job_id),
                        RemoteAuditAction::MutationDenied,
                        RemoteAuditOutcome::Denied,
                        format!(
                            "Compute job {} on worker '{}' was not approved: {}",
                            plan.job_id,
                            plan.worker_name,
                            plan.spec.display_command(COMMAND_SUMMARY_CHARS)
                        ),
                    )
                    .await;
                    return Settled {
                        state: job_states::DENIED.to_string(),
                        error_code: Some("compute_job_denied".to_string()),
                        error_message: Some("a human did not approve this run".to_string()),
                    };
                }
                Approval::Cancelled => return cancelled_early(),
            }
        }

        // A human may have switched the worker off while the card was open.
        if !self.worker_still_enabled(&plan.device_id) {
            self.audit_async(
                &plan.device_id,
                Some(&plan.job_id),
                RemoteAuditAction::MutationDenied,
                RemoteAuditOutcome::Denied,
                format!(
                    "Compute job {} was not submitted: worker '{}' is no longer enabled for agents",
                    plan.job_id, plan.worker_name
                ),
            )
            .await;
            return Settled {
                state: job_states::DENIED.to_string(),
                error_code: Some("compute_worker_disabled".to_string()),
                error_message: Some("the worker was disabled for agents".to_string()),
            };
        }
        if Self::cancelled(live) {
            return cancelled_early();
        }

        // 3. Submit and upload.
        self.set_state(live, job_states::UPLOADING).await;
        let mut spec = plan.spec.clone();
        if !packed.root_prefix.is_empty() {
            spec.cwd = if spec.cwd.is_empty() {
                packed.root_prefix.clone()
            } else {
                format!("{}/{}", packed.root_prefix, spec.cwd)
            };
        }
        let submitted: ComputeJobView = match self
            .call(
                &plan.device_id,
                ComputeExecMethod::Submit,
                json!(ComputeExecSubmitRequest {
                    idempotency_key: format!("{}:{}", plan.job_id, plan.idempotency_key)
                        .chars()
                        .take(COMPUTE_JOB_MAX_IDEMPOTENCY_KEY_CHARS)
                        .collect(),
                    job: spec.clone(),
                    parts: packed.parts.iter().map(|(part, _)| part.clone()).collect(),
                }),
                RPC_TIMEOUT_MS,
            )
            .await
        {
            Ok(view) => view,
            Err(error) => return Settled::error(&error),
        };
        let worker_job_id = submitted.job_id.clone();
        let record = {
            let mut state = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.record.worker_job_id = Some(worker_job_id.clone());
            state.view = Some(submitted);
            state.record.clone()
        };
        self.save(record).await;
        {
            self.audit_async(
                &plan.device_id,
                Some(&plan.job_id),
                RemoteAuditAction::MutationAllowed,
                RemoteAuditOutcome::Allowed,
                format!(
                    "Compute job {} submitted to worker '{}' as {}: command sha256 {} \"{}\", cwd '{}', env keys [{}], {} files, {} bytes shipped",
                    plan.job_id,
                    plan.worker_name,
                    worker_job_id,
                    hex_sha256(spec.display_command(usize::MAX).as_bytes()),
                    spec.display_command(COMMAND_SUMMARY_CHARS),
                    spec.cwd,
                    spec.env.keys().cloned().collect::<Vec<_>>().join(","),
                    packed.file_count,
                    packed.total_bytes,
                ),
            )
            .await;
        }
        for (part, path) in &packed.parts {
            if let Err(error) = self
                .upload_part(live, plan, &worker_job_id, part, path)
                .await
            {
                if error.code == "compute_upload_cancelled" {
                    break;
                }
                // The worker wipes a half-shipped job when it is cancelled.
                let _ = self.cancel_on_worker(live, plan, &worker_job_id).await;
                return Settled::error(&error);
            }
        }
        // Everything is on the worker now; nothing of the checkout stays here.
        let staging = staging.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(staging)).await;

        // 4. Follow the job until the worker settles it.
        self.follow(live, plan, &worker_job_id).await
    }

    async fn upload_part(
        &self,
        live: &LiveJob,
        plan: &DrivePlan,
        worker_job_id: &str,
        part: &ComputeSnapshotPart,
        path: &Path,
    ) -> VibexResult<()> {
        for index in 0..part.chunk_count {
            if Self::cancelled(live) {
                return Err(VibexError::validation(
                    "compute_upload_cancelled",
                    "cancelled",
                ));
            }
            let offset = index * COMPUTE_JOB_CHUNK_BYTES;
            let len = COMPUTE_JOB_CHUNK_BYTES.min(part.size - offset.min(part.size));
            // File reads stay off the async thread.
            let chunk_path = path.to_path_buf();
            let data = tokio::task::spawn_blocking(move || {
                use std::io::{Read as _, Seek as _, SeekFrom};
                let mut file = std::fs::File::open(chunk_path)?;
                let mut data = vec![0u8; usize::try_from(len).unwrap_or(0)];
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(&mut data)?;
                Ok::<_, std::io::Error>(data)
            })
            .await
            .map_err(storage)?
            .map_err(storage)?;
            let request = ComputeExecUploadChunkRequest {
                job_id: worker_job_id.to_string(),
                part_id: part.part_id.clone(),
                chunk_index: index,
                sha256: hex_sha256(&data),
                data_base64: base64::engine::general_purpose::STANDARD.encode(&data),
            };
            let mut attempt = 0;
            loop {
                attempt += 1;
                match self
                    .call::<ComputeJobView>(
                        &plan.device_id,
                        ComputeExecMethod::UploadChunk,
                        json!(request),
                        RPC_TIMEOUT_MS,
                    )
                    .await
                {
                    Ok(view) => {
                        live.state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .view = Some(view);
                        self.notify();
                        break;
                    }
                    Err(error)
                        if attempt < CHUNK_ATTEMPTS
                            && matches!(
                                error.code.as_str(),
                                "snapshot_chunk_corrupt" | "remote_device_rpc_timeout"
                            ) =>
                    {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    async fn cancel_on_worker(
        &self,
        live: &LiveJob,
        plan: &DrivePlan,
        worker_job_id: &str,
    ) -> VibexResult<ComputeJobView> {
        let view: ComputeJobView = self
            .call(
                &plan.device_id,
                ComputeExecMethod::Cancel,
                json!(ComputeExecJobRequest {
                    job_id: worker_job_id.to_string(),
                    reason: Some("cancelled by the runtime".to_string()),
                    ..Default::default()
                }),
                CANCEL_TIMEOUT_MS,
            )
            .await?;
        live.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .view = Some(view.clone());
        Ok(view)
    }

    /// Polls the worker for state and output until the job settles. A worker
    /// that becomes unreachable is waited for (it keeps running the job for
    /// its grace period, then cancels and wipes it); one that forgot the job
    /// (it restarted) reports it through `list_jobs` as `lost`.
    async fn follow(&self, live: &LiveJob, plan: &DrivePlan, worker_job_id: &str) -> Settled {
        let mut cancel_sent = false;
        let mut unreachable_since: Option<i64> = None;
        let mut saved: Option<(String, Option<i64>, bool)> = None;
        loop {
            if Self::cancelled(live) && !cancel_sent {
                // Only a cancel the worker took (or a job it no longer has)
                // counts as sent; after a dropped connection it is retried.
                match self.cancel_on_worker(live, plan, worker_job_id).await {
                    Ok(_) => cancel_sent = true,
                    Err(error) if error.code == compute_codes::JOB_NOT_FOUND => cancel_sent = true,
                    Err(_) => {}
                }
            }
            let after = live
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .output
                .end;
            let read: VibexResult<ComputeExecReadResponse> = self
                .call(
                    &plan.device_id,
                    ComputeExecMethod::Read,
                    json!(ComputeExecJobRequest {
                        job_id: worker_job_id.to_string(),
                        after_offset: after,
                        max_bytes: Some(COMPUTE_JOB_READ_MAX_BYTES),
                        reason: None,
                    }),
                    RPC_TIMEOUT_MS,
                )
                .await;
            match read {
                Ok(read) => {
                    unreachable_since = None;
                    let terminal = read.job.state.is_terminal();
                    let caught_up = read.next_offset >= read.job.output_bytes;
                    let got_output = !read.output.is_empty();
                    let changed = {
                        let mut state = live
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.disconnected = false;
                        for chunk in read.output {
                            state.output.push(chunk.offset, chunk.len, chunk.text);
                        }
                        if read.next_offset > state.output.end {
                            // Output the worker no longer has.
                            state.output.end = read.next_offset;
                            state.output.start = state.output.start.max(read.truncated_before);
                        }
                        apply_view(&mut state, &read.job);
                        // The ledger is written when the job's state, exit or
                        // receipt changes, not on every poll.
                        let key = (
                            state.record.state.clone(),
                            state.record.exit_code,
                            state.record.receipt_json.is_some(),
                        );
                        (saved.as_ref() != Some(&key)).then(|| (key, state.record.clone()))
                    };
                    if let Some((key, record)) = changed {
                        self.save(record).await;
                        saved = Some(key);
                    }
                    self.notify();
                    if terminal && caught_up {
                        let _ = self
                            .call::<ComputeJobView>(
                                &plan.device_id,
                                ComputeExecMethod::Release,
                                json!(ComputeExecJobRequest {
                                    job_id: worker_job_id.to_string(),
                                    ..Default::default()
                                }),
                                RPC_TIMEOUT_MS,
                            )
                            .await;
                        return Settled {
                            state: read.job.state.as_str().to_string(),
                            error_code: read.job.error_code.clone(),
                            error_message: None,
                        };
                    }
                    if got_output && !caught_up {
                        continue;
                    }
                }
                Err(error) if error.code == compute_codes::JOB_NOT_FOUND => {
                    return self.reconcile_lost(live, plan, worker_job_id).await;
                }
                Err(error) => {
                    let now = unix_timestamp_ms();
                    let since = *unreachable_since.get_or_insert(now);
                    live.state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .disconnected = true;
                    self.notify();
                    if now - since > RECONNECT_WINDOW_MS {
                        return Settled {
                            state: job_states::LOST.to_string(),
                            error_code: Some(error.code),
                            error_message: Some(
                                "the worker stayed unreachable; it cancels and wipes the job on its own after its grace period"
                                    .to_string(),
                            ),
                        };
                    }
                }
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn reconcile_lost(
        &self,
        live: &LiveJob,
        plan: &DrivePlan,
        worker_job_id: &str,
    ) -> Settled {
        if let Ok(list) = self
            .call::<ComputeExecListJobsResponse>(
                &plan.device_id,
                ComputeExecMethod::ListJobs,
                json!({}),
                RPC_TIMEOUT_MS,
            )
            .await
            && let Some(view) = list
                .jobs
                .into_iter()
                .find(|job| job.job_id == worker_job_id)
        {
            {
                let mut state = live
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                apply_view(&mut state, &view);
            }
            return Settled {
                state: view.state.as_str().to_string(),
                error_code: view.error_code,
                error_message: None,
            };
        }
        Settled {
            state: job_states::LOST.to_string(),
            error_code: Some(compute_codes::JOB_NOT_FOUND.to_string()),
            error_message: Some("the worker no longer knows this job".to_string()),
        }
    }

    async fn request_approval(
        &self,
        live: &LiveJob,
        plan: &DrivePlan,
        packed: &PackedJob,
    ) -> Approval {
        let platform = plan
            .worker_status
            .as_ref()
            .map(|status| format!("{}/{}", status.os, status.arch))
            .unwrap_or_else(|| "unknown platform".to_string());
        let spec = &plan.spec;
        let findings = if packed.secret_findings.is_empty() {
            "none".to_string()
        } else {
            let shown = packed
                .secret_findings
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>();
            let more = packed.secret_findings.len().saturating_sub(shown.len());
            format!(
                "{} file(s) look like secrets and will be shipped: {}{}",
                packed.secret_findings.len(),
                shown.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            )
        };
        let requested_at_ms = unix_timestamp_ms();
        let request = PermissionRequest {
            id: RequestId::new(),
            session_id: plan.session_id.clone(),
            project_id: None,
            workspace_id: plan.workspace_id.clone(),
            provider_request_id: None,
            risk_category: PermissionRiskCategory::Command,
            title: format!("Run a command on compute worker {}?", plan.worker_name),
            details: vec![
                PermissionActionDetail {
                    label: "Worker".to_string(),
                    value: format!("{} ({platform}, device {})", plan.worker_name, plan.device_id.as_str()),
                },
                PermissionActionDetail {
                    label: "Command".to_string(),
                    value: vibex_bot::redaction::redact_secrets(&spec.display_command(500)).sanitized,
                },
                PermissionActionDetail {
                    label: "Directory".to_string(),
                    value: if spec.cwd.is_empty() { ".".to_string() } else { spec.cwd.clone() },
                },
                PermissionActionDetail {
                    label: "Environment".to_string(),
                    value: if spec.env.is_empty() {
                        "none".to_string()
                    } else {
                        spec.env.keys().cloned().collect::<Vec<_>>().join(", ")
                    },
                },
                PermissionActionDetail {
                    label: "Files shipped".to_string(),
                    value: format!(
                        "{} files, {} bytes from {}{} (tracked and untracked; no .git, no ignored files): {}{}",
                        packed.file_count,
                        packed.total_bytes,
                        packed.root_path.display(),
                        if packed.root_prefix.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " — the whole checkout, although the session works in {}",
                                packed.root_prefix
                            )
                        },
                        packed.sample_paths.join(", "),
                        if packed.file_count > packed.sample_paths.len() {
                            format!(" and {} more", packed.file_count - packed.sample_paths.len())
                        } else {
                            String::new()
                        }
                    ),
                },
                PermissionActionDetail {
                    label: "Secret findings".to_string(),
                    value: findings,
                },
                PermissionActionDetail {
                    label: "Limits".to_string(),
                    value: format!(
                        "{} s wall time, {} bytes of output, {} bytes of disk",
                        spec.timeout_ms / 1000,
                        spec.max_output_bytes,
                        spec.max_disk_bytes
                    ),
                },
                PermissionActionDetail {
                    label: "Afterwards".to_string(),
                    value: "The worker kills the process tree, deletes the job directory and returns a wipe receipt".to_string(),
                },
            ],
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::AlwaysAllowForSession,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms,
            expires_at_ms: Some(requested_at_ms + APPROVAL_TTL_MS),
        };
        if self
            .manager
            .record_permission_request(request.clone())
            .await
            .is_err()
        {
            return Approval::Denied;
        }
        let deadline = requested_at_ms + APPROVAL_TTL_MS;
        loop {
            tokio::time::sleep(APPROVAL_POLL).await;
            if Self::cancelled(live) {
                // The card must not outlive the job it asks about. If it was
                // answered meanwhile the answer stands, and the cancel wins.
                let _ = self
                    .manager
                    .withdraw_permission_request(&request.id, &plan.session_id, "cancelled")
                    .await;
                return Approval::Cancelled;
            }
            let db_path = self.db_path.clone();
            let id = request.id.clone();
            let resolved = tokio::task::spawn_blocking(move || {
                let conn = vibex_db::open_database(&db_path).ok()?;
                let request = PermissionRepository::get_request(&conn, &id).ok()??;
                let always = conn
                    .query_row(
                        "SELECT resolution_json FROM permission_requests WHERE request_id = ?1",
                        [id.as_str()],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .ok()
                    .flatten()
                    .and_then(|raw| {
                        serde_json::from_str::<vibex_core::PermissionResolution>(&raw).ok()
                    })
                    .is_some_and(|resolution| {
                        resolution.response == PermissionResponseKind::AlwaysAllowForSession
                    });
                Some((request.status, always))
            })
            .await
            .ok()
            .flatten();
            match resolved {
                Some((PermissionRequestStatus::Approved, true)) => return Approval::ForSession,
                Some((PermissionRequestStatus::Approved, false)) => return Approval::Once,
                Some((PermissionRequestStatus::Denied | PermissionRequestStatus::Expired, _)) => {
                    return Approval::Denied;
                }
                _ => {}
            }
            if unix_timestamp_ms() >= deadline {
                let _ = self
                    .manager
                    .withdraw_permission_request(&request.id, &plan.session_id, "expired")
                    .await;
                return Approval::Denied;
            }
        }
    }
}

enum Approval {
    Once,
    ForSession,
    Denied,
    Cancelled,
}

fn job_ref(job_id: &str) -> VibexUseRef {
    VibexUseRef::new(VibexUseResourceKind::Job, job_id)
}

/// Mirrors the worker's view of the job. A finished state is left for the
/// driver to settle, after it has written the ledger and the audit row.
fn apply_view(state: &mut LiveState, view: &ComputeJobView) {
    if !view.state.is_terminal() {
        state.record.state = view.state.as_str().to_string();
    }
    state.record.exit_code = view.exit_code.map(i64::from);
    if view.error_code.is_some() {
        state.record.error_code = view.error_code.clone();
    }
    if let Some(receipt) = view.receipt.as_ref() {
        state.record.receipt_json = serde_json::to_string(receipt).ok();
    }
    state.record.updated_at_ms = unix_timestamp_ms();
    state.view = Some(view.clone());
}

fn summary_of(
    record: &ComputeJobLedgerRecord,
    worker_name: &str,
    view: Option<&ComputeJobView>,
    disconnected: bool,
) -> ComputeJobSummary {
    let receipt = view.and_then(|view| view.receipt.clone()).or_else(|| {
        record
            .receipt_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
    });
    ComputeJobSummary {
        job_id: record.job_id.clone(),
        session_id: record.session_id.clone(),
        device_id: record.device_id.clone(),
        worker_name: worker_name.to_string(),
        command: record.command_summary.clone(),
        state: record.state.clone(),
        exit_code: record.exit_code,
        error_code: record.error_code.clone(),
        created_at_ms: record.created_at_ms,
        finished_at_ms: record.finished_at_ms,
        output_bytes: view.map_or(0, |view| view.output_bytes),
        receipt,
        disconnected,
    }
}

/// Packs exactly the checkout holding `workspace_root` (tracked and untracked
/// files, `gitMode: none`, worker limits) into `<staging>/snapshot`.
fn pack_job_snapshot(workspace_root: &Path, staging: &Path) -> VibexResult<PackedJob> {
    let dir = staging.join("snapshot");
    std::fs::create_dir_all(staging).map_err(storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(staging, std::fs::Permissions::from_mode(0o700));
    }
    let mut options = vibex_workspace_snapshot::PackOptions::new(staging.join("git-staging"));
    options.selection = SnapshotSelection {
        include_untracked: true,
        git_mode: SnapshotGitMode::None,
        ..SnapshotSelection::default()
    };
    options.limits = SnapshotLimits::worker();
    options.single_root = true;
    let packed = vibex_workspace_snapshot::pack_workspace_snapshot(workspace_root, &dir, &options)?;
    let manifest = &packed.manifest;
    let root_path = manifest
        .source
        .roots
        .first()
        .map(|root| PathBuf::from(&root.path))
        .unwrap_or_else(|| workspace_root.to_path_buf());
    let root_prefix = match (workspace_root.canonicalize(), root_path.canonicalize()) {
        (Ok(session), Ok(root)) => session
            .strip_prefix(&root)
            .map(|rest| {
                rest.components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default(),
        _ => String::new(),
    };
    let manifest_path = dir.join(vibex_workspace_snapshot::MANIFEST_FILE_NAME);
    let mut parts = vec![(
        file_part(COMPUTE_JOB_MANIFEST_PART_ID, &manifest_path)?,
        manifest_path,
    )];
    for part in &manifest.parts {
        let path = dir
            .join(vibex_workspace_snapshot::PARTS_DIR_NAME)
            .join(&part.part_id);
        parts.push((file_part(&part.part_id, &path)?, path));
    }
    let mut sample_paths = manifest
        .files
        .iter()
        .flat_map(|root| root.entries.iter())
        .map(|entry| entry.rel_path.clone())
        .collect::<Vec<_>>();
    sample_paths.sort();
    sample_paths.truncate(8);
    let entries = manifest.files.iter().flat_map(|root| root.entries.iter());
    let (file_count, total_bytes) = entries.fold((0usize, 0u64), |(count, bytes), entry| {
        (count + 1, bytes.saturating_add(entry.size))
    });
    Ok(PackedJob {
        parts,
        sample_paths,
        root_path,
        file_count,
        total_bytes,
        secret_findings: manifest
            .secret_findings
            .iter()
            .map(|finding| finding.rel_path.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        root_prefix,
    })
}

/// Describes one part for `submit`, hashing it in 1 MiB reads so a 64 MiB
/// blob pack is never held in memory whole.
fn file_part(part_id: &str, path: &Path) -> VibexResult<ComputeSnapshotPart> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).map_err(storage)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer).map_err(storage)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    let sha256 = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(ComputeSnapshotPart {
        part_id: part_id.to_string(),
        size,
        sha256,
        chunk_count: size.div_ceil(COMPUTE_JOB_CHUNK_BYTES).max(1),
    })
}

#[cfg(test)]
#[path = "compute_tests.rs"]
mod tests;
