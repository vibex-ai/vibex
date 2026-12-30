//! Cooperative runtime-home ownership discovery and same-machine control channel.
//!
//! `<home>/.vibex-runtime.lock` enforces the single-authority invariant: at most
//! one `DesktopRuntime` process owns a Vibex home at a time. This module adds
//! the cooperative layer beside that lock so Desktop, `vibex-server`, and the
//! TUI can discover who currently holds a home, inspect live activity, attach
//! without interrupting running work, or request a graceful ownership handover.
//!
//! Security boundary:
//! - `<home>/.vibex-runtime-owner.json` is written atomically with mode `0600`.
//! - The control listener binds `127.0.0.1:0` and verifies a per-launch secret
//!   token in constant time. The token is redacted from `Debug` and must never
//!   be echoed to stdout, SSH scan output, or logs.
//! - Callers never trust `.vibex-runtime-owner.json` unless `.vibex-runtime.lock`
//!   is actually held, so a stale file left after a crash cannot redirect
//!   control requests to an unrelated process.

use std::borrow::Cow;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vibex_core::{RequestId, VibexError, VibexResult, unix_timestamp_ms};

use crate::home_lock::home_lock_is_free;

pub const RUNTIME_OWNER_FILE: &str = ".vibex-runtime-owner.json";
pub const RUNTIME_OWNER_SCHEMA_VERSION: &str = "vibex-runtime-owner.v1";
pub const RUNTIME_CONTROL_SCHEMA_VERSION: &str = "vibex-runtime-control.v1";

const CONTROL_IO_TIMEOUT: Duration = Duration::from_secs(2);
const CONTROL_WAKE_TIMEOUT: Duration = Duration::from_millis(50);
const DEFAULT_YIELD_IO_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONTROL_LINE_BYTES: u64 = 64 * 1024;
/// Bound concurrent control handlers so idle local sockets cannot
/// head-of-line-block `Inspect`/`EnsureLocalGateway`/`YieldHome` or spawn
/// unbounded threads.
const MAX_CONCURRENT_CONTROL_CLIENTS: usize = 8;
const POLL_INTERVAL: Duration = Duration::from_millis(100);

static OWNER_RECORD_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Which product host currently owns a runtime home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HomeOwnerKind {
    Desktop,
    Server,
    Tui,
}

impl HomeOwnerKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Server => "server",
            Self::Tui => "tui",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "desktop" => Some(Self::Desktop),
            "server" => Some(Self::Server),
            "tui" => Some(Self::Tui),
            _ => None,
        }
    }
}

/// Loopback gateway endpoint exposed by the current home owner for same-machine
/// or SSH-tunnel attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeLocalGatewayRecord {
    pub endpoint: String,
    pub port: u16,
    pub tls_mode: String,
    #[serde(default)]
    pub pinned_certificate: bool,
}

/// Loopback control channel endpoint for inspecting or asking the current owner
/// to yield the home lock.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeControlEndpoint {
    pub port: u16,
    pub token: String,
}

impl fmt::Debug for HomeControlEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HomeControlEndpoint")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Optional OS service supervisor metadata (for example macOS LaunchAgent or
/// systemd) so callers know whether stopping the owner may trigger a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeSupervisorInfo {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub auto_restarts: bool,
}

/// Durable metadata published at `<home>/.vibex-runtime-owner.json` while a
/// host holds `.vibex-runtime.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeOwnerRecord {
    pub schema_version: String,
    pub instance_id: String,
    pub owner_kind: HomeOwnerKind,
    pub application_id: String,
    pub version: String,
    pub process_id: u32,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_gateway: Option<HomeLocalGatewayRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_endpoint: Option<HomeControlEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<HomeSupervisorInfo>,
}

/// Live activity snapshot of a running `DesktopRuntime`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeRuntimeActivity {
    pub active_agent_turns: usize,
    pub active_terminals: usize,
    pub connected_clients: usize,
}

/// Live inspection snapshot returned by the owner's control channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeOwnerInspection {
    pub instance_id: String,
    pub owner_kind: HomeOwnerKind,
    pub application_id: String,
    pub version: String,
    pub process_id: u32,
    pub active_agent_turns: usize,
    pub active_terminals: usize,
    pub connected_clients: usize,
    pub is_parked: bool,
    pub can_attach: bool,
    pub can_yield: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_gateway: Option<HomeLocalGatewayRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<HomeSupervisorInfo>,
}

