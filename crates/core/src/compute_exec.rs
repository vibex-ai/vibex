//! Wire DTOs for the compute worker's reverse device RPCs (`device.exec.*`).
//!
//! A compute worker pairs with a runtime as an exec-only device and answers
//! these methods over `RemoteGateway::call_device_rpc`. `device.exec.status`
//! came first (issue #45, Phase 1); the job methods (`submit`, `upload_chunk`,
//! `read`, `cancel`, `list_jobs`, `release`) are served by a worker that
//! advertises `compute_exec.jobs.v1`.
//!
//! Every struct here tolerates unknown fields and every vocabulary is either a
//! plain string or an enum with an `Unknown` fallback, so a worker and a
//! runtime one release apart still read each other.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{VibexError, VibexResult};

/// Parameters of `device.exec.status`. Empty today; a newer runtime may add
/// fields and an older worker ignores them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecStatusRequest {}

/// What a compute worker reports about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecStatusResponse {
    /// The `vibex-server` version running the worker.
    pub worker_version: String,
    /// The compute protocol the worker speaks, e.g. `compute_exec.v1`.
    pub protocol: String,
    /// `std::env::consts::OS` of the worker host (`linux`, `macos`, `windows`).
    pub os: String,
    /// `std::env::consts::ARCH` of the worker host (`x86_64`, `aarch64`).
    pub arch: String,
    /// Shells the worker can run a `command` string with, in preference order
    /// (`sh`, `bash`, `zsh` on POSIX; `pwsh`, `cmd` on Windows). Clients that
    /// find none they can use fall back to `argv`.
    #[serde(default)]
    pub shells: Vec<String>,
    #[serde(default)]
    pub capacity: ComputeWorkerCapacity,
    #[serde(default)]
    pub queue: ComputeWorkerQueue,
    /// Why `capacity.acceptingJobs` is false, when it is: for example
    /// `compute_platform_unsupported` on a native Windows worker or
    /// `compute_worker_unhealthy` after a wipe could not be verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs_unavailable_reason: Option<String>,
    /// The ceilings this worker enforces on every job. Absent from a worker
    /// that runs no jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<ComputeWorkerLimits>,
    /// Environment variable names a job may set. Every other name is refused
    /// with `compute_env_denied`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_allowlist: Vec<String>,
}

/// The per-job ceilings a worker enforces. A request above a ceiling is
/// refused, never silently lowered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerLimits {
    pub max_timeout_ms: u64,
    pub max_output_bytes: u64,
    /// Bytes the job directory (shipped files plus whatever the command
    /// writes) may hold.
    pub max_disk_bytes: u64,
    /// Bytes of snapshot parts a job may ship.
    pub max_upload_bytes: u64,
}

/// How much work the worker takes. A placeholder until the job engine lands:
/// a Phase 1 worker accepts no jobs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerCapacity {
    /// Logical CPUs on the worker host, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    /// Jobs the worker runs at once.
    #[serde(default)]
    pub max_concurrent_jobs: u32,
    /// Whether `device.exec.submit` would currently be admitted.
    #[serde(default)]
    pub accepting_jobs: bool,
}

/// Queue depth as seen by the calling runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerQueue {
    #[serde(default)]
    pub running: u32,
    #[serde(default)]
    pub queued: u32,
    /// Jobs among `running + queued` that belong to the caller.
    #[serde(default)]
    pub mine: u32,
}

// ---------------------------------------------------------------------------
// Jobs (`compute_exec.jobs.v1`)
// ---------------------------------------------------------------------------

/// `device.exec.submit`: declare a job and the snapshot parts it ships.
pub const REMOTE_DEVICE_RPC_EXEC_SUBMIT: &str = "device.exec.submit";
/// `device.exec.upload_chunk`: one chunk of one declared part.
pub const REMOTE_DEVICE_RPC_EXEC_UPLOAD_CHUNK: &str = "device.exec.upload_chunk";
/// `device.exec.read`: job state plus output after an offset.
pub const REMOTE_DEVICE_RPC_EXEC_READ: &str = "device.exec.read";
/// `device.exec.cancel`: kill the process tree, wipe, return the receipt.
pub const REMOTE_DEVICE_RPC_EXEC_CANCEL: &str = "device.exec.cancel";
/// `device.exec.list_jobs`: the caller's own jobs, never another runtime's.
pub const REMOTE_DEVICE_RPC_EXEC_LIST_JOBS: &str = "device.exec.list_jobs";
/// `device.exec.release`: forget a finished job's retained output.
pub const REMOTE_DEVICE_RPC_EXEC_RELEASE: &str = "device.exec.release";

