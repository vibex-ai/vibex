//! `vibex-server worker`: an exec-only compute worker (issue #45, Phase 1).
//!
//! A worker pairs with each client runtime *as a device*, using a code the
//! runtime minted for a compute worker (`vibex-server pairing-code
//! --compute-worker`). It dials out to the runtime, says
//! `client_type = compute_worker` in its hello, advertises `compute_exec.v1`,
//! and answers reverse `device.exec.*` RPCs. It exposes no files, terminals,
//! or sessions, and the runtime grants it no business action.
//!
//! On Linux and macOS the worker also runs jobs (`compute_exec.jobs.v1`):
//! see [`engine`] for the ephemeral job lifecycle, wipe receipts and limits.
//! A native Windows worker answers status but refuses jobs. Caches, leases and
//! container isolation are later phases.

mod config;
mod engine;
// `jobfs::write_private` is kept in `jobfs.rs` while `engine::write_meta` now uses atomic `write_private_new`.
#[allow(dead_code)]
mod jobfs;
mod output;
mod platform;
mod process;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vibex_backend::BackendError;
use vibex_core::{
    ComputeExecJobRequest, ComputeExecMethod, ComputeExecStatusResponse, ComputeExecSubmitRequest,
    ComputeExecUploadChunkRequest, ComputeWorkerCapacity, ComputeWorkerQueue, DeviceId,
    ErrorCategory, REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1, REMOTE_CAPABILITY_COMPUTE_EXEC_V1,
    REMOTE_DEVICE_RPC_EXEC_PREFIX, RemoteAuthProof, RemoteClientType, RemoteDeviceRpcRequestV2,
    RemoteDeviceRpcResponseV2, RemotePairingCodeLink, VibexError, compute_codes, unix_timestamp_ms,
};
use vibex_remote_client::{
    ClientDeviceIdentity, DirectWebSocketTransport, RemoteClientConfig, RemoteConnectionState,
    RemoteTransport, claim_compute_worker_pairing_code,
};

pub use config::WorkerConfig;
pub use engine::JobEngine;
pub use platform::{HostPlatform, WorkerPlatform};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const WORKER_CLIENT_ID: &str = "vibex-compute-worker";
const WORKER_STORE_FILE: &str = "runtimes.json";
const WORKER_STORE_MAX_BYTES: u64 = 1024 * 1024;
const WORKER_STORE_SCHEMA_VERSION: &str = "vibex-compute-worker-runtimes.v1";
const WORKER_STATUS_SCHEMA_VERSION: &str = "vibex-compute-worker-status.v1";
const WORKER_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const WORKER_STATE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const WORKER_RECONNECT_MAX: Duration = Duration::from_secs(60);

/// Where `worker pair` points.
#[derive(Clone, PartialEq, Eq)]
pub enum WorkerPairTarget {
    /// A `vibex://pair` link printed by `pairing-code --compute-worker`. It
    /// carries the runtime URL, the code, and the certificate to pin when the
    /// runtime serves its own.
    Link(String),
    /// A runtime URL with publicly trusted TLS (or loopback HTTP) and a code.
    Code { runtime_url: String, code: String },
}

