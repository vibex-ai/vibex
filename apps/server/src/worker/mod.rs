//! `vibex-server worker`: an exec-only compute worker (issue #45, Phase 1).
//!
//! A worker pairs with each client runtime *as a device*, using a code the
//! runtime minted for a compute worker (`vibex-server pairing-code
//! --compute-worker`). It dials out to the runtime, says
//! `client_type = compute_worker` in its hello, advertises `compute_exec.v1`,
//! and answers reverse `device.exec.*` RPCs. It exposes no files, terminals,
//! or sessions, and the runtime grants it no business action.
//!
//! Phase 1 answers `device.exec.status` only; job execution, caches, and the
//! queue come with the job engine.

mod platform;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vibex_backend::BackendError;
use vibex_core::{
    ComputeExecStatusResponse, ComputeWorkerCapacity, ComputeWorkerQueue, DeviceId, ErrorCategory,
    REMOTE_CAPABILITY_COMPUTE_EXEC_V1, REMOTE_DEVICE_RPC_EXEC_PREFIX,
    REMOTE_DEVICE_RPC_EXEC_STATUS, RemoteAuthProof, RemoteClientType, RemoteDeviceRpcRequestV2,
    RemoteDeviceRpcResponseV2, RemotePairingCodeLink, VibexError, unix_timestamp_ms,
};
use vibex_remote_client::{
    ClientDeviceIdentity, DirectWebSocketTransport, RemoteClientConfig, RemoteConnectionState,
    RemoteTransport, claim_compute_worker_pairing_code,
};