/// Raw bytes per uploaded chunk (the snapshot chunk size), so a JSON chunk
/// stays far below the 2 MiB Relay frame after base64 and E2EE.
pub const COMPUTE_JOB_CHUNK_BYTES: u64 = crate::workspace_snapshot::WORKSPACE_SNAPSHOT_CHUNK_BYTES;
/// Most snapshot parts one job may declare (manifest included).
pub const COMPUTE_JOB_MAX_PARTS: usize = 64;
/// Part id of the snapshot manifest, which travels as its own part.
pub const COMPUTE_JOB_MANIFEST_PART_ID: &str = "manifest";
/// Longest a job may run, whatever a worker allows.
pub const COMPUTE_JOB_MAX_TIMEOUT_MS: u64 = 4 * 60 * 60 * 1000;
pub const COMPUTE_JOB_MIN_TIMEOUT_MS: u64 = 1_000;
pub const COMPUTE_JOB_DEFAULT_TIMEOUT_MS: u64 = 30 * 60 * 1000;
pub const COMPUTE_JOB_DEFAULT_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
pub const COMPUTE_JOB_MAX_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;
pub const COMPUTE_JOB_DEFAULT_DISK_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Most output bytes one `device.exec.read` returns.
pub const COMPUTE_JOB_READ_MAX_BYTES: u32 = 256 * 1024;
pub const COMPUTE_JOB_MAX_ENV: usize = 64;
pub const COMPUTE_JOB_MAX_ENV_VALUE_BYTES: usize = 32 * 1024;
pub const COMPUTE_JOB_MAX_COMMAND_BYTES: usize = 64 * 1024;
pub const COMPUTE_JOB_MAX_ARGV: usize = 1_024;
pub const COMPUTE_JOB_MAX_IDEMPOTENCY_KEY_CHARS: usize = 160;

/// Error codes shared by the worker, the runtime and the agent tools.
pub mod compute_codes {
    pub const JOB_NOT_FOUND: &str = "compute_job_not_found";
    pub const JOB_SPEC_INVALID: &str = "compute_job_spec_invalid";
    pub const PATH_INVALID: &str = "compute_path_invalid";
    pub const ENV_DENIED: &str = "compute_env_denied";
    pub const QUEUE_FULL: &str = "compute_queue_full";
    pub const CLIENT_QUOTA_EXCEEDED: &str = "compute_client_quota_exceeded";
    pub const LIMIT_EXCEEDED: &str = "compute_limit_exceeded";
    pub const WORKER_UNHEALTHY: &str = "compute_worker_unhealthy";
    pub const WORKER_SHUTTING_DOWN: &str = "compute_worker_shutting_down";
    pub const PLATFORM_UNSUPPORTED: &str = "compute_platform_unsupported";
    pub const UPLOAD_INVALID: &str = "compute_upload_invalid";
    pub const CHUNK_CORRUPT: &str = "snapshot_chunk_corrupt";
    pub const JOB_STATE_CONFLICT: &str = "compute_job_state_conflict";
    pub const IDEMPOTENCY_CONFLICT: &str = "idempotency_payload_conflict";
    pub const DISK_QUOTA_EXCEEDED: &str = "compute_disk_quota_exceeded";
    pub const UPLOAD_STALLED: &str = "compute_upload_stalled";
    pub const MATERIALIZE_FAILED: &str = "compute_materialize_failed";
    pub const SPAWN_FAILED: &str = "compute_spawn_failed";
    pub const WIPE_UNVERIFIED: &str = "compute_wipe_unverified";
    pub const METHOD_UNSUPPORTED: &str = "compute_exec_method_unsupported";
}