impl fmt::Debug for WorkerPairTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Both forms carry the one-time code.
        match self {
            Self::Link(_) => formatter.write_str("Link(<redacted>)"),
            Self::Code { runtime_url, .. } => formatter
                .debug_struct("Code")
                .field("runtime_url", runtime_url)
                .field("code", &"<redacted>")
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerCommand {
    Pair {
        target: WorkerPairTarget,
        display_name: Option<String>,
        home: Option<PathBuf>,
        allow_insecure_loopback: bool,
    },
    Run {
        home: Option<PathBuf>,
        allow_insecure_loopback: bool,
    },
    Status {
        json: bool,
    },
    Runtimes {
        home: Option<PathBuf>,
        json: bool,
    },
}

impl WorkerCommand {
    pub fn parse(args: &[String]) -> Result<Self, VibexError> {
        let sub = args.first().map(String::as_str).ok_or_else(|| {
            VibexError::validation(
                "worker_subcommand_missing",
                "worker requires a subcommand: pair, run, status, or runtimes",
            )
        })?;
        let home = option_value(args, "--home")?.map(PathBuf::from);
        let json = args.iter().any(|arg| arg == "--json");
        let allow_insecure_loopback = args.iter().any(|arg| arg == "--allow-insecure-loopback");
        match sub {
            "pair" => {
                let target = match (
                    option_value(args, "--link")?,
                    option_value(args, "--runtime")?,
                    option_value(args, "--code")?,
                ) {
                    (Some(link), None, None) => WorkerPairTarget::Link(link),
                    (None, Some(runtime_url), Some(code)) => {
                        WorkerPairTarget::Code { runtime_url, code }
                    }
                    _ => {
                        return Err(VibexError::validation(
                            "worker_pair_target_invalid",
                            "worker pair needs either --link LINK or --runtime URL --code CODE",
                        ));
                    }
                };
                Ok(Self::Pair {
                    target,
                    display_name: option_value(args, "--name")?,
                    home,
                    allow_insecure_loopback,
                })
            }
            "run" => Ok(Self::Run {
                home,
                allow_insecure_loopback,
            }),
            "status" => Ok(Self::Status { json }),
            "runtimes" => Ok(Self::Runtimes { home, json }),
            _ => Err(VibexError::validation(
                "worker_subcommand_unknown",
                "unknown worker subcommand; expected pair, run, status, or runtimes",
            )),
        }
    }
}

pub fn print_help() {
    println!("  worker pair (--link LINK | --runtime URL --code CODE) [--name NAME] [--home DIR]");
    println!(
        "                                       pair this machine as a compute worker of a runtime"
    );
    println!("  worker run [--home DIR]              serve every paired runtime (device.exec.*)");
    println!("                                       jobs run on Linux/macOS; limits come from");
    println!("                                       <worker home>/compute-worker.json");
    println!("  worker status [--json]               print what this worker reports to runtimes");
    println!(
        "  worker runtimes [--home DIR] [--json] list the runtimes this worker is paired with"
    );
    println!(
        "                                       worker state lives in VIBEX_WORKER_HOME, else"
    );
    println!("                                       <VIBEX_HOME>/compute-worker");
}

pub async fn run(command: WorkerCommand) -> Result<(), VibexError> {
    let platform: Arc<dyn WorkerPlatform> = Arc::new(HostPlatform);
    match command {
        WorkerCommand::Pair {
            target,
            display_name,
            home,
            allow_insecure_loopback,
        } => {
            let store = WorkerStore::new(resolve_worker_home(home)?);
            let display_name = display_name.unwrap_or_else(default_display_name);
            let previous = store.load()?;
            let record =
                pair_with_runtime(target, &display_name, allow_insecure_loopback, &previous)
                    .await?;
            store.upsert(record.clone())?;
            println!("paired=true");
            println!("server_id={}", record.server_id);
            println!("server_name={}", record.server_display_name);
            println!("device_id={}", record.device_id);
            println!("worker_home={}", store.home.display());
            println!("next=vibex-server worker run");
            Ok(())
        }
        WorkerCommand::Run {
            home,
            allow_insecure_loopback,
        } => {
            let store = WorkerStore::new(resolve_worker_home(home)?);
            serve(store, platform, allow_insecure_loopback).await
        }
        WorkerCommand::Status { json } => {
            // What `worker run` would report: the operator's limits on a host
            // that runs jobs, the refusal reason on one that does not.
            let config = WorkerConfig::load(&resolve_worker_home(None)?, platform.cpus())?;
            let status = standalone_worker_status(platform.as_ref(), &config);
            if json {
                let payload = serde_json::json!({
                    "schemaVersion": WORKER_STATUS_SCHEMA_VERSION,
                    "status": status,
                });
                println!("{payload}");
            } else {
                println!("worker_version={}", status.worker_version);
                println!("protocol={}", status.protocol);
                println!("os={}", status.os);
                println!("arch={}", status.arch);
                println!("shells={}", status.shells.join(","));
                if let Some(cpus) = status.capacity.cpus {
                    println!("cpus={cpus}");
                }
                println!("accepting_jobs={}", status.capacity.accepting_jobs);
            }
            Ok(())
        }
        WorkerCommand::Runtimes { home, json } => {
            let store = WorkerStore::new(resolve_worker_home(home)?);
            let runtimes = store.load()?;
            if json {
                let rows = runtimes
                    .iter()
                    .map(|record| {
                        serde_json::json!({
                            "serverId": record.server_id,
                            "serverName": record.server_display_name,
                            "serverUrl": record.server_url,
                            "deviceId": record.device_id,
                            "pairedAtMs": record.paired_at_ms,
                        })
                    })
                    .collect::<Vec<_>>();
                println!("{}", serde_json::Value::Array(rows));
            } else {
                for record in &runtimes {
                    println!(
                        "server_id={} server_name={} server_url={} device_id={}",
                        record.server_id,
                        record.server_display_name,
                        record.server_url,
                        record.device_id
                    );
                }
                println!("runtimes={}", runtimes.len());
            }
            Ok(())
        }
    }
}

/// What this worker reports in `device.exec.status` to runtime `client`.
/// Without an engine (a platform that cannot run jobs) it accepts nothing and
/// says why.
pub fn worker_status(
    platform: &dyn WorkerPlatform,
    engine: Option<&JobEngine>,
    client: &str,
) -> ComputeExecStatusResponse {
    let (max_concurrent_jobs, unavailable, limits, env_allowlist, queue) = match engine {
        Some(engine) => (
            engine.config().max_concurrent_jobs,
            engine.unavailable_reason(),
            Some(engine.config().limits),
            engine.config().env_allowlist.clone(),
            engine.queue(client),
        ),
        None => (
            0,
            Some(
                platform
                    .jobs_unsupported_reason()
                    .unwrap_or_else(|| compute_codes::METHOD_UNSUPPORTED.to_string()),
            ),
            None,
            Vec::new(),
            ComputeWorkerQueue::default(),
        ),
    };
    ComputeExecStatusResponse {
        worker_version: VERSION.to_string(),
        protocol: REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
        os: platform.os(),
        arch: platform.arch(),
        shells: platform.shells(),
        capacity: ComputeWorkerCapacity {
            cpus: platform.cpus(),
            max_concurrent_jobs,
            accepting_jobs: unavailable.is_none(),
        },
        queue,
        jobs_unavailable_reason: unavailable,
        limits,
        env_allowlist,
    }
}

/// The status `worker run` reports before any runtime has asked, for
/// `worker status`: on a host that runs jobs it accepts them under `config`.
pub fn standalone_worker_status(
    platform: &dyn WorkerPlatform,
    config: &WorkerConfig,
) -> ComputeExecStatusResponse {
    let mut status = worker_status(platform, None, "");
    if platform.jobs_unsupported_reason().is_none() {
        status.capacity.max_concurrent_jobs = config.max_concurrent_jobs;
        status.capacity.accepting_jobs = true;
        status.jobs_unavailable_reason = None;
        status.limits = Some(config.limits);
        status.env_allowlist = config.env_allowlist.clone();
    }
    status
}

fn rpc_failure(
    request: &RemoteDeviceRpcRequestV2,
    error: &VibexError,
) -> RemoteDeviceRpcResponseV2 {
    RemoteDeviceRpcResponseV2::failure(
        request.request_id.clone(),
        error.code.clone(),
        error.message.clone(),
        engine::error_is_retryable(&error.code),
    )
}

fn rpc_result<T: Serialize>(
    request: &RemoteDeviceRpcRequestV2,
    result: Result<T, VibexError>,
) -> RemoteDeviceRpcResponseV2 {
    match result.and_then(|value| {
        serde_json::to_value(value).map_err(|_| {
            VibexError::new(
                ErrorCategory::Process,
                "compute_response_encode_failed",
                "the worker response could not be encoded",
            )
        })
    }) {
        Ok(value) => {
            RemoteDeviceRpcResponseV2::success(request.request_id.clone(), Some(value), false)
        }
        Err(error) => rpc_failure(request, &error),
    }
}

fn decode_params<T: serde::de::DeserializeOwned>(
    request: &RemoteDeviceRpcRequestV2,
) -> Result<T, VibexError> {
    serde_json::from_value(request.params.clone().unwrap_or(serde_json::Value::Null)).map_err(
        |_| {
            VibexError::validation(
                compute_codes::JOB_SPEC_INVALID,
                "the request parameters could not be decoded",
            )
        },
    )
}

/// Answers one reverse device RPC from the paired runtime `client` (its
/// pinned `serverId`).
///
/// Only `device.exec.*` is served; a worker has no phone, files, or terminals,
/// so anything else is refused rather than silently ignored. Job methods need
/// an engine; without one (native Windows) they fail with
/// `compute_platform_unsupported`.
pub async fn handle_device_rpc(
    platform: &dyn WorkerPlatform,
    engine: Option<&JobEngine>,
    client: &str,
    request: &RemoteDeviceRpcRequestV2,
) -> RemoteDeviceRpcResponseV2 {
    let Some(method) = ComputeExecMethod::parse(&request.method) else {
        let (code, message) = if request.method.starts_with(REMOTE_DEVICE_RPC_EXEC_PREFIX) {
            (
                compute_codes::METHOD_UNSUPPORTED,
                "this compute worker does not support that device.exec method",
            )
        } else {
            (
                "remote_device_rpc_method_unsupported",
                "a compute worker only answers device.exec methods",
            )
        };
        return RemoteDeviceRpcResponseV2::failure(
            request.request_id.clone(),
            code,
            message,
            false,
        );
    };
    if method == ComputeExecMethod::Status {
        return rpc_result(request, Ok(worker_status(platform, engine, client)));
    }
    let Some(engine) = engine else {
        let error = process::platform_unsupported();
        return rpc_failure(request, &error);
    };
    match method {
        ComputeExecMethod::Status => {
            rpc_result(request, Ok(worker_status(platform, Some(engine), client)))
        }
        ComputeExecMethod::Submit => rpc_result(
            request,
            decode_params::<ComputeExecSubmitRequest>(request)
                .and_then(|params| engine.submit(client, params)),
        ),
        ComputeExecMethod::UploadChunk => {
            let result = match decode_params::<ComputeExecUploadChunkRequest>(request) {
                Ok(params) => engine.upload_chunk(client, params).await,
                Err(error) => Err(error),
            };
            rpc_result(request, result)
        }
        ComputeExecMethod::Read => rpc_result(
            request,
            decode_params::<ComputeExecJobRequest>(request)
                .and_then(|params| engine.read(client, &params)),
        ),
        ComputeExecMethod::Cancel => {
            let result = match decode_params::<ComputeExecJobRequest>(request) {
                Ok(params) => engine.cancel(client, &params.job_id).await,
                Err(error) => Err(error),
            };
            rpc_result(request, result)
        }
        ComputeExecMethod::ListJobs => rpc_result(request, Ok(engine.list_jobs(client))),
        ComputeExecMethod::Release => rpc_result(
            request,
            decode_params::<ComputeExecJobRequest>(request)
                .and_then(|params| engine.release(client, &params.job_id)),
        ),
    }
}

/// One runtime this worker is paired with. The grant token and identity key
/// are the worker's credential for that runtime; the file holding them is
/// private to the worker's OS user.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerRuntimeRecord {
    pub server_url: String,
    pub server_id: String,
    pub server_identity_public_key: String,
    #[serde(default)]
    pub server_display_name: String,
    pub device_id: DeviceId,
    pub grant_token: String,
    pub identity_private_key: String,
    /// Base64url DER of the runtime certificate to pin, when the runtime
    /// serves its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_tls_certificate_der: Option<String>,
    pub paired_at_ms: i64,
}