/// Result of asking the current owner to yield the home lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeYieldOutcome {
    /// The owner retired/stopped its runtime and released `.vibex-runtime.lock`.
    Yielded,
    /// The owner has active work and `force` was false; caller should ask the
    /// user before retrying with `force = true`.
    Busy { inspection: HomeOwnerInspection },
    /// The owner refused the handover request.
    Rejected { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum HomeControlAction {
    Inspect,
    YieldHome { force: bool, requester: String },
    EnsureLocalGateway,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeControlRequest {
    schema_version: String,
    token: String,
    #[serde(flatten)]
    action: HomeControlAction,
}

impl fmt::Debug for HomeControlRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HomeControlRequest")
            .field("schema_version", &self.schema_version)
            .field("token", &"<redacted>")
            .field("action", &self.action)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeControlResponse {
    schema_version: String,
    status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inspection: Option<HomeOwnerInspection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_gateway: Option<HomeLocalGatewayRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl HomeControlResponse {
    fn ok_inspect(inspection: HomeOwnerInspection) -> Self {
        Self {
            schema_version: RUNTIME_CONTROL_SCHEMA_VERSION.to_string(),
            status: "ok".to_string(),
            inspection: Some(inspection),
            local_gateway: None,
            reason: None,
        }
    }

    fn ok_gateway(gateway: HomeLocalGatewayRecord) -> Self {
        Self {
            schema_version: RUNTIME_CONTROL_SCHEMA_VERSION.to_string(),
            status: "ok".to_string(),
            inspection: None,
            local_gateway: Some(gateway),
            reason: None,
        }
    }

    fn yielded() -> Self {
        Self {
            schema_version: RUNTIME_CONTROL_SCHEMA_VERSION.to_string(),
            status: "yielded".to_string(),
            inspection: None,
            local_gateway: None,
            reason: None,
        }
    }

    fn busy(inspection: HomeOwnerInspection) -> Self {
        Self {
            schema_version: RUNTIME_CONTROL_SCHEMA_VERSION.to_string(),
            status: "busy".to_string(),
            inspection: Some(inspection),
            local_gateway: None,
            reason: None,
        }
    }

    fn rejected(reason: impl Into<String>) -> Self {
        Self {
            schema_version: RUNTIME_CONTROL_SCHEMA_VERSION.to_string(),
            status: "rejected".to_string(),
            inspection: None,
            local_gateway: None,
            reason: Some(reason.into()),
        }
    }
}

/// Host-implemented callbacks invoked by [`HomeOwnerControlHandle`] when a
/// same-machine peer inspects or asks to take over the home.
pub trait HomeOwnerControlHooks: Send + Sync + 'static {
    fn inspect(&self) -> HomeOwnerInspection;

    /// Releases `.vibex-runtime.lock` before returning [`HomeYieldOutcome::Yielded`].
    fn request_yield(&self, force: bool, requester: String) -> HomeYieldOutcome;

    /// Ensures a loopback gateway is listening for attachment and returns its
    /// descriptor.
    fn ensure_local_gateway(&self) -> Result<HomeLocalGatewayRecord, String>;
}

/// Host registration of `<home>/.vibex-runtime-owner.json` plus its loopback
/// control listener.
pub struct HomeOwnerControlHandle {
    instance_id: String,
    record_path: PathBuf,
    record: Arc<Mutex<HomeOwnerRecord>>,
    port: u16,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl fmt::Debug for HomeOwnerControlHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HomeOwnerControlHandle")
            .field("instance_id", &self.instance_id)
            .field("record_path", &self.record_path)
            .field("port", &self.port)
            .finish()
    }
}

/// Thread-safe handle allowing a runtime or connectivity controller to update
/// the published `localGateway` descriptor without owning the control handle.
#[derive(Clone)]
pub struct HomeOwnerGatewayPublisher {
    record_path: PathBuf,
    record: Arc<Mutex<HomeOwnerRecord>>,
}

impl HomeOwnerGatewayPublisher {
    pub fn update_local_gateway(&self, gateway: Option<HomeLocalGatewayRecord>) {
        let mut guard = self
            .record
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.local_gateway == gateway {
            return;
        }
        guard.local_gateway = gateway;
        let _ = write_owner_record(&self.record_path, &guard);
    }
}

/// Construction parameters for [`HomeOwnerControlHandle::install`].
#[derive(Debug, Clone)]
pub struct HomeOwnerControlConfig {
    pub home_dir: PathBuf,
    pub owner_kind: HomeOwnerKind,
    pub application_id: String,
    pub version: String,
    pub local_gateway: Option<HomeLocalGatewayRecord>,
    pub supervisor: Option<HomeSupervisorInfo>,
}

impl HomeOwnerControlHandle {
    pub fn install(
        config: HomeOwnerControlConfig,
        hooks: Arc<dyn HomeOwnerControlHooks>,
    ) -> VibexResult<Self> {
        fs::create_dir_all(&config.home_dir).map_err(|error| {
            VibexError::storage(
                "home_owner_dir_create_failed",
                "failed to create runtime home directory for owner metadata",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| {
            VibexError::process(
                "home_owner_control_bind_failed",
                "failed to bind loopback home control listener",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let listen_addr = listener.local_addr().map_err(|error| {
            VibexError::process(
                "home_owner_control_addr_failed",
                "failed to read home control listener port",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        let port = listen_addr.port();
        let instance_id = RequestId::new().to_string();
        let token = new_control_token();
        let record_path = config.home_dir.join(RUNTIME_OWNER_FILE);
        let record = HomeOwnerRecord {
            schema_version: RUNTIME_OWNER_SCHEMA_VERSION.to_string(),
            instance_id: instance_id.clone(),
            owner_kind: config.owner_kind,
            application_id: config.application_id,
            version: config.version,
            process_id: std::process::id(),
            started_at_ms: unix_timestamp_ms(),
            local_gateway: config.local_gateway,
            control_endpoint: Some(HomeControlEndpoint {
                port,
                token: token.clone(),
            }),
            supervisor: config.supervisor,
        };
        let shared_record = Arc::new(Mutex::new(record.clone()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = Arc::clone(&shutdown);
        let worker_record = Arc::clone(&shared_record);
        let worker_path = record_path.clone();
        let worker = std::thread::Builder::new()
            .name("vibex-home-control".to_string())
            .spawn(move || {
                serve_control_loop(
                    listener,
                    listen_addr,
                    token,
                    hooks,
                    worker_record,
                    worker_path,
                    worker_shutdown,
                );
            })
            .map_err(|error| {
                VibexError::process(
                    "home_owner_control_thread_failed",
                    "failed to start home control listener thread",
                )
                .with_diagnostic("errorKind", format!("{:?}", error.kind()))
            })?;

        if let Err(error) = write_owner_record(&record_path, &record) {
            shutdown.store(true, Ordering::SeqCst);
            if wake_control_listener(listen_addr) {
                let _ = worker.join();
            }
            return Err(VibexError::storage(
                "home_owner_record_write_failed",
                "failed to publish runtime home owner metadata",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind())));
        }

        Ok(Self {
            instance_id,
            record_path,
            record: shared_record,
            port,
            shutdown,
            worker: Some(worker),
        })
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn gateway_publisher(&self) -> HomeOwnerGatewayPublisher {
        HomeOwnerGatewayPublisher {
            record_path: self.record_path.clone(),
            record: Arc::clone(&self.record),
        }
    }

    pub fn update_local_gateway(&self, gateway: Option<HomeLocalGatewayRecord>) {
        self.gateway_publisher().update_local_gateway(gateway);
    }

    pub fn snapshot(&self) -> Option<HomeOwnerRecord> {
        Some(
            self.record
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        )
    }
}

impl Drop for HomeOwnerControlHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Wake the blocking `accept()` loop cleanly so Drop never stalls on a
        // silent listener or races a worker that already flipped `shutdown`.
        let woke = wake_control_listener(SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)));
        // Only remove the record if it still belongs to this instance so we
        // never clobber a successor that already took over the home.
        let ours = read_home_owner_path(&self.record_path)
            .is_some_and(|existing| existing.instance_id == self.instance_id);
        if ours {
            let _ = fs::remove_file(&self.record_path);
        }
        if let Some(worker) = self.worker.take() {
            // Avoid deadlocking if Drop is somehow triggered from the worker thread.
            if woke && worker.thread().id() != std::thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}

/// Reads `<home>/.vibex-runtime-owner.json` without probing the home lock.
pub fn read_home_owner(home: &Path) -> Option<HomeOwnerRecord> {
    read_home_owner_path(&home.join(RUNTIME_OWNER_FILE))
}

const MAX_HOME_OWNER_STATE_FILE_BYTES: usize = 64 * 1024;

fn read_home_owner_path(path: &Path) -> Option<HomeOwnerRecord> {
    let raw = crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
        path,
        MAX_HOME_OWNER_STATE_FILE_BYTES,
    )
    .ok()?;
    let record: HomeOwnerRecord = serde_json::from_str(&raw).ok()?;
    if record.schema_version != RUNTIME_OWNER_SCHEMA_VERSION || record.instance_id.trim().is_empty()
    {
        return None;
    }
    Some(record)
}

/// Reads `<home>/.vibex-runtime-owner.json` only when `.vibex-runtime.lock` is
/// actually held, ignoring stale files left behind by crashed processes.
pub fn read_live_home_owner(home: &Path) -> Option<HomeOwnerRecord> {
    if home_lock_is_free(home) {
        return None;
    }
    read_home_owner(home)
}

/// Queries live inspection metadata from the current owner's control channel.
pub fn inspect_home_owner(home: &Path) -> VibexResult<HomeOwnerInspection> {
    let record = live_controllable_record(home)?;
    let endpoint = record.control_endpoint.as_ref().ok_or_else(|| {
        VibexError::capability(
            "home_owner_not_controllable",
            "the current runtime home owner does not expose a control channel",
        )
    })?;
    let response = send_control_request(endpoint, HomeControlAction::Inspect, CONTROL_IO_TIMEOUT)?;
    if response.status == "ok"
        && let Some(inspection) = response.inspection
    {
        return Ok(inspection);
    }
    Err(VibexError::process(
        "home_owner_inspect_rejected",
        response
            .reason
            .unwrap_or_else(|| "the current runtime home owner rejected inspection".to_string()),
    ))
}

/// Requests the current home owner to yield `.vibex-runtime.lock`.
pub fn request_home_yield(
    home: &Path,
    force: bool,
    requester: &str,
    timeout: Duration,
) -> VibexResult<HomeYieldOutcome> {
    let record = live_controllable_record(home)?;
    let endpoint = record.control_endpoint.as_ref().ok_or_else(|| {
        VibexError::capability(
            "home_owner_not_controllable",
            "the current runtime home owner does not expose a control channel",
        )
    })?;
    let io_timeout = timeout.max(DEFAULT_YIELD_IO_TIMEOUT);
    let response = send_control_request(
        endpoint,
        HomeControlAction::YieldHome {
            force,
            requester: requester.to_string(),
        },
        io_timeout,
    )?;
    match response.status.as_str() {
        "yielded" => Ok(HomeYieldOutcome::Yielded),
        "busy" => match response.inspection {
            Some(inspection) => Ok(HomeYieldOutcome::Busy { inspection }),
            None => Err(VibexError::conflict(
                "home_owner_busy",
                "the current runtime home owner is busy",
            )),
        },
        _ => Ok(HomeYieldOutcome::Rejected {
            reason: response
                .reason
                .unwrap_or_else(|| "the current runtime home owner refused to yield".to_string()),
        }),
    }
}

/// Requests the current home owner to ensure a loopback gateway is listening.
pub fn request_ensure_local_gateway(home: &Path) -> VibexResult<HomeLocalGatewayRecord> {
    let record = live_controllable_record(home)?;
    let endpoint = record.control_endpoint.as_ref().ok_or_else(|| {
        VibexError::capability(
            "home_owner_not_controllable",
            "the current runtime home owner does not expose a control channel",
        )
    })?;
    let response = send_control_request(
        endpoint,
        HomeControlAction::EnsureLocalGateway,
        CONTROL_IO_TIMEOUT,
    )?;
    if response.status == "ok"
        && let Some(gateway) = response.local_gateway
    {
        return Ok(gateway);
    }
    Err(VibexError::process(
        "home_owner_gateway_unavailable",
        response.reason.unwrap_or_else(|| {
            "the current runtime home owner could not enable a local gateway".to_string()
        }),
    ))
}

/// Polls until `<home>/.vibex-runtime.lock` is free or `timeout` elapses.
pub fn wait_for_home_lock_free(home: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if home_lock_is_free(home) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Polls until a new live owner (with a different `instance_id` when supplied)
/// holds the home lock and exposes a reachable `localGateway`.
pub fn wait_for_successor_owner(
    home: &Path,
    previous_instance_id: Option<&str>,
    timeout: Duration,
) -> Option<HomeOwnerRecord> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(record) = read_live_home_owner(home) {
            let is_new = previous_instance_id.is_none_or(|prev| record.instance_id != prev);
            if is_new
                && let Some(gateway) = &record.local_gateway
                && gateway.port > 0
                && TcpStream::connect_timeout(
                    &SocketAddr::from((Ipv4Addr::LOCALHOST, gateway.port)),
                    Duration::from_millis(250),
                )
                .is_ok()
            {
                return Some(record);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Same-machine bootstrap material minted directly from the shared WAL
/// database and runtime identity file so a local client (Desktop or TUI) can
/// attach to an already-running owner of the same `VIBEX_HOME`.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalAttachBootstrapMaterial {
    pub pairing_code: String,
    pub pinned_certificate_base64: String,
    pub server_id: String,
    pub server_identity_public_key: String,
}

impl fmt::Debug for LocalAttachBootstrapMaterial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalAttachBootstrapMaterial")
            .field("pairing_code", &"<redacted>")
            .field("pinned_certificate_base64", &"<redacted>")
            .field("server_id", &self.server_id)
            .field(
                "server_identity_public_key",
                &self.server_identity_public_key,
            )
            .finish()
    }
}

/// Mints a short-lived local `FullControl` pairing code and derives the pinned
/// TLS certificate from `<home>/relay/desktop-identity.json` without acquiring
/// `.vibex-runtime.lock`.
pub fn prepare_local_attach_bootstrap(
    home: &Path,
    database_path: &Path,
) -> VibexResult<LocalAttachBootstrapMaterial> {
    let identity = vibex_remote::RemoteIdentityStore::new(home.join("relay/desktop-identity.json"))
        .load_or_create()?;
    let pinned_certificate_base64 = vibex_remote::pinned_tls_certificate_base64(&identity)?;
    let mut connection = vibex_db::open_database(database_path)?;
    vibex_db::apply_migrations(&mut connection)?;
    let response = vibex_remote::RemoteTrustService::create_pairing_code(
        &connection,
        vibex_core::RemoteCreatePairingCodeRequest {
            permission_level: vibex_core::RemoteDevicePermissionLevel::FullControl,
            ttl_ms: Some(120_000),
        },
    )?;
    Ok(LocalAttachBootstrapMaterial {
        pairing_code: response.pairing_code,
        pinned_certificate_base64,
        server_id: identity.server_id().to_string(),
        server_identity_public_key: identity.public_key_base64().to_string(),
    })
}

/// Metadata read from `<home>/server-state.json` when a legacy `vibex-server`
/// owns the home without `.vibex-runtime-owner.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyServerState {
    pub pid: u32,
    pub port: u16,
    pub version: String,
    #[serde(default)]
    pub started_at_ms: i64,
}

fn read_legacy_server_state_path(path: &Path) -> Option<LegacyServerState> {
    let raw = crate::bounded_fs::read_regular_file_nofollow_bounded(
        path,
        MAX_HOME_OWNER_STATE_FILE_BYTES,
    )
    .ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Returns the legacy `server-state.json` metadata only when the home lock is
/// currently held and `pid` is verified to be a live `vibex-server serve`
/// process.
pub fn read_verified_legacy_server(home: &Path) -> Option<LegacyServerState> {
    if home_lock_is_free(home) {
        return None;
    }
    let state = read_legacy_server_state_path(&home.join("server-state.json"))?;
    if legacy_server_process_matches(state.pid) {
        Some(state)
    } else {
        None
    }
}

/// Gracefully stops a verified legacy `vibex-server` holding `home` via
/// `SIGTERM` and waits for `.vibex-runtime.lock` to clear.
pub fn terminate_verified_legacy_server(home: &Path, timeout: Duration) -> VibexResult<bool> {
    let Some(state) = read_verified_legacy_server(home) else {
        return Ok(false);
    };
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(state.pid as i32, libc::SIGTERM) };
        if result != 0 {
            return Err(VibexError::process(
                "legacy_server_signal_failed",
                "failed to signal the running vibex-server process",
            ));
        }
        Ok(wait_for_home_lock_free(home, timeout))
    }
    #[cfg(not(unix))]
    {
        let _ = (state, timeout);
        Ok(false)
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    pid > 0 && unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_vibex_server_executable_bytes(executable: &[u8]) -> bool {
    executable == b"vibex-server" || executable.ends_with(b"/vibex-server")
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn matches_cmdline_vibex_server(arguments: &[&[u8]]) -> bool {
    let Some(&executable) = arguments.first() else {
        return false;
    };
    if !is_vibex_server_executable_bytes(executable) {
        return false;
    }
    arguments
        .get(1)
        .is_none_or(|command| *command == b"serve".as_slice())
}

/// Parses unquoted `ps -o command=` output without splitting space-containing
/// executable paths such as `/Applications/Vibex Preview.app/Contents/MacOS/vibex-server`.
#[cfg_attr(any(target_os = "linux", not(unix)), allow(dead_code))]
fn matches_ps_vibex_server_command(command_line: &str) -> bool {
    const BINARY: &str = "vibex-server";
    let trimmed = command_line.trim();
    if trimmed.is_empty() {
        return false;
    }

    let mut search_from = 0;
    while let Some(rel_idx) = trimmed[search_from..].find(BINARY) {
        let start = search_from + rel_idx;
        let end = start + BINARY.len();
        search_from = end;

        let valid_start = start == 0 || trimmed.as_bytes()[start - 1] == b'/';
        if !valid_start {
            continue;
        }
        let rest = &trimmed[end..];
        let valid_end =
            rest.is_empty() || rest.as_bytes().first().is_some_and(u8::is_ascii_whitespace);
        if !valid_end {
            continue;
        }
        if start > 0 {
            let prefix = &trimmed[..start];
            let has_separate_abs_arg = prefix
                .as_bytes()
                .windows(2)
                .any(|window| window[0].is_ascii_whitespace() && window[1] == b'/');
            if has_separate_abs_arg {
                return false;
            }
        }
        return rest
            .split_ascii_whitespace()
            .next()
            .is_none_or(|argument| argument == "serve");
    }
    false
}

#[cfg(target_os = "linux")]
fn legacy_server_process_matches(pid: u32) -> bool {
    if !process_is_alive(pid) {
        return false;
    }
    let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    let arguments = raw
        .split(|byte| *byte == 0)
        .filter(|argument| !argument.is_empty())
        .collect::<Vec<_>>();
    matches_cmdline_vibex_server(&arguments)
}

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
const LEGACY_PS_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
const LEGACY_PS_PROBE_MAX_STDOUT_BYTES: usize = 64 * 1024;
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
const LEGACY_PS_PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn run_bounded_ps_probe_command(
    mut command: std::process::Command,
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Option<String> {
    use std::process::Stdio;

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let Ok(reader) = std::thread::Builder::new()
        .name("vibex-home-ps-probe".to_string())
        .spawn(move || {
            let mut captured = Vec::new();
            let mut limited = stdout.take(max_stdout_bytes as u64);
            let _ = limited.read_to_end(&mut captured);
            let mut remaining = limited.into_inner();
            let _ = io::copy(&mut remaining, &mut io::sink());
            captured
        })
    else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                let sleep_for = deadline
                    .saturating_duration_since(now)
                    .min(LEGACY_PS_PROBE_POLL_INTERVAL);
                std::thread::sleep(sleep_for);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let status = status?;
    if !status.success() {
        let _ = reader.join();
        return None;
    }
    let captured = reader.join().ok()?;
    Some(String::from_utf8_lossy(&captured).into_owned())
}

#[cfg(all(unix, not(target_os = "linux")))]
fn legacy_server_process_matches(pid: u32) -> bool {
    if !process_is_alive(pid) {
        return false;
    }
    let mut command = std::process::Command::new("ps");
    command.args(["-p", &pid.to_string(), "-o", "command="]);
    let Some(command) = run_bounded_ps_probe_command(
        command,
        LEGACY_PS_PROBE_TIMEOUT,
        LEGACY_PS_PROBE_MAX_STDOUT_BYTES,
    ) else {
        return false;
    };
    matches_ps_vibex_server_command(&command)
}

#[cfg(not(unix))]
fn legacy_server_process_matches(_pid: u32) -> bool {
    false
}

fn live_controllable_record(home: &Path) -> VibexResult<HomeOwnerRecord> {
    if home_lock_is_free(home) {
        return Err(VibexError::conflict(
            "home_owner_not_running",
            "no runtime currently holds this Vibex home",
        ));
    }
    read_home_owner(home).ok_or_else(|| {
        VibexError::capability(
            "home_owner_metadata_missing",
            "the runtime holding this home predates cooperative ownership control",
        )
    })
}

fn send_control_request(
    endpoint: &HomeControlEndpoint,
    action: HomeControlAction,
    timeout: Duration,
) -> VibexResult<HomeControlResponse> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, CONTROL_IO_TIMEOUT).map_err(|error| {
        VibexError::process(
            "home_owner_control_unreachable",
            "could not reach the current runtime home owner's control channel",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(CONTROL_IO_TIMEOUT));
    let request = HomeControlRequest {
        schema_version: RUNTIME_CONTROL_SCHEMA_VERSION.to_string(),
        token: endpoint.token.clone(),
        action,
    };
    serde_json::to_writer(&mut stream, &request)
        .and_then(|_| stream.write_all(b"\n").map_err(serde_json::Error::io))
        .and_then(|_| stream.flush().map_err(serde_json::Error::io))
        .map_err(|_| {
            VibexError::process(
                "home_owner_control_write_failed",
                "failed to send request to the runtime home owner",
            )
        })?;
    let mut reader = BufReader::new(stream);
    let line = read_bounded_line(&mut reader).map_err(|error| {
        VibexError::process(
            "home_owner_control_read_failed",
            "did not receive a response from the runtime home owner",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })?;
    let response: HomeControlResponse = serde_json::from_str(&line).map_err(|_| {
        VibexError::process(
            "home_owner_control_invalid_response",
            "the runtime home owner returned a malformed control response",
        )
    })?;
    if response.schema_version != RUNTIME_CONTROL_SCHEMA_VERSION {
        return Err(VibexError::process(
            "home_owner_control_schema_mismatch",
            "the runtime home owner returned an unsupported control schema",
        ));
    }
    Ok(response)
}

fn wake_control_listener(addr: SocketAddr) -> bool {
    match TcpStream::connect_timeout(&addr, CONTROL_WAKE_TIMEOUT) {
        Ok(stream) => {
            drop(stream);
            true
        }
        Err(error) => matches!(
            error.kind(),
            io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::BrokenPipe
        ),
    }
}

struct ControlClientSlotGuard {
    active: Arc<AtomicUsize>,
}

impl ControlClientSlotGuard {
    fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                if current < MAX_CONCURRENT_CONTROL_CLIENTS {
                    current.checked_add(1)
                } else {
                    None
                }
            })
            .ok()
            .map(|_| Self {
                active: Arc::clone(active),
            })
    }
}

impl Drop for ControlClientSlotGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Tracks authorized control requests currently executing hooks or flushing
/// their JSON response, excluding idle sockets waiting on initial request bytes.
/// That lets `serve_control_loop` flush an in-flight `YieldHome` response on
/// shutdown without stalling on idle local TCP peers.
#[derive(Default)]
struct InFlightControlResponses {
    count: Mutex<usize>,
    cvar: Condvar,
}

impl InFlightControlResponses {
    fn enter(self: &Arc<Self>) -> InFlightControlGuard {
        let mut count = self
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *count += 1;
        InFlightControlGuard {
            tracker: Arc::clone(self),
        }
    }

    fn wait_until_empty(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut count = self
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *count > 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next_count, wait_result) = self
                .cvar
                .wait_timeout(count, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            count = next_count;
            if wait_result.timed_out() {
                break;
            }
        }
    }
}

struct InFlightControlGuard {
    tracker: Arc<InFlightControlResponses>,
}

impl Drop for InFlightControlGuard {
    fn drop(&mut self) {
        let mut count = self
            .tracker
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.tracker.cvar.notify_all();
        }
    }
}

fn serve_control_loop(
    listener: TcpListener,
    listen_addr: SocketAddr,
    token: String,
    hooks: Arc<dyn HomeOwnerControlHooks>,
    record: Arc<Mutex<HomeOwnerRecord>>,
    record_path: PathBuf,
    shutdown: Arc<AtomicBool>,
) {
    let active_clients = Arc::new(AtomicUsize::new(0));
    let in_flight = Arc::new(InFlightControlResponses::default());

    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        let Some(slot) = ControlClientSlotGuard::try_acquire(&active_clients) else {
            drop(stream);
            continue;
        };
        let token = token.clone();
        let hooks = Arc::clone(&hooks);
        let record = Arc::clone(&record);
        let record_path = record_path.clone();
        let shutdown_for_worker = Arc::clone(&shutdown);
        let in_flight_for_worker = Arc::clone(&in_flight);
        let _ = std::thread::Builder::new()
            .name("vibex-home-control-client".to_string())
            .spawn(move || {
                let _slot = slot;
                let should_continue = serve_control_connection(
                    stream,
                    &token,
                    &hooks,
                    &record,
                    &record_path,
                    &in_flight_for_worker,
                );
                if !should_continue {
                    shutdown_for_worker.store(true, Ordering::SeqCst);
                    let _ = wake_control_listener(listen_addr);
                }
            });
    }

    drop(listener);
    in_flight.wait_until_empty(CONTROL_IO_TIMEOUT);
}

fn serve_control_connection(
    mut stream: TcpStream,
    expected_token: &str,
    hooks: &Arc<dyn HomeOwnerControlHooks>,
    record: &Arc<Mutex<HomeOwnerRecord>>,
    record_path: &Path,
    in_flight: &Arc<InFlightControlResponses>,
) -> bool {
    let _ = stream.set_read_timeout(Some(CONTROL_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONTROL_IO_TIMEOUT));
    let Some(request) = read_control_request(&stream) else {
        let _ = write_control_response(&mut stream, &HomeControlResponse::rejected("malformed"));
        return true;
    };
    if request.schema_version != RUNTIME_CONTROL_SCHEMA_VERSION
        || !constant_time_eq(&request.token, expected_token)
    {
        let _ = write_control_response(&mut stream, &HomeControlResponse::rejected("unauthorized"));
        return true;
    }

    let _in_flight_guard = in_flight.enter();
    match request.action {
        HomeControlAction::Inspect => {
            let mut inspection = hooks.inspect();
            if inspection.instance_id.is_empty() {
                let guard = record
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inspection.instance_id = guard.instance_id.clone();
            }
            let _ =
                write_control_response(&mut stream, &HomeControlResponse::ok_inspect(inspection));
            true
        }
        HomeControlAction::EnsureLocalGateway => match hooks.ensure_local_gateway() {
            Ok(gateway) => {
                {
                    let mut guard = record
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.local_gateway = Some(gateway.clone());
                    let _ = write_owner_record(record_path, &guard);
                }
                let _ =
                    write_control_response(&mut stream, &HomeControlResponse::ok_gateway(gateway));
                true
            }
            Err(reason) => {
                let _ = write_control_response(&mut stream, &HomeControlResponse::rejected(reason));
                true
            }
        },
        HomeControlAction::YieldHome { force, requester } => {
            let _ = stream.set_write_timeout(Some(DEFAULT_YIELD_IO_TIMEOUT));
            match hooks.request_yield(force, requester) {
                HomeYieldOutcome::Yielded => {
                    let _ = write_control_response(&mut stream, &HomeControlResponse::yielded());
                    false
                }
                HomeYieldOutcome::Busy { mut inspection } => {
                    if inspection.instance_id.is_empty() {
                        let guard = record
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inspection.instance_id = guard.instance_id.clone();
                    }
                    let _ =
                        write_control_response(&mut stream, &HomeControlResponse::busy(inspection));
                    true
                }
                HomeYieldOutcome::Rejected { reason } => {
                    let _ =
                        write_control_response(&mut stream, &HomeControlResponse::rejected(reason));
                    true
                }
            }
        }
    }
}

fn read_control_request(stream: &TcpStream) -> Option<HomeControlRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let line = read_bounded_line(&mut reader).ok()?;
    serde_json::from_str(&line).ok()
}

fn read_bounded_line(reader: &mut BufReader<TcpStream>) -> io::Result<String> {
    let mut line = String::new();
    let read = reader.take(MAX_CONTROL_LINE_BYTES).read_line(&mut line)?;
    if read == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(line)
}

fn write_control_response(
    stream: &mut TcpStream,
    response: &HomeControlResponse,
) -> io::Result<()> {
    serde_json::to_writer(&mut *stream, response).map_err(io::Error::other)?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn constant_time_eq(candidate: &str, expected: &str) -> bool {
    candidate.len() == expected.len()
        && candidate
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn new_control_token() -> String {
    format!("{}-{}", RequestId::new(), RequestId::new())
}

fn write_owner_record(path: &Path, record: &HomeOwnerRecord) -> io::Result<()> {
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    let (temporary, mut file) = create_unique_private_temp(path)?;
    let write_result = file
        .write_all(&bytes)
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = replace_file(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Some(parent) = path.parent() {
        let _ = File::open(parent).and_then(|directory| directory.sync_all());
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(target_os = "windows")]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::remove_file(destination) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(source, destination)
}

fn create_unique_private_temp(path: &Path) -> io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .unwrap_or(Cow::Borrowed(RUNTIME_OWNER_FILE));
    let prefix = if file_name.starts_with('.') {
        file_name.into_owned()
    } else {
        format!(".{file_name}")
    };

    for _ in 0..64 {
        let seq = OWNER_RECORD_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!("{prefix}.tmp.{pid}.{seq}"));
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
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary runtime owner file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home_lock::DesktopHomeLock;

    struct FakeHooks {
        busy: AtomicBool,
        lock: Mutex<Option<DesktopHomeLock>>,
        gateway: Mutex<Option<HomeLocalGatewayRecord>>,
        yielded_requester: Mutex<Option<String>>,
    }

    impl FakeHooks {
        fn new(lock: DesktopHomeLock, busy: bool) -> Self {
            Self {
                busy: AtomicBool::new(busy),
                lock: Mutex::new(Some(lock)),
                gateway: Mutex::new(Some(HomeLocalGatewayRecord {
                    endpoint: "https://127.0.0.1:1429".to_string(),
                    port: 1429,
                    tls_mode: "pinned_certificate".to_string(),
                    pinned_certificate: true,
                })),
                yielded_requester: Mutex::new(None),
            }
        }
    }

    impl HomeOwnerControlHooks for FakeHooks {
        fn inspect(&self) -> HomeOwnerInspection {
            let busy = self.busy.load(Ordering::SeqCst);
            HomeOwnerInspection {
                instance_id: "inst-test".to_string(),
                owner_kind: HomeOwnerKind::Desktop,
                application_id: "dev.vibex.desktop.test".to_string(),
                version: "0.1.14".to_string(),
                process_id: std::process::id(),
                active_agent_turns: usize::from(busy),
                active_terminals: 2,
                connected_clients: 1,
                is_parked: false,
                can_attach: true,
                can_yield: true,
                local_gateway: self.gateway.lock().unwrap().clone(),
                supervisor: None,
            }
        }

        fn request_yield(&self, force: bool, requester: String) -> HomeYieldOutcome {
            if !force && self.busy.load(Ordering::SeqCst) {
                return HomeYieldOutcome::Busy {
                    inspection: self.inspect(),
                };
            }
            *self.yielded_requester.lock().unwrap() = Some(requester);
            // Release the home lock before replying Yielded.
            self.lock.lock().unwrap().take();
            HomeYieldOutcome::Yielded
        }

        fn ensure_local_gateway(&self) -> Result<HomeLocalGatewayRecord, String> {
            let gw = HomeLocalGatewayRecord {
                endpoint: "https://127.0.0.1:41429".to_string(),
                port: 41429,
                tls_mode: "pinned_certificate".to_string(),
                pinned_certificate: true,
            };
            *self.gateway.lock().unwrap() = Some(gw.clone());
            Ok(gw)
        }
    }

    #[test]
    fn owner_record_is_private_redacts_token_and_answers_inspect_and_yield() {
        let dir = tempfile::tempdir().unwrap();
        let lock = DesktopHomeLock::acquire(dir.path(), "dev.vibex.desktop.test").unwrap();
        let hooks = Arc::new(FakeHooks::new(lock, true));
        let handle = HomeOwnerControlHandle::install(
            HomeOwnerControlConfig {
                home_dir: dir.path().to_path_buf(),
                owner_kind: HomeOwnerKind::Desktop,
                application_id: "dev.vibex.desktop.test".to_string(),
                version: "0.1.14".to_string(),
                local_gateway: Some(HomeLocalGatewayRecord {
                    endpoint: "https://127.0.0.1:1429".to_string(),
                    port: 1429,
                    tls_mode: "pinned_certificate".to_string(),
                    pinned_certificate: true,
                }),
                supervisor: None,
            },
            hooks.clone(),
        )
        .unwrap();

        let record = read_live_home_owner(dir.path()).expect("live owner record");
        let debug = format!("{record:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(&record.control_endpoint.as_ref().unwrap().token));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(dir.path().join(RUNTIME_OWNER_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let inspected = inspect_home_owner(dir.path()).unwrap();
        assert_eq!(inspected.owner_kind, HomeOwnerKind::Desktop);
        assert_eq!(inspected.active_agent_turns, 1);
        assert_eq!(inspected.active_terminals, 2);

        // Without force, a busy owner returns Busy rather than dropping the lock.
        let outcome =
            request_home_yield(dir.path(), false, "ssh-remote", Duration::from_secs(2)).unwrap();
        assert!(matches!(outcome, HomeYieldOutcome::Busy { .. }));
        assert!(!home_lock_is_free(dir.path()));

        // Ensuring local gateway updates the record on disk.
        let gw = request_ensure_local_gateway(dir.path()).unwrap();
        assert_eq!(gw.port, 41429);
        assert_eq!(
            read_live_home_owner(dir.path())
                .unwrap()
                .local_gateway
                .unwrap()
                .port,
            41429
        );

        // With force, the owner drops the lock and returns Yielded.
        let outcome =
            request_home_yield(dir.path(), true, "ssh-remote", Duration::from_secs(2)).unwrap();
        assert_eq!(outcome, HomeYieldOutcome::Yielded);
        assert!(home_lock_is_free(dir.path()));
        assert_eq!(
            hooks.yielded_requester.lock().unwrap().as_deref(),
            Some("ssh-remote")
        );

        drop(handle);
        assert!(!dir.path().join(RUNTIME_OWNER_FILE).exists());
    }

    #[test]
    fn unauthorized_control_request_is_rejected_and_stale_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let lock = DesktopHomeLock::acquire(dir.path(), "dev.vibex.desktop.test").unwrap();
        let hooks = Arc::new(FakeHooks::new(lock, false));
        let handle = HomeOwnerControlHandle::install(
            HomeOwnerControlConfig {
                home_dir: dir.path().to_path_buf(),
                owner_kind: HomeOwnerKind::Server,
                application_id: "dev.vibex.server".to_string(),
                version: "0.1.14".to_string(),
                local_gateway: None,
                supervisor: None,
            },
            hooks.clone(),
        )
        .unwrap();

        let record = read_live_home_owner(dir.path()).unwrap();
        let mut wrong = record.control_endpoint.clone().unwrap();
        wrong.token = "definitely-not-the-token".to_string();
        let response = send_control_request(
            &wrong,
            HomeControlAction::YieldHome {
                force: true,
                requester: "intruder".to_string(),
            },
            CONTROL_IO_TIMEOUT,
        )
        .unwrap();
        assert_eq!(response.status, "rejected");
        assert!(!home_lock_is_free(dir.path()));

        // Drop the lock without dropping the file: read_live_home_owner must ignore it.
        hooks.lock.lock().unwrap().take();
        assert!(home_lock_is_free(dir.path()));
        assert!(read_live_home_owner(dir.path()).is_none());
        drop(handle);
    }

    #[test]
    fn wait_for_successor_detects_new_owner_with_listening_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let _lock = DesktopHomeLock::acquire(dir.path(), "dev.vibex.server").unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let gw_port = listener.local_addr().unwrap().port();
        let record = HomeOwnerRecord {
            schema_version: RUNTIME_OWNER_SCHEMA_VERSION.to_string(),
            instance_id: "successor-1".to_string(),
            owner_kind: HomeOwnerKind::Server,
            application_id: "dev.vibex.server".to_string(),
            version: "0.1.14".to_string(),
            process_id: std::process::id(),
            started_at_ms: unix_timestamp_ms(),
            local_gateway: Some(HomeLocalGatewayRecord {
                endpoint: format!("https://127.0.0.1:{gw_port}"),
                port: gw_port,
                tls_mode: "pinned_certificate".to_string(),
                pinned_certificate: true,
            }),
            control_endpoint: None,
            supervisor: None,
        };
        write_owner_record(&dir.path().join(RUNTIME_OWNER_FILE), &record).unwrap();

        let found =
            wait_for_successor_owner(dir.path(), Some("previous-0"), Duration::from_secs(2))
                .expect("successor should be detected");
        assert_eq!(found.instance_id, "successor-1");
        assert_eq!(found.local_gateway.unwrap().port, gw_port);
        drop(listener);
    }

    #[test]
    fn legacy_server_process_matching_enforces_boundaries_and_spaces() {
        assert!(is_vibex_server_executable_bytes(b"vibex-server"));
        assert!(is_vibex_server_executable_bytes(b"/usr/bin/vibex-server"));
        assert!(is_vibex_server_executable_bytes(
            b"/Applications/Vibex Preview.app/Contents/MacOS/vibex-server"
        ));
        assert!(!is_vibex_server_executable_bytes(b"fake-vibex-server"));
        assert!(!is_vibex_server_executable_bytes(
            b"/usr/local/bin/fake-vibex-server"
        ));
        assert!(!is_vibex_server_executable_bytes(b"my_vibex-server"));
        assert!(!is_vibex_server_executable_bytes(
            b"/opt/vibex-server-helper"
        ));

        assert!(matches_cmdline_vibex_server(&[b"vibex-server".as_slice()]));
        assert!(matches_cmdline_vibex_server(&[
            b"/Applications/Vibex Preview.app/Contents/MacOS/vibex-server".as_slice(),
            b"serve".as_slice(),
            b"--no-pairing".as_slice(),
        ]));
        assert!(!matches_cmdline_vibex_server(&[
            b"/usr/bin/fake-vibex-server".as_slice(),
            b"serve".as_slice(),
        ]));
        assert!(!matches_cmdline_vibex_server(&[
            b"/opt/vibex-server".as_slice(),
            b"status".as_slice(),
        ]));

        assert!(matches_ps_vibex_server_command("vibex-server"));
        assert!(matches_ps_vibex_server_command("vibex-server serve"));
        assert!(matches_ps_vibex_server_command(
            "vibex-server serve --no-pairing"
        ));
        assert!(matches_ps_vibex_server_command(
            "/Applications/Vibex Preview.app/Contents/MacOS/vibex-server"
        ));
        assert!(matches_ps_vibex_server_command(
            "  /Users/Alice Smith/bin/vibex-server serve\n"
        ));
        assert!(matches_ps_vibex_server_command(
            "/opt/vibex-server/bin/vibex-server serve"
        ));
        assert!(!matches_ps_vibex_server_command(""));
        assert!(!matches_ps_vibex_server_command("fake-vibex-server"));
        assert!(!matches_ps_vibex_server_command(
            "/usr/local/bin/fake-vibex-server serve"
        ));
        assert!(!matches_ps_vibex_server_command("my_vibex-server serve"));
        assert!(!matches_ps_vibex_server_command(
            "/Applications/Vibex Preview.app/Contents/MacOS/vibex-server-helper serve"
        ));
        assert!(!matches_ps_vibex_server_command(
            "/Users/Alice Smith/bin/vibex-server status"
        ));
        assert!(!matches_ps_vibex_server_command("cat /opt/vibex-server"));
        assert!(!matches_ps_vibex_server_command(
            "/bin/sh -c /opt/vibex-server serve"
        ));
        assert!(!matches_ps_vibex_server_command(
            "/opt/vibex-server --config /etc/vibex-server"
        ));
    }

    #[test]
    fn idle_local_sockets_do_not_head_of_line_block_inspect_or_yield() {
        let dir = tempfile::tempdir().unwrap();
        let lock = DesktopHomeLock::acquire(dir.path(), "dev.vibex.desktop.test").unwrap();
        let hooks = Arc::new(FakeHooks::new(lock, false));
        let handle = HomeOwnerControlHandle::install(
            HomeOwnerControlConfig {
                home_dir: dir.path().to_path_buf(),
                owner_kind: HomeOwnerKind::Desktop,
                application_id: "dev.vibex.desktop.test".to_string(),
                version: "0.2.0".to_string(),
                local_gateway: None,
                supervisor: None,
            },
            hooks.clone(),
        )
        .unwrap();

        let record = read_live_home_owner(dir.path()).expect("live owner record");
        let port = record.control_endpoint.as_ref().unwrap().port;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

        // Hold multiple idle sockets open without sending a newline.
        let idle_sockets = (0..3)
            .map(|_| TcpStream::connect_timeout(&addr, Duration::from_secs(1)).unwrap())
            .collect::<Vec<_>>();

        let inspect_started = Instant::now();
        let inspected = inspect_home_owner(dir.path()).expect("inspect should not be blocked");
        assert_eq!(inspected.owner_kind, HomeOwnerKind::Desktop);
        assert!(
            inspect_started.elapsed() < Duration::from_secs(1),
            "Inspect was head-of-line-blocked by idle sockets: {:?}",
            inspect_started.elapsed()
        );

        let yield_started = Instant::now();
        let outcome =
            request_home_yield(dir.path(), true, "concurrent-peer", Duration::from_secs(2))
                .expect("yield should not be blocked");
        assert_eq!(outcome, HomeYieldOutcome::Yielded);
        assert!(
            yield_started.elapsed() < Duration::from_secs(1),
            "YieldHome was head-of-line-blocked by idle sockets: {:?}",
            yield_started.elapsed()
        );

        // YieldHome should wake and stop the accept loop promptly even before Drop.
        let close_deadline = Instant::now() + Duration::from_secs(1);
        let mut closed = false;
        while Instant::now() < close_deadline {
            if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_err() {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            closed,
            "control listener did not shut down promptly after YieldHome"
        );

        let drop_started = Instant::now();
        drop(handle);
        assert!(
            drop_started.elapsed() < Duration::from_secs(1),
            "dropping control handle stalled on idle sockets: {:?}",
            drop_started.elapsed()
        );
        drop(idle_sockets);
    }

    #[test]
    fn write_owner_record_uses_private_unique_temp_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RUNTIME_OWNER_FILE);
        let mut record = HomeOwnerRecord {
            schema_version: RUNTIME_OWNER_SCHEMA_VERSION.to_string(),
            instance_id: "owner-1".to_string(),
            owner_kind: HomeOwnerKind::Desktop,
            application_id: "dev.vibex.desktop.test".to_string(),
            version: "0.2.0".to_string(),
            process_id: std::process::id(),
            started_at_ms: unix_timestamp_ms(),
            local_gateway: None,
            control_endpoint: None,
            supervisor: None,
        };

        write_owner_record(&path, &record).unwrap();
        record.instance_id = "owner-2".to_string();
        write_owner_record(&path, &record).unwrap();

        let reloaded = read_home_owner_path(&path).expect("owner record should reload");
        assert_eq!(reloaded.instance_id, "owner-2");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let has_tmp_after_success = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !has_tmp_after_success,
            "successful write_owner_record must leave zero .tmp files"
        );

        // Writing onto an existing directory forces rename failure; temp file must be removed.
        let dir_target = dir.path().join("cannot-replace-dir");
        fs::create_dir_all(&dir_target).unwrap();
        assert!(write_owner_record(&dir_target, &record).is_err());

        let has_tmp_after_error = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !has_tmp_after_error,
            "failed write_owner_record must clean up its unique .tmp file"
        );
    }

    #[test]
    fn owner_and_legacy_server_readers_reject_symlinks_directories_and_oversize_files() {
        let dir = tempfile::tempdir().unwrap();
        let owner_path = dir.path().join(RUNTIME_OWNER_FILE);
        let legacy_path = dir.path().join("server-state.json");

        // Directories rejected.
        fs::create_dir_all(&owner_path).unwrap();
        fs::create_dir_all(&legacy_path).unwrap();
        assert!(read_home_owner_path(&owner_path).is_none());
        assert!(read_legacy_server_state_path(&legacy_path).is_none());
        fs::remove_dir_all(&owner_path).unwrap();
        fs::remove_dir_all(&legacy_path).unwrap();

        // Oversize files (> MAX_HOME_OWNER_STATE_FILE_BYTES) rejected.
        let valid_owner = HomeOwnerRecord {
            schema_version: RUNTIME_OWNER_SCHEMA_VERSION.to_string(),
            instance_id: "inst-ok".to_string(),
            owner_kind: HomeOwnerKind::Desktop,
            application_id: "dev.vibex.desktop.test".to_string(),
            version: "0.2.0".to_string(),
            process_id: std::process::id(),
            started_at_ms: 1,
            local_gateway: None,
            control_endpoint: None,
            supervisor: None,
        };
        let mut huge_owner = serde_json::to_string(&valid_owner).unwrap();
        huge_owner.push_str(&" ".repeat(MAX_HOME_OWNER_STATE_FILE_BYTES + 16));
        fs::write(&owner_path, huge_owner).unwrap();
        assert!(read_home_owner_path(&owner_path).is_none());
        fs::remove_file(&owner_path).unwrap();

        let valid_legacy = LegacyServerState {
            pid: std::process::id(),
            port: 1234,
            version: "0.2.0".to_string(),
            started_at_ms: 1,
        };
        let mut huge_legacy = serde_json::to_string(&valid_legacy).unwrap();
        huge_legacy.push_str(&" ".repeat(MAX_HOME_OWNER_STATE_FILE_BYTES + 16));
        fs::write(&legacy_path, huge_legacy).unwrap();
        assert!(read_legacy_server_state_path(&legacy_path).is_none());
        fs::remove_file(&legacy_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let real_owner = dir.path().join("real-owner.json");
            fs::write(&real_owner, serde_json::to_vec(&valid_owner).unwrap()).unwrap();
            symlink(&real_owner, &owner_path).unwrap();
            assert!(
                read_home_owner_path(&owner_path).is_none(),
                "symlinked owner record must be rejected via O_NOFOLLOW"
            );

            let real_legacy = dir.path().join("real-server-state.json");
            fs::write(&real_legacy, serde_json::to_vec(&valid_legacy).unwrap()).unwrap();
            symlink(&real_legacy, &legacy_path).unwrap();
            assert!(
                read_legacy_server_state_path(&legacy_path).is_none(),
                "symlinked server-state.json must be rejected via O_NOFOLLOW"
            );
        }
    }

    #[test]
    fn home_owner_recovers_from_poisoned_record_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let lock = DesktopHomeLock::acquire(dir.path(), "dev.vibex.desktop.test").unwrap();
        let hooks = Arc::new(FakeHooks::new(lock, false));
        let handle = HomeOwnerControlHandle::install(
            HomeOwnerControlConfig {
                home_dir: dir.path().to_path_buf(),
                owner_kind: HomeOwnerKind::Desktop,
                application_id: "dev.vibex.desktop.test".to_string(),
                version: "0.2.0".to_string(),
                local_gateway: None,
                supervisor: None,
            },
            hooks,
        )
        .unwrap();

        let _ = std::thread::spawn({
            let record = Arc::clone(&handle.record);
            move || {
                let _guard = record.lock().unwrap();
                panic!("intentional home_owner record poison");
            }
        })
        .join();
        assert!(handle.record.is_poisoned());

        let snapshot = handle
            .snapshot()
            .expect("snapshot must recover from poisoned record mutex");
        assert_eq!(snapshot.instance_id, handle.instance_id());

        let updated_gw = HomeLocalGatewayRecord {
            endpoint: "https://127.0.0.1:45678".to_string(),
            port: 45678,
            tls_mode: "pinned_certificate".to_string(),
            pinned_certificate: true,
        };
        handle
            .gateway_publisher()
            .update_local_gateway(Some(updated_gw.clone()));
        assert_eq!(
            handle.snapshot().and_then(|rec| rec.local_gateway),
            Some(updated_gw.clone())
        );
        assert_eq!(
            read_live_home_owner(dir.path()).and_then(|rec| rec.local_gateway),
            Some(updated_gw)
        );
        drop(handle);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_ps_probe_command_caps_stdout_and_kills_hung_child() {
        let mut ok_cmd = std::process::Command::new("/bin/sh");
        ok_cmd.args(["-c", "printf '/usr/local/bin/vibex-server serve\\n'"]);
        let out = run_bounded_ps_probe_command(
            ok_cmd,
            LEGACY_PS_PROBE_TIMEOUT,
            LEGACY_PS_PROBE_MAX_STDOUT_BYTES,
        )
        .expect("bounded probe should capture normal output");
        assert!(matches_ps_vibex_server_command(&out));

        let mut fail_cmd = std::process::Command::new("/bin/sh");
        fail_cmd.args(["-c", "exit 1"]);
        assert!(
            run_bounded_ps_probe_command(
                fail_cmd,
                LEGACY_PS_PROBE_TIMEOUT,
                LEGACY_PS_PROBE_MAX_STDOUT_BYTES,
            )
            .is_none()
        );

        let mut noisy_cmd = std::process::Command::new("/bin/sh");
        noisy_cmd.args([
            "-c",
            "dd if=/dev/zero bs=4096 count=32 2>/dev/null | tr '\\0' 'x'",
        ]);
        let capped = run_bounded_ps_probe_command(
            noisy_cmd,
            LEGACY_PS_PROBE_TIMEOUT,
            LEGACY_PS_PROBE_MAX_STDOUT_BYTES,
        )
        .expect("noisy output must drain without hanging");
        assert_eq!(capped.len(), LEGACY_PS_PROBE_MAX_STDOUT_BYTES);

        let mut hung_cmd = std::process::Command::new("/bin/sh");
        hung_cmd.args(["-c", "sleep 30"]);
        let started = Instant::now();
        assert!(
            run_bounded_ps_probe_command(
                hung_cmd,
                Duration::from_millis(150),
                LEGACY_PS_PROBE_MAX_STDOUT_BYTES,
            )
            .is_none()
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "hung probe must be killed and reaped promptly: {:?}",
            started.elapsed()
        );
    }
}