/// The `device.exec.*` methods, classified once so the worker, the runtime's
/// audit and the gateway's routing agree on which ones change state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComputeExecMethod {
    Status,
    Submit,
    UploadChunk,
    Read,
    Cancel,
    ListJobs,
    Release,
}

impl ComputeExecMethod {
    pub const ALL: [Self; 7] = [
        Self::Status,
        Self::Submit,
        Self::UploadChunk,
        Self::Read,
        Self::Cancel,
        Self::ListJobs,
        Self::Release,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Status => crate::REMOTE_DEVICE_RPC_EXEC_STATUS,
            Self::Submit => REMOTE_DEVICE_RPC_EXEC_SUBMIT,
            Self::UploadChunk => REMOTE_DEVICE_RPC_EXEC_UPLOAD_CHUNK,
            Self::Read => REMOTE_DEVICE_RPC_EXEC_READ,
            Self::Cancel => REMOTE_DEVICE_RPC_EXEC_CANCEL,
            Self::ListJobs => REMOTE_DEVICE_RPC_EXEC_LIST_JOBS,
            Self::Release => REMOTE_DEVICE_RPC_EXEC_RELEASE,
        }
    }

    pub fn parse(method: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.name() == method)
    }

    /// Whether the method only reads. Exhaustive on purpose: a new method
    /// must be classified before it compiles.
    pub const fn is_read_only(self) -> bool {
        match self {
            Self::Status | Self::Read | Self::ListJobs => true,
            Self::Submit | Self::UploadChunk | Self::Cancel | Self::Release => false,
        }
    }

    /// Whether the runtime writes a per-call audit row for it. Uploads are
    /// covered by the submit row, which states how much the job ships.
    pub const fn is_audited(self) -> bool {
        match self {
            Self::Submit | Self::Cancel => true,
            Self::Status | Self::Read | Self::ListJobs | Self::UploadChunk | Self::Release => false,
        }
    }

    /// Whether only a worker advertising `compute_exec.jobs.v1` serves it.
    pub const fn needs_jobs_capability(self) -> bool {
        !matches!(self, Self::Status)
    }
}

/// What a job runs. Exactly one of `command` (run by `shell -c`) and `argv`
/// (no shell) is set. `Debug` never prints the command, the arguments or any
/// environment value: they may carry secrets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeJobSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// `sh` (default), `bash` or `zsh`; only used with `command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Relative to the shipped workspace root; empty means the root.
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub timeout_ms: u64,
    pub max_output_bytes: u64,
    pub max_disk_bytes: u64,
}

impl fmt::Debug for ComputeJobSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComputeJobSpec")
            .field("command", &self.command.as_ref().map(|_| "<redacted>"))
            .field("argv_len", &self.argv.len())
            .field("shell", &self.shell)
            .field("cwd", &self.cwd)
            .field("env_keys", &self.env.keys().collect::<Vec<_>>())
            .field("timeout_ms", &self.timeout_ms)
            .field("max_output_bytes", &self.max_output_bytes)
            .field("max_disk_bytes", &self.max_disk_bytes)
            .finish()
    }
}

fn spec_invalid(message: impl Into<String>) -> VibexError {
    VibexError::validation(compute_codes::JOB_SPEC_INVALID, message)
}

/// Whether `name` is a portable environment variable name.
pub fn compute_env_name_is_valid(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(first) if first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && name.len() <= 128
}

/// Environment names no job may set, whatever a worker's allowlist says: they
/// would redirect the loader, point the job outside its private directories,
/// or make a shell or interpreter run code the approved command never
/// named (startup files and preload hooks).
pub fn compute_env_name_is_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "PATH"
            | "HOME"
            | "TMPDIR"
            | "TMP"
            | "TEMP"
            | "SHELL"
            | "IFS"
            // Shell startup hooks.
            | "BASH_ENV"
            | "ENV"
            | "ZDOTDIR"
            | "PROMPT_COMMAND"
            | "SHELLOPTS"
            | "BASHOPTS"
            | "PS4"
            // Interpreter preload and startup hooks.
            | "NODE_OPTIONS"
            | "PYTHONSTARTUP"
            | "PYTHONPATH"
            | "PYTHONHOME"
            | "PYTHONINSPECT"
            | "PERL5OPT"
            | "PERL5LIB"
            | "PERLLIB"
            | "RUBYOPT"
            | "RUBYLIB"
            | "JAVA_TOOL_OPTIONS"
            | "_JAVA_OPTIONS"
            | "JDK_JAVA_OPTIONS"
            | "GIT_SSH_COMMAND"
            | "GIT_EXEC_PATH"
            | "GIT_CONFIG_GLOBAL"
            | "GIT_CONFIG_SYSTEM"
    ) || upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.starts_with("BASH_FUNC_")
        || upper.starts_with("VIBEX_")
}