impl fmt::Debug for WorkerRuntimeRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkerRuntimeRecord")
            .field("server_url", &self.server_url)
            .field("server_id", &self.server_id)
            .field("server_display_name", &self.server_display_name)
            .field("device_id", &self.device_id)
            .field("has_grant_token", &!self.grant_token.is_empty())
            .field(
                "has_identity_private_key",
                &!self.identity_private_key.is_empty(),
            )
            .field(
                "has_pinned_tls_certificate",
                &self.pinned_tls_certificate_der.is_some(),
            )
            .field("paired_at_ms", &self.paired_at_ms)
            .finish()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerStoreFile {
    schema_version: String,
    #[serde(default)]
    runtimes: Vec<WorkerRuntimeRecord>,
}

/// `<worker home>/runtimes.json`: every runtime this worker paired with.
#[derive(Debug, Clone)]
pub struct WorkerStore {
    home: PathBuf,
}

impl WorkerStore {
    pub fn new(home: PathBuf) -> Self {
        Self { home }
    }

    fn path(&self) -> PathBuf {
        self.home.join(WORKER_STORE_FILE)
    }

    pub fn load(&self) -> Result<Vec<WorkerRuntimeRecord>, VibexError> {
        let raw = match crate::read_regular_file_bounded(&self.path(), WORKER_STORE_MAX_BYTES) {
            Ok(raw) => raw,
            Err(crate::BoundedReadError::NotFound) => return Ok(Vec::new()),
            Err(crate::BoundedReadError::NotRegularFile | crate::BoundedReadError::Io(_)) => {
                return Err(VibexError::storage(
                    "worker_store_read_failed",
                    "the compute worker runtime list could not be read",
                ));
            }
            Err(crate::BoundedReadError::TooLarge) => {
                return Err(VibexError::storage(
                    "worker_store_decode_failed",
                    "the compute worker runtime list is not valid",
                ));
            }
        };
        let file: WorkerStoreFile = serde_json::from_slice(&raw).map_err(|_| {
            VibexError::storage(
                "worker_store_decode_failed",
                "the compute worker runtime list is not valid",
            )
        })?;
        if file.schema_version != WORKER_STORE_SCHEMA_VERSION {
            return Err(VibexError::storage(
                "worker_store_schema_unsupported",
                "the compute worker runtime list was written by an incompatible version",
            ));
        }
        Ok(file.runtimes)
    }