pub use platform::{HostPlatform, WorkerPlatform};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const WORKER_CLIENT_ID: &str = "vibex-compute-worker";
const WORKER_STORE_FILE: &str = "runtimes.json";
const WORKER_STORE_SCHEMA_VERSION: &str = "vibex-compute-worker-runtimes.v1";
const WORKER_STATUS_SCHEMA_VERSION: &str = "vibex-compute-worker-status.v1";
const WORKER_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const WORKER_STATE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const WORKER_RECONNECT_MAX: Duration = Duration::from_secs(60);
/// A Phase 1 worker reports capacity but admits no job.
const PHASE1_MAX_CONCURRENT_JOBS: u32 = 0;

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
        let home = option_value(args, "--home").map(PathBuf::from);
        let json = args.iter().any(|arg| arg == "--json");
        let allow_insecure_loopback = args.iter().any(|arg| arg == "--allow-insecure-loopback");
        match sub {
            "pair" => {
                let target = match (
                    option_value(args, "--link"),
                    option_value(args, "--runtime"),
                    option_value(args, "--code"),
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
                    display_name: option_value(args, "--name"),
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
            let record = pair_with_runtime(target, &display_name, allow_insecure_loopback).await?;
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
            let status = worker_status(platform.as_ref());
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

/// What this worker reports in `device.exec.status`.
pub fn worker_status(platform: &dyn WorkerPlatform) -> ComputeExecStatusResponse {
    ComputeExecStatusResponse {
        worker_version: VERSION.to_string(),
        protocol: REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
        os: platform.os(),
        arch: platform.arch(),
        shells: platform.shells(),
        capacity: ComputeWorkerCapacity {
            cpus: platform.cpus(),
            max_concurrent_jobs: PHASE1_MAX_CONCURRENT_JOBS,
            accepting_jobs: false,
        },
        queue: ComputeWorkerQueue::default(),
    }
}

/// Answers one reverse device RPC from a paired runtime.
///
/// Only `device.exec.*` is served; a worker has no phone, files, or terminals,
/// so anything else is refused rather than silently ignored.
pub fn handle_device_rpc(
    platform: &dyn WorkerPlatform,
    request: &RemoteDeviceRpcRequestV2,
) -> RemoteDeviceRpcResponseV2 {
    let request_id = request.request_id.clone();
    if request.method == REMOTE_DEVICE_RPC_EXEC_STATUS {
        return match serde_json::to_value(worker_status(platform)) {
            Ok(result) => RemoteDeviceRpcResponseV2::success(request_id, Some(result), false),
            Err(_) => RemoteDeviceRpcResponseV2::failure(
                request_id,
                "compute_status_encode_failed",
                "the worker status could not be encoded",
                false,
            ),
        };
    }
    if request.method.starts_with(REMOTE_DEVICE_RPC_EXEC_PREFIX) {
        return RemoteDeviceRpcResponseV2::failure(
            request_id,
            "compute_exec_method_unsupported",
            "this compute worker does not support that device.exec method yet",
            false,
        );
    }
    RemoteDeviceRpcResponseV2::failure(
        request_id,
        "remote_device_rpc_method_unsupported",
        "a compute worker only answers device.exec methods",
        false,
    )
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
        let raw = match std::fs::read(self.path()) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => {
                return Err(VibexError::storage(
                    "worker_store_read_failed",
                    "the compute worker runtime list could not be read",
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
        let temporary = self.path().with_extension("json.tmp");
        write_private_file(&temporary, &encoded)?;
        #[cfg(windows)]
        let _ = std::fs::remove_file(self.path());
        std::fs::rename(&temporary, self.path()).map_err(|_| {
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

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), VibexError> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|_| {
        VibexError::storage(
            "worker_store_write_failed",
            "the compute worker runtime list could not be written",
        )
    })?;
    file.write_all(bytes).map_err(|_| {
        VibexError::storage(
            "worker_store_write_failed",
            "the compute worker runtime list could not be written",
        )
    })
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
pub async fn pair_with_runtime(
    target: WorkerPairTarget,
    display_name: &str,
    allow_insecure_loopback: bool,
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
    let bundle = claim_compute_worker_pairing_code(
        server_url,
        code,
        display_name,
        allow_insecure_loopback,
        certificate_der,
        None,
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

/// The connection config a worker uses for one runtime.
pub fn worker_client_config(
    record: &WorkerRuntimeRecord,
    allow_insecure_loopback: bool,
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
    config.allow_insecure_local_dev = allow_insecure_loopback;
    config.expected_server_id = Some(record.server_id.clone());
    config.expected_server_identity_public_key = Some(record.server_identity_public_key.clone());
    config.pinned_tls_certificate_der = record.pinned_tls_certificate_der.clone();
    config.validate().map_err(backend_error)?;
    Ok(config)
}

/// Connects to one paired runtime and starts answering its device RPCs.
pub async fn connect_worker(
    record: &WorkerRuntimeRecord,
    platform: Arc<dyn WorkerPlatform>,
    allow_insecure_loopback: bool,
) -> Result<Arc<DirectWebSocketTransport>, VibexError> {
    let config = worker_client_config(record, allow_insecure_loopback)?;
    let transport = Arc::new(DirectWebSocketTransport::new(config).map_err(backend_error)?);
    // The handler lives inside the transport, so it holds the transport
    // weakly to avoid keeping it alive forever.
    let responder = Arc::downgrade(&transport);
    transport.set_device_rpc_handler(Some(Arc::new(move |request: RemoteDeviceRpcRequestV2| {
        let response = handle_device_rpc(platform.as_ref(), &request);
        let responder = responder.clone();
        tokio::spawn(async move {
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
    let mut tasks = Vec::new();
    for record in runtimes {
        let platform = platform.clone();
        tasks.push(tokio::spawn(serve_runtime(
            record,
            platform,
            allow_insecure_loopback,
        )));
    }
    let _ = tokio::signal::ctrl_c().await;
    for task in tasks {
        task.abort();
    }
    println!("worker=stopped");
    Ok(())
}

/// Keeps one runtime connected, reconnecting with backoff. A revoked grant
/// stops the loop: re-pairing is an operator decision.
async fn serve_runtime(
    record: WorkerRuntimeRecord,
    platform: Arc<dyn WorkerPlatform>,
    allow_insecure_loopback: bool,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match connect_worker(&record, platform.clone(), allow_insecure_loopback).await {
            Ok(transport) => {
                println!(
                    "runtime_connected server_id={} device_id={}",
                    record.server_id, record.device_id
                );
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
                    return;
                }
            }
            Err(error) => {
                eprintln!(
                    "runtime_connect_failed server_id={} error_code={}",
                    record.server_id, error.code
                );
                if matches!(
                    error.code.as_str(),
                    "remote_device_revoked" | "remote_device_role_mismatch"
                ) {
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

fn option_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
}

#[cfg(test)]
mod tests;