/// Checks a `/`-separated path relative to the job root: no absolute path, no
/// `..` or `.` segment, no empty segment, no NUL or backslash.
pub fn compute_relative_path_is_valid(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    !path.starts_with('/')
        && !path.contains('\0')
        && !path.contains('\\')
        && path.len() <= 4_096
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

impl ComputeJobSpec {
    /// Shape checks both sides run before anything is shipped or spawned.
    /// Worker ceilings (`ComputeWorkerLimits`) and the env allowlist are
    /// checked separately by the worker.
    pub fn validate(&self) -> VibexResult<()> {
        match (&self.command, self.argv.is_empty()) {
            (Some(command), true) => {
                if command.trim().is_empty() || command.len() > COMPUTE_JOB_MAX_COMMAND_BYTES {
                    return Err(spec_invalid("command must be 1..=65536 bytes"));
                }
                if command.contains('\0') {
                    return Err(spec_invalid("command must not contain NUL"));
                }
            }
            (None, false) => {
                if self.argv.len() > COMPUTE_JOB_MAX_ARGV
                    || self.argv[0].is_empty()
                    || self.argv.iter().map(String::len).sum::<usize>()
                        > COMPUTE_JOB_MAX_COMMAND_BYTES
                    || self.argv.iter().any(|arg| arg.contains('\0'))
                {
                    return Err(spec_invalid("argv is empty, too long, or contains NUL"));
                }
            }
            _ => return Err(spec_invalid("set exactly one of command and argv")),
        }
        if let Some(shell) = self.shell.as_deref()
            && (self.command.is_none() || !matches!(shell, "sh" | "bash" | "zsh"))
        {
            return Err(spec_invalid(
                "shell must be sh, bash or zsh and needs command",
            ));
        }
        if !compute_relative_path_is_valid(&self.cwd) {
            return Err(VibexError::validation(
                compute_codes::PATH_INVALID,
                "cwd must be a relative path inside the workspace",
            ));
        }
        if self.env.len() > COMPUTE_JOB_MAX_ENV {
            return Err(spec_invalid("at most 64 environment variables"));
        }
        for (name, value) in &self.env {
            if !compute_env_name_is_valid(name)
                || compute_env_name_is_reserved(name)
                || value.len() > COMPUTE_JOB_MAX_ENV_VALUE_BYTES
                || value.contains('\0')
            {
                return Err(VibexError::validation(
                    compute_codes::ENV_DENIED,
                    "an environment variable name is invalid or reserved",
                )
                .with_diagnostic("key", name.clone()));
            }
        }
        if !(COMPUTE_JOB_MIN_TIMEOUT_MS..=COMPUTE_JOB_MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(spec_invalid("timeoutMs must be 1000..=14400000"));
        }
        if self.max_output_bytes == 0 || self.max_output_bytes > COMPUTE_JOB_MAX_OUTPUT_BYTES {
            return Err(spec_invalid("maxOutputBytes must be 1..=67108864"));
        }
        if self.max_disk_bytes == 0 {
            return Err(spec_invalid("maxDiskBytes must be positive"));
        }
        Ok(())
    }

    /// SHA-256 of the canonical JSON form; the idempotency fingerprint.
    pub fn fingerprint(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        let bytes = crate::canonical_json_vec(&value).unwrap_or_default();
        hex_sha256(&bytes)
    }

    /// A short, single-line description for audit rows and status views:
    /// at most `max_chars` characters, never an environment value.
    pub fn display_command(&self, max_chars: usize) -> String {
        let full = match &self.command {
            Some(command) => command.clone(),
            None => self.argv.join(" "),
        };
        let flat = full
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect::<String>();
        if flat.chars().count() <= max_chars {
            flat
        } else {
            let mut cut = flat
                .chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>();
            cut.push('…');
            cut
        }
    }
}

/// Lower-case hex SHA-256 of `bytes`.
pub fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// One snapshot part a job ships: the manifest (`partId = "manifest"`) or a
/// part the manifest names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeSnapshotPart {
    pub part_id: String,
    pub size: u64,
    pub sha256: String,
    pub chunk_count: u64,
}