    /// Adds a runtime, replacing an earlier pairing with the same runtime.
    pub fn upsert(&self, record: WorkerRuntimeRecord) -> Result<(), VibexError> {
        let mut runtimes = self.load()?;
        runtimes.retain(|existing| existing.server_id != record.server_id);
        runtimes.push(record);
        self.save(runtimes)
    }

    fn save(&self, runtimes: Vec<WorkerRuntimeRecord>) -> Result<(), VibexError> {
        create_private_dir(&self.home)?;
        let encoded = serde_json::to_vec_pretty(&WorkerStoreFile {
            schema_version: WORKER_STORE_SCHEMA_VERSION.to_string(),
            runtimes,
        })
        .map_err(|_| {
            VibexError::storage(
                "worker_store_encode_failed",
                "the compute worker runtime list could not be encoded",
            )
        })?;
        // A fresh name per write, created exclusively: an existing file at
        // the temporary path (left by a crash, or planted) is never reused
        // with whatever mode it already had.
        let temporary = self.home.join(format!(
            "{WORKER_STORE_FILE}.{}.tmp",
            vibex_core::RequestId::new().as_str()
        ));
        if let Err(error) = write_private_file(&temporary, &encoded) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        #[cfg(windows)]
        let _ = std::fs::remove_file(self.path());
        std::fs::rename(&temporary, self.path()).map_err(|_| {
            let _ = std::fs::remove_file(&temporary);
            VibexError::storage(
                "worker_store_commit_failed",
                "the compute worker runtime list could not be committed",
            )
        })
    }
}

fn create_private_dir(path: &Path) -> Result<(), VibexError> {
    std::fs::create_dir_all(path).map_err(|_| {
        VibexError::storage(
            "worker_home_create_failed",
            "the compute worker home could not be created",
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(|_| {
            VibexError::storage(
                "worker_home_permissions_failed",
                "the compute worker home could not be made private",
            )
        })?;
    }
    Ok(())
}

/// Writes `bytes` to a new file only the worker's OS user can read.
///
/// The file must not exist yet. `mode(0o600)` only applies when the file is
/// created and is still narrowed by the umask, so the mode is also set
/// explicitly on the open handle before anything is written.
fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), VibexError> {
    let write_failed = || {
        VibexError::storage(
            "worker_store_write_failed",
            "the compute worker runtime list could not be written",
        )
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|_| write_failed())?;
    write_private_open_file(path, file, bytes).map_err(|_| write_failed())
}

fn write_private_open_file(
    path: &Path,
    mut file: std::fs::File,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write as _;
    let result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = result {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn resolve_worker_home(explicit: Option<PathBuf>) -> Result<PathBuf, VibexError> {
    if let Some(home) = explicit.filter(|path| !path.as_os_str().is_empty()) {
        return Ok(home);
    }
    if let Some(home) = std::env::var_os("VIBEX_WORKER_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
    {
        return Ok(home);
    }
    let config = vibex_desktop_runtime::DesktopRuntimeConfig::headless_from_environment()?;
    Ok(config.home_dir.join("compute-worker"))
}

fn default_display_name() -> String {
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|value| value.trim().chars().take(64).collect::<String>())
        .find(|value| !value.is_empty() && !value.chars().any(char::is_control))
        .unwrap_or_else(|| "compute worker".to_string())
}

/// Keeps the code a failed remote call reported (for example the runtime's
/// `remote_pairing_role_mismatch`) so the operator sees why.
fn backend_error(error: BackendError) -> VibexError {
    VibexError::new(ErrorCategory::Remote, error.code, error.message)
}

/// Claims a compute-worker code and returns the credential to store.
///
/// `paired` is what this worker already stored. When it holds a runtime at
/// the same URL, the identity key stored for it is presented again, so the
/// runtime recognises the same worker and replaces the grant on its existing
/// device row instead of leaving that row behind as an orphaned active device.
/// The runtime only reuses the row for a pairing of the same role; it never
/// lets the key take over a device of another role.
pub async fn pair_with_runtime(
    target: WorkerPairTarget,
    display_name: &str,
    allow_insecure_loopback: bool,
    paired: &[WorkerRuntimeRecord],
) -> Result<WorkerRuntimeRecord, VibexError> {
    let (server_url, code, certificate_der, certificate_base64) = match target {
        WorkerPairTarget::Link(link) => {
            let link = RemotePairingCodeLink::parse(link.trim())?;
            let server_url = link.normalized_server_url()?;
            let certificate_der = link.certificate_der()?;
            (
                server_url,
                link.pairing_code.clone(),
                certificate_der,
                link.tls_certificate_der.clone(),
            )
        }
        WorkerPairTarget::Code { runtime_url, code } => (runtime_url, code, None, None),
    };
    let previous_identity = paired
        .iter()
        .find(|record| same_runtime_url(&record.server_url, &server_url))
        .map(|record| {
            ClientDeviceIdentity::from_private_key_base64(
                record.device_id.clone(),
                &record.identity_private_key,
            )
            .map_err(backend_error)
        })
        .transpose()?;
    let bundle = claim_compute_worker_pairing_code(
        server_url,
        code,
        display_name,
        allow_insecure_loopback,
        certificate_der,
        previous_identity,
    )
    .await
    .map_err(backend_error)?;
    let server_identity_public_key = bundle
        .credential
        .server_identity_public_key
        .clone()
        .ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Remote,
                "worker_pair_server_identity_missing",
                "the runtime did not publish an identity key to pin",
            )
        })?;
    Ok(WorkerRuntimeRecord {
        server_url: bundle.credential.server_url.clone(),
        server_id: bundle.server_id.clone(),
        server_identity_public_key,
        server_display_name: bundle.server_display_name.clone(),
        device_id: bundle.response.device.device_id.clone(),
        grant_token: bundle.response.auth_token.clone(),
        identity_private_key: bundle.identity.private_key_base64(),
        pinned_tls_certificate_der: certificate_base64,
        paired_at_ms: unix_timestamp_ms(),
    })
}