impl ComputeSnapshotPart {
    /// Whether `part_id` is a safe file name and the chunking matches the size.
    pub fn is_well_formed(&self) -> bool {
        let id_ok = !self.part_id.is_empty()
            && self.part_id.len() <= 64
            && self
                .part_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        id_ok
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            && self.chunk_count == self.size.div_ceil(COMPUTE_JOB_CHUNK_BYTES).max(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecSubmitRequest {
    /// Scoped to the calling runtime; a retry with the same key and the same
    /// job resolves to the same job.
    pub idempotency_key: String,
    pub job: ComputeJobSpec,
    /// The manifest part first, then every part it names.
    pub parts: Vec<ComputeSnapshotPart>,
}

/// One chunk of a declared part. `Debug` never prints the bytes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecUploadChunkRequest {
    pub job_id: String,
    pub part_id: String,
    pub chunk_index: u64,
    /// SHA-256 of this chunk's raw bytes.
    pub sha256: String,
    pub data_base64: String,
}

impl fmt::Debug for ComputeExecUploadChunkRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComputeExecUploadChunkRequest")
            .field("job_id", &self.job_id)
            .field("part_id", &self.part_id)
            .field("chunk_index", &self.chunk_index)
            .field("sha256", &self.sha256)
            .field("data_base64_len", &self.data_base64.len())
            .finish()
    }
}

/// Parameters of `read` (with `afterOffset`/`maxBytes`), `cancel`
/// (with `reason`) and `release`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecJobRequest {
    pub job_id: String,
    #[serde(default)]
    pub after_offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeJobState {
    /// Declared; snapshot parts are still arriving.
    Receiving,
    Queued,
    /// Parts verified; the workspace is being materialised.
    Preparing,
    Running,
    /// The process tree is gone and the job directory is being deleted.
    Wiping,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
    /// The worker restarted while the job existed; it is never re-run.
    Lost,
    #[serde(other)]
    Unknown,
}

impl ComputeJobState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Receiving => "receiving",
            Self::Queued => "queued",
            Self::Preparing => "preparing",
            Self::Running => "running",
            Self::Wiping => "wiping",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Lost => "lost",
            Self::Unknown => "unknown",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::TimedOut | Self::Lost
        )
    }
}

/// Why a job directory was wiped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeWipeReason {
    /// The command exited (successfully or not) or could not start.
    Completed,
    Cancelled,
    TimedOut,
    /// The job broke a limit (disk quota) or its upload stalled.
    LimitExceeded,
    /// The runtime stayed disconnected past the worker's grace period.
    Disconnected,
    /// The runtime revoked or deleted the worker.
    Revoked,
    /// The worker was shutting down.
    Shutdown,
    /// Found on worker start after a crash.
    CrashRecovery,
    #[serde(other)]
    Unknown,
}

/// Proof of what a worker deleted for one job. The worker keeps it in its
/// receipt ledger and returns it to the runtime that owned the job, which
/// audits it. Counts cover the whole job directory: shipped files, files the
/// command wrote, and the private `HOME`/`TMPDIR`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWipeReceipt {
    pub job_id: String,
    pub reason: ComputeWipeReason,
    pub removed_files: u64,
    pub removed_dirs: u64,
    pub removed_symlinks: u64,
    /// Sum of the sizes of the regular files removed.
    pub removed_bytes: u64,
    /// SHA-256 of the snapshot manifest the job shipped, tying the receipt to
    /// exactly what was sent. Absent when the manifest never arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_sha256: Option<String>,
    /// Snapshot bytes the worker received for the job.
    #[serde(default)]
    pub received_bytes: u64,
    /// The job directory was confirmed absent after the delete.
    pub verified_absent: bool,
    pub wiped_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