/// Whether two stored runtime URLs name the same runtime endpoint.
fn same_runtime_url(left: &str, right: &str) -> bool {
    let normalize = |url: &str| url.trim().trim_end_matches('/').to_ascii_lowercase();
    normalize(left) == normalize(right)
}

/// The connection config a worker uses for one runtime. A worker that runs
/// jobs also advertises `compute_exec.jobs.v1`.
pub fn worker_client_config(
    record: &WorkerRuntimeRecord,
    allow_insecure_loopback: bool,
    runs_jobs: bool,
) -> Result<RemoteClientConfig, VibexError> {
    let identity = ClientDeviceIdentity::from_private_key_base64(
        record.device_id.clone(),
        &record.identity_private_key,
    )
    .map_err(backend_error)?;
    let mut config = RemoteClientConfig::new(
        record.server_url.clone(),
        RemoteAuthProof {
            device_id: record.device_id.clone(),
            auth_token: record.grant_token.clone(),
        },
    )
    .with_device_identity(identity);
    config.client_id = WORKER_CLIENT_ID.to_string();
    config.app_version = VERSION.to_string();
    config.client_type = RemoteClientType::ComputeWorker;
    config.extra_capabilities = vec![REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string()];
    if runs_jobs {
        config
            .extra_capabilities
            .push(REMOTE_CAPABILITY_COMPUTE_EXEC_JOBS_V1.to_string());
    }
    config.allow_insecure_local_dev = allow_insecure_loopback;
    config.expected_server_id = Some(record.server_id.clone());
    config.expected_server_identity_public_key = Some(record.server_identity_public_key.clone());
    config.pinned_tls_certificate_der = record.pinned_tls_certificate_der.clone();
    config.validate().map_err(backend_error)?;
    Ok(config)
}

/// Connects to one paired runtime and starts answering its device RPCs. Job
/// RPCs reach `engine` as that runtime (`record.server_id`), so a runtime
/// only ever sees and controls its own jobs.
pub async fn connect_worker(
    record: &WorkerRuntimeRecord,
    platform: Arc<dyn WorkerPlatform>,
    engine: Option<JobEngine>,
    allow_insecure_loopback: bool,
) -> Result<Arc<DirectWebSocketTransport>, VibexError> {
    let config = worker_client_config(record, allow_insecure_loopback, engine.is_some())?;
    let transport = Arc::new(DirectWebSocketTransport::new(config).map_err(backend_error)?);
    // The handler lives inside the transport, so it holds the transport
    // weakly to avoid keeping it alive forever.
    let responder = Arc::downgrade(&transport);
    let client = record.server_id.clone();
    transport.set_device_rpc_handler(Some(Arc::new(move |request: RemoteDeviceRpcRequestV2| {
        let responder = responder.clone();
        let platform = platform.clone();
        let engine = engine.clone();
        let client = client.clone();
        tokio::spawn(async move {
            let response =
                handle_device_rpc(platform.as_ref(), engine.as_ref(), &client, &request).await;
            if let Some(transport) = responder.upgrade() {
                let _ = transport.send_device_rpc_response(response).await;
            }
        });
    })));
    transport.connect().await.map_err(backend_error)?;
    Ok(transport)
}

async fn serve(
    store: WorkerStore,
    platform: Arc<dyn WorkerPlatform>,
    allow_insecure_loopback: bool,
) -> Result<(), VibexError> {
    let runtimes = store.load()?;
    if runtimes.is_empty() {
        return Err(VibexError::validation(
            "worker_not_paired",
            "this compute worker is not paired with any runtime; run `vibex-server worker pair` first",
        ));
    }
    println!("worker_home={}", store.home.display());
    println!("runtimes={}", runtimes.len());
    let engine = match platform.jobs_unsupported_reason() {
        None => {
            let config = WorkerConfig::load(&store.home, platform.cpus())?;
            let engine = JobEngine::start(&store.home, config, platform.clone())?;
            println!("jobs=enabled");
            Some(engine)
        }
        Some(reason) => {
            println!("jobs=disabled reason={reason}");
            None
        }
    };
    serve_until(runtimes, platform, engine, allow_insecure_loopback, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

/// Serves every runtime until `shutdown` resolves or every runtime has
/// stopped for good (revoked, deleted, or refused), whichever comes first.
/// A worker with nothing left to serve exits with an error instead of idling
/// until someone presses Ctrl-C.
async fn serve_until(
    runtimes: Vec<WorkerRuntimeRecord>,
    platform: Arc<dyn WorkerPlatform>,
    engine: Option<JobEngine>,
    allow_insecure_loopback: bool,
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<(), VibexError> {
    let mut tasks = tokio::task::JoinSet::new();
    for record in runtimes {
        tasks.spawn(serve_runtime(
            record,
            platform.clone(),
            engine.clone(),
            allow_insecure_loopback,
        ));
    }
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            () = &mut shutdown => {
                // Every running job is killed and wiped before the worker
                // exits, so nothing a runtime shipped outlives it.
                if let Some(engine) = engine.as_ref() {
                    engine.shutdown().await;
                }
                tasks.abort_all();
                println!("worker=stopped");
                return Ok(());
            }
            joined = tasks.join_next() => {
                if joined.is_none() {
                    if let Some(engine) = engine.as_ref() {
                        engine.shutdown().await;
                    }
                    eprintln!("worker=stopped reason=no_runtime_left");
                    return Err(VibexError::new(
                        ErrorCategory::Remote,
                        "worker_runtimes_stopped",
                        "every runtime this worker was paired with refused it; pair it again to resume",
                    ));
                }
            }
        }
    }
}

/// Whether a connect failure is final for this pairing: the grant is gone or
/// was refused, so retrying only burns the runtime's auth-failure budget.
/// Re-pairing is an operator decision.
fn connect_error_is_final(code: &str) -> bool {
    matches!(
        code,
        // The runtime revoked or deleted the device, or replaced its grant.
        "remote_device_revoked"
            | "remote_device_unknown"
            | "remote_auth_invalid"
            // The hello was refused for good (its client type disagrees with
            // the stored role), or the runtime's own check said so directly.
            | "remote_handshake_refused"
            | "remote_device_role_mismatch"
            | "remote_device_identity_mismatch"
    )
}

/// Keeps one runtime connected, reconnecting with backoff. A revoked grant
/// stops the loop: re-pairing is an operator decision. The engine learns of
/// every connect and disconnect, so a runtime that stays away past the grace
/// period has its jobs cancelled and wiped, and one that revoked this worker
/// has them cancelled and wiped at once.
async fn serve_runtime(
    record: WorkerRuntimeRecord,
    platform: Arc<dyn WorkerPlatform>,
    engine: Option<JobEngine>,
    allow_insecure_loopback: bool,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match connect_worker(
            &record,
            platform.clone(),
            engine.clone(),
            allow_insecure_loopback,
        )
        .await
        {
            Ok(transport) => {
                println!(
                    "runtime_connected server_id={} device_id={}",
                    record.server_id, record.device_id
                );
                if let Some(engine) = engine.as_ref() {
                    engine.client_connected(&record.server_id);
                }
                backoff = Duration::from_secs(1);
                let state = hold_connection(&transport).await;
                let _ = transport.disconnect().await;
                println!(
                    "runtime_disconnected server_id={} state={state:?}",
                    record.server_id
                );
                if state == RemoteConnectionState::Revoked {
                    eprintln!(
                        "runtime_revoked server_id={}; pair this worker again to resume",
                        record.server_id
                    );
                    if let Some(engine) = engine.as_ref() {
                        engine.client_revoked(&record.server_id).await;
                    }
                    return;
                }
                if let Some(engine) = engine.as_ref() {
                    engine.client_disconnected(&record.server_id);
                }
            }
            Err(error) => {
                eprintln!(
                    "runtime_connect_failed server_id={} error_code={}",
                    record.server_id, error.code
                );
                if connect_error_is_final(&error.code) {
                    eprintln!(
                        "runtime_stopped server_id={} error_code={}; pair this worker again to resume",
                        record.server_id, error.code
                    );
                    if let Some(engine) = engine.as_ref() {
                        engine.client_revoked(&record.server_id).await;
                    }
                    return;
                }
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(WORKER_RECONNECT_MAX);
    }
}

/// Waits until the connection is gone, sending a heartbeat now and then so a
/// half-open socket is noticed. Returns the state it ended in.
async fn hold_connection(transport: &DirectWebSocketTransport) -> RemoteConnectionState {
    let mut since_heartbeat = Duration::ZERO;
    loop {
        tokio::time::sleep(WORKER_STATE_POLL_INTERVAL).await;
        let state = transport.state().state;
        if matches!(
            state,
            RemoteConnectionState::Offline
                | RemoteConnectionState::Revoked
                | RemoteConnectionState::Incompatible
        ) {
            return state;
        }
        since_heartbeat += WORKER_STATE_POLL_INTERVAL;
        if since_heartbeat >= WORKER_HEARTBEAT_INTERVAL {
            since_heartbeat = Duration::ZERO;
            if transport.heartbeat().await.is_err() {
                return transport.state().state;
            }
        }
    }
}

/// The value after `name`, if the flag is present. A flag with nothing after
/// it, or followed by another flag (`--name --json`), is an error rather than
/// silently consuming the next flag as its value.
fn option_value(args: &[String], name: &str) -> Result<Option<String>, VibexError> {
    let Some(position) = args.iter().position(|arg| arg == name) else {
        return Ok(None);
    };
    match args.get(position + 1) {
        Some(value) if !value.starts_with("--") => Ok(Some(value.clone())),
        _ => Err(VibexError::validation(
            "worker_option_value_missing",
            format!("{name} needs a value"),
        )),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod private_file_tests {
    use super::*;

    fn scratch_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vibex-worker-private-file-{label}-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn write_private_file_writes_0600_and_rejects_existing_files_and_symlinks() {
        let dir = scratch_dir("create-new");
        let file_path = dir.join("runtimes.tmp");

        write_private_file(&file_path, b"payload").expect("write new private file");
        assert_eq!(std::fs::read(&file_path).expect("read written"), b"payload");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(&file_path)
                .expect("stat private file")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // create_new(true) must reject overwriting an existing regular file without deleting it.
        let existing_err = write_private_file(&file_path, b"overwrite")
            .expect_err("existing regular file must be rejected");
        assert_eq!(existing_err.code, "worker_store_write_failed");
        assert_eq!(std::fs::read(&file_path).expect("still intact"), b"payload");

        #[cfg(unix)]
        {
            let target = dir.join("outside.txt");
            std::fs::write(&target, b"keep-me").expect("write symlink target");
            let live_link = dir.join("live-link.tmp");
            std::os::unix::fs::symlink(&target, &live_link).expect("create live symlink");
            assert!(write_private_file(&live_link, b"evil").is_err());
            assert_eq!(std::fs::read(&target).expect("target intact"), b"keep-me");
            assert!(
                std::fs::symlink_metadata(&live_link)
                    .expect("symlink untouched")
                    .file_type()
                    .is_symlink()
            );

            let dangling_link = dir.join("dangling-link.tmp");
            std::os::unix::fs::symlink(dir.join("missing.txt"), &dangling_link)
                .expect("create dangling symlink");
            assert!(write_private_file(&dangling_link, b"evil").is_err());
            assert!(!dir.join("missing.txt").exists());
            assert!(
                std::fs::symlink_metadata(&dangling_link)
                    .expect("dangling symlink untouched")
                    .file_type()
                    .is_symlink()
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_private_open_file_removes_partial_file_on_write_error() {
        let dir = scratch_dir("cleanup-on-error");
        let partial = dir.join("partial.tmp");

        // Create the file, then reopen it read-only so write_all fails after open.
        std::fs::File::create(&partial).expect("create partial file");
        let read_only_handle = std::fs::File::open(&partial).expect("open read-only handle");

        let err = write_private_open_file(&partial, read_only_handle, b"secret-data")
            .expect_err("writing to read-only handle must fail");
        assert_ne!(err.kind(), std::io::ErrorKind::NotFound);
        assert!(
            !partial.exists(),
            "failed post-open write must remove the newly created partial file"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_store_load_rejects_symlinks_dirs_and_oversized_files() {
        let dir = scratch_dir("store-load-hardening");
        let store = WorkerStore::new(dir.clone());
        let store_path = store.path();

        // Missing store returns empty Vec.
        assert!(store.load().expect("missing store is empty").is_empty());

        // Oversized file (> 1 MiB) maps to worker_store_decode_failed.
        std::fs::write(&store_path, vec![b' '; WORKER_STORE_MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(store.load().unwrap_err().code, "worker_store_decode_failed");
        std::fs::remove_file(&store_path).unwrap();

        // Bad JSON maps to worker_store_decode_failed.
        std::fs::write(&store_path, b"{not-json").unwrap();
        assert_eq!(store.load().unwrap_err().code, "worker_store_decode_failed");
        std::fs::remove_file(&store_path).unwrap();

        // Directory at store path maps to worker_store_read_failed.
        std::fs::create_dir(&store_path).unwrap();
        assert_eq!(store.load().unwrap_err().code, "worker_store_read_failed");
        std::fs::remove_dir(&store_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = dir.join("outside-runtimes.json");
            std::fs::write(
                &outside,
                format!(r#"{{"schemaVersion":"{WORKER_STORE_SCHEMA_VERSION}","runtimes":[]}}"#),
            )
            .unwrap();
            symlink(&outside, &store_path).unwrap();
            assert_eq!(store.load().unwrap_err().code, "worker_store_read_failed");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