/// A job as the worker reports it to the runtime that owns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeJobView {
    pub job_id: String,
    pub state: ComputeJobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_position: Option<u32>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// Total output bytes the job produced (both streams).
    #[serde(default)]
    pub output_bytes: u64,
    #[serde(default)]
    pub received_bytes: u64,
    #[serde(default)]
    pub expected_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ComputeWipeReceipt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeOutputStream {
    Stdout,
    Stderr,
    #[serde(other)]
    Unknown,
}

/// A run of output from one stream. `offset` counts bytes across both streams
/// in arrival order; `text` is UTF-8 (invalid sequences replaced).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeOutputChunk {
    pub stream: ComputeOutputStream,
    pub offset: u64,
    pub len: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecReadResponse {
    pub job: ComputeJobView,
    #[serde(default)]
    pub output: Vec<ComputeOutputChunk>,
    pub next_offset: u64,
    /// Output before this offset was dropped by the job's output limit (the
    /// worker keeps the most recent `maxOutputBytes`).
    #[serde(default)]
    pub truncated_before: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecListJobsResponse {
    #[serde(default)]
    pub jobs: Vec<ComputeJobView>,
}

/// One paired compute worker, shared between local runtimes and remote clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// One compute job, shared between local runtimes and remote clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        matches!(
            self.state.as_str(),
            "succeeded" | "failed" | "cancelled" | "timed_out" | "lost" | "denied" | "error"
        )
    }
}

/// Worker pairing code minted by a runtime along with its published HTTPS origin
/// (when Tailscale Serve or Direct is online) so remote clients can render the
/// one-line `vibex-server worker pair` command without a separate local probe.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerPairingCodeResponse {
    pub pairing: crate::RemoteCreatePairingCodeResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_command_origin: Option<String>,
}

impl fmt::Debug for ComputeWorkerPairingCodeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComputeWorkerPairingCodeResponse")
            .field("pairing", &self.pairing)
            .field("pair_command_origin", &self.pair_command_origin)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_response_has_a_stable_camel_case_shape() {
        let status = ComputeExecStatusResponse {
            worker_version: "0.1.14".to_string(),
            protocol: crate::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            shells: vec!["sh".to_string(), "bash".to_string()],
            capacity: ComputeWorkerCapacity {
                cpus: Some(16),
                max_concurrent_jobs: 2,
                accepting_jobs: false,
            },
            queue: ComputeWorkerQueue::default(),
            jobs_unavailable_reason: None,
            limits: None,
            env_allowlist: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "workerVersion": "0.1.14",
                "protocol": "compute_exec.v1",
                "os": "linux",
                "arch": "x86_64",
                "shells": ["sh", "bash"],
                "capacity": { "cpus": 16, "maxConcurrentJobs": 2, "acceptingJobs": false },
                "queue": { "running": 0, "queued": 0, "mine": 0 }
            })
        );
        let decoded: ComputeExecStatusResponse =
            serde_json::from_value(serde_json::to_value(&status).unwrap()).unwrap();
        assert_eq!(decoded, status);
    }

    #[test]
    fn status_dtos_tolerate_fields_from_a_newer_peer_and_missing_optional_ones() {
        let decoded: ComputeExecStatusResponse = serde_json::from_value(serde_json::json!({
            "workerVersion": "9.0.0",
            "protocol": "compute_exec.v1",
            "os": "freebsd",
            "arch": "riscv64",
            "toolchains": ["cargo"],
            "isolationModes": ["tempdir", "container"]
        }))
        .unwrap();
        assert_eq!(decoded.os, "freebsd");
        assert!(decoded.shells.is_empty());
        assert_eq!(decoded.capacity, ComputeWorkerCapacity::default());
        assert_eq!(decoded.queue, ComputeWorkerQueue::default());

        let request: ComputeExecStatusRequest =
            serde_json::from_value(serde_json::json!({ "verbose": true })).unwrap();
        assert_eq!(request, ComputeExecStatusRequest::default());
    }

    fn spec() -> ComputeJobSpec {
        ComputeJobSpec {
            command: Some("cargo test --workspace".to_string()),
            argv: Vec::new(),
            shell: None,
            cwd: "crates/core".to_string(),
            env: BTreeMap::from([("RUST_LOG".to_string(), "secret-value".to_string())]),
            timeout_ms: 60_000,
            max_output_bytes: 1024,
            max_disk_bytes: 1 << 30,
        }
    }

    #[test]
    fn job_dtos_have_a_stable_shape_and_tolerate_newer_peers() {
        let view = ComputeJobView {
            job_id: "job-1".to_string(),
            state: ComputeJobState::TimedOut,
            queue_position: None,
            created_at_ms: 1,
            started_at_ms: Some(2),
            finished_at_ms: Some(3),
            exit_code: None,
            signal: Some(15),
            error_code: None,
            output_bytes: 10,
            received_bytes: 20,
            expected_bytes: 20,
            receipt: Some(ComputeWipeReceipt {
                job_id: "job-1".to_string(),
                reason: ComputeWipeReason::TimedOut,
                removed_files: 4,
                removed_dirs: 5,
                removed_symlinks: 1,
                removed_bytes: 300,
                manifest_sha256: Some("ab".repeat(32)),
                received_bytes: 20,
                verified_absent: true,
                wiped_at_ms: 3,
                error_code: None,
            }),
        };
        let value = serde_json::to_value(&view).unwrap();
        assert_eq!(value["state"], "timed_out");
        assert_eq!(value["receipt"]["reason"], "timed_out");
        assert_eq!(value["receipt"]["verifiedAbsent"], true);
        assert_eq!(value["receipt"]["removedBytes"], 300);
        assert_eq!(
            serde_json::from_value::<ComputeJobView>(value).unwrap(),
            view
        );

        // A state or wipe reason from a newer worker decodes as Unknown.
        let newer: ComputeJobView = serde_json::from_value(serde_json::json!({
            "jobId": "job-2",
            "state": "migrating",
            "createdAtMs": 1,
            "leaseId": "lease-1",
            "receipt": {
                "jobId": "job-2", "reason": "lease_expired", "removedFiles": 0,
                "removedDirs": 0, "removedSymlinks": 0, "removedBytes": 0,
                "verifiedAbsent": true, "wipedAtMs": 1
            }
        }))
        .unwrap();
        assert_eq!(newer.state, ComputeJobState::Unknown);
        assert!(!newer.state.is_terminal());
        assert_eq!(newer.receipt.unwrap().reason, ComputeWipeReason::Unknown);

        // A Phase 1 status (no limits, no reason) still decodes.
        let old: ComputeExecStatusResponse = serde_json::from_value(serde_json::json!({
            "workerVersion": "0.1.15", "protocol": "compute_exec.v1", "os": "linux", "arch": "x86_64"
        }))
        .unwrap();
        assert!(old.limits.is_none() && old.env_allowlist.is_empty());
    }

    #[test]
    fn method_classification_is_explicit() {
        let read_only = ComputeExecMethod::ALL
            .into_iter()
            .filter(|method| method.is_read_only())
            .map(ComputeExecMethod::name)
            .collect::<Vec<_>>();
        assert_eq!(
            read_only,
            vec![
                "device.exec.status",
                "device.exec.read",
                "device.exec.list_jobs"
            ]
        );
        for method in ComputeExecMethod::ALL {
            assert_eq!(ComputeExecMethod::parse(method.name()), Some(method));
            // Everything audited changes state.
            assert!(!(method.is_audited() && method.is_read_only()));
        }
        assert!(ComputeExecMethod::Submit.is_audited());
        assert!(ComputeExecMethod::Cancel.is_audited());
        assert_eq!(ComputeExecMethod::parse("device.exec.lease_open"), None);
    }

    #[test]
    fn spec_validation_refuses_unsafe_shapes_and_debug_never_prints_secrets() {
        assert!(spec().validate().is_ok());
        for name in [
            "ENV",
            "BASH_ENV",
            "ZDOTDIR",
            "NODE_OPTIONS",
            "PYTHONSTARTUP",
            "PERL5OPT",
            "RUBYOPT",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "BASH_FUNC_x%%",
            "JAVA_TOOL_OPTIONS",
        ] {
            assert!(compute_env_name_is_reserved(name), "{name}");
        }
        assert!(!compute_env_name_is_reserved("RUST_LOG"));
        let debug = format!("{:?}", spec());
        assert!(!debug.contains("cargo test") && !debug.contains("secret-value"));
        assert!(debug.contains("RUST_LOG"));

        type Mutation = Box<dyn Fn(&mut ComputeJobSpec)>;
        let cases: Vec<(Mutation, &str)> = vec![
            (
                Box::new(|spec| spec.argv = vec!["ls".to_string()]),
                compute_codes::JOB_SPEC_INVALID,
            ),
            (
                Box::new(|spec| spec.command = None),
                compute_codes::JOB_SPEC_INVALID,
            ),
            (
                Box::new(|spec| spec.shell = Some("fish".to_string())),
                compute_codes::JOB_SPEC_INVALID,
            ),
            (
                Box::new(|spec| spec.cwd = "../outside".to_string()),
                compute_codes::PATH_INVALID,
            ),
            (
                Box::new(|spec| spec.cwd = "/etc".to_string()),
                compute_codes::PATH_INVALID,
            ),
            (
                Box::new(|spec| spec.cwd = "a//b".to_string()),
                compute_codes::PATH_INVALID,
            ),
            (
                Box::new(|spec| {
                    spec.env.insert("LD_PRELOAD".to_string(), "x".to_string());
                }),
                compute_codes::ENV_DENIED,
            ),
            (
                Box::new(|spec| {
                    spec.env.insert("HOME".to_string(), "/root".to_string());
                }),
                compute_codes::ENV_DENIED,
            ),
            (
                Box::new(|spec| {
                    spec.env.insert("1BAD".to_string(), "x".to_string());
                }),
                compute_codes::ENV_DENIED,
            ),
            (
                Box::new(|spec| spec.timeout_ms = 10),
                compute_codes::JOB_SPEC_INVALID,
            ),
            (
                Box::new(|spec| spec.timeout_ms = COMPUTE_JOB_MAX_TIMEOUT_MS + 1),
                compute_codes::JOB_SPEC_INVALID,
            ),
            (
                Box::new(|spec| spec.max_output_bytes = 0),
                compute_codes::JOB_SPEC_INVALID,
            ),
            (
                Box::new(|spec| spec.command = Some("a\0b".to_string())),
                compute_codes::JOB_SPEC_INVALID,
            ),
        ];
        for (mutate, code) in cases {
            let mut bad = spec();
            mutate(&mut bad);
            assert_eq!(bad.validate().unwrap_err().code, code, "{bad:?}");
        }
        assert_eq!(spec().fingerprint(), spec().fingerprint());
        let mut other = spec();
        other.cwd.clear();
        assert_ne!(spec().fingerprint(), other.fingerprint());
        assert_eq!(spec().display_command(10), "cargo tes…");
    }

    #[test]
    fn parts_must_be_safe_names_with_matching_chunk_counts() {
        let part = |part_id: &str, size: u64, chunk_count: u64| ComputeSnapshotPart {
            part_id: part_id.to_string(),
            size,
            sha256: "0".repeat(64),
            chunk_count,
        };
        assert!(part("manifest", 10, 1).is_well_formed());
        assert!(part("blob-pack-0001", COMPUTE_JOB_CHUNK_BYTES + 1, 2).is_well_formed());
        assert!(part("empty", 0, 1).is_well_formed());
        assert!(!part("../escape", 10, 1).is_well_formed());
        assert!(!part("blob", COMPUTE_JOB_CHUNK_BYTES + 1, 1).is_well_formed());
        let chunk = ComputeExecUploadChunkRequest {
            job_id: "j".to_string(),
            part_id: "manifest".to_string(),
            chunk_index: 0,
            sha256: String::new(),
            data_base64: "c2VjcmV0LWJ5dGVz".to_string(),
        };
        assert!(!format!("{chunk:?}").contains("c2VjcmV0"));
    }
}
