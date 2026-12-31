use std::error::Error;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::signal;
use vibex_core::{
    RemoteCreatePairingCodeRequest, RemoteDevicePermissionLevel, RemotePairingCodeLink, VibexError,
    unix_timestamp_ms,
};
use vibex_db::{apply_migrations, open_database};
use vibex_desktop_runtime::{
    DESKTOP_RUNTIME_LOCK_FILE, DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade,
    HomeLocalGatewayRecord, HomeOwnerControlConfig, HomeOwnerControlHandle, HomeOwnerControlHooks,
    HomeOwnerInspection, HomeOwnerKind, HomeRuntimeActivity, HomeSupervisorInfo, HomeYieldOutcome,
    home_lock_is_free, inspect_home_owner, read_live_home_owner, request_ensure_local_gateway,
    request_home_yield, wait_for_home_lock_free,
};
use vibex_remote::{RemoteIdentity, RemoteIdentityStore, RemoteTrustService};

mod im_cli;
mod operator_cli;
mod peer_cli;
mod peer_pool;
mod plugin_tools;
mod webhook;
mod worker;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SERVER_STATE_FILE: &str = "server-state.json";
const SERVER_STATE_MAX_BYTES: u64 = 64 * 1024;
const PAIRING_SCHEMA_VERSION: &str = "vibex-server-pairing.v1";
const STATUS_SCHEMA_VERSION: &str = "vibex-server-status.v1";
const HOME_INSPECT_SCHEMA_VERSION: &str = "vibex-home-inspect.v1";
const HOME_YIELD_SCHEMA_VERSION: &str = "vibex-home-yield.v1";
const HOME_GATEWAY_SCHEMA_VERSION: &str = "vibex-home-gateway.v1";
const DEFAULT_HOME_YIELD_TIMEOUT_MS: u64 = 15_000;

/// Global allocator for Rust heap allocations in the headless server runtime.
///
/// `vibex-server` hosts the same multi-threaded `DesktopRuntime` (Tokio async
/// and blocking pools, SQLite decoders, Remote v2 gateway) as the desktop app;
/// `mimalloc` (built with `no_thp` on Linux so 2 MiB transparent huge pages do
/// not pin sparse allocations in RSS and minimal purge size stays at 4 KiB)
/// returns freed pages to the OS promptly instead of retaining fragmented glibc
/// per-thread arenas.
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn configure_allocator() {
    // SAFETY: `mallopt` is called before spawning threads; `M_ARENA_MAX` bounds
    // residual C-library (`libsqlite3`) arenas on glibc.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn configure_allocator() {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerState {
    pid: u32,
    port: u16,
    version: String,
    started_at_ms: i64,
}

/// Owns `<home>/server-state.json` for the lifetime of one `serve` process.
/// A crash leaves the file behind on purpose: `status` can then report a stale
/// pid instead of pretending nothing happened, and `stop` can refuse to signal
/// a pid it cannot verify.
struct ServerStateGuard {
    path: PathBuf,
    pid: u32,
}

static SERVER_STATE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(crate) enum BoundedReadError {
    NotFound,
    NotRegularFile,
    TooLarge,
    Io(std::io::Error),
}

/// Opens `path` once without following symlinks on Unix (`O_NOFOLLOW | O_NONBLOCK`),
/// verifies the opened descriptor is a regular file within `max_bytes`, and reads at
/// most `max_bytes + 1` bytes so oversized or non-regular files are rejected without
/// unbounded allocation.
pub(crate) fn read_regular_file_bounded(
    path: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, BoundedReadError> {
    use std::io::Read as _;

    #[cfg(not(unix))]
    {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
                return Err(BoundedReadError::NotRegularFile);
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(BoundedReadError::NotFound);
            }
            Err(error) => return Err(BoundedReadError::Io(error)),
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(BoundedReadError::NotFound);
        }
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(BoundedReadError::NotRegularFile);
        }
        Err(error) => return Err(BoundedReadError::Io(error)),
    };
    let metadata = file.metadata().map_err(BoundedReadError::Io)?;
    if !metadata.is_file() {
        return Err(BoundedReadError::NotRegularFile);
    }
    if metadata.len() > max_bytes {
        return Err(BoundedReadError::TooLarge);
    }
    let mut raw = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(BoundedReadError::Io)?;
    if raw.len() as u64 > max_bytes {
        return Err(BoundedReadError::TooLarge);
    }
    Ok(raw)
}

fn rename_server_state_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::AlreadyExists | ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_server_state_atomic(path: &Path, encoded: &[u8]) -> Result<(), VibexError> {
    write_server_state_atomic_with_counter(path, encoded, &SERVER_STATE_TMP_SEQ)
}

fn write_server_state_atomic_with_counter(
    path: &Path,
    encoded: &[u8],
    tmp_seq: &AtomicU64,
) -> Result<(), VibexError> {
    let write_failed = || {
        VibexError::storage(
            "server_state_write_failed",
            "the runtime state could not be written",
        )
    };
    let commit_failed = || {
        VibexError::storage(
            "server_state_commit_failed",
            "the runtime state could not be committed",
        )
    };
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(write_failed());
    };
    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = tmp_seq.fetch_add(1, Ordering::Relaxed);
        let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if file
                        .set_permissions(fs::Permissions::from_mode(0o600))
                        .is_err()
                    {
                        drop(file);
                        let _ = fs::remove_file(&tmp_path);
                        return Err(write_failed());
                    }
                }
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(write_failed()),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(write_failed());
    };

    let write_result = file.write_all(encoded).and_then(|()| file.sync_all());
    drop(file);
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(write_failed());
    }

    if rename_server_state_replacing(&tmp_path, path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(commit_failed());
    }

    Ok(())
}

impl ServerStateGuard {
    fn install(config: &DesktopRuntimeConfig, port: u16) -> Result<Self, VibexError> {
        let pid = std::process::id();
        let state = ServerState {
            pid,
            port,
            version: VERSION.to_string(),
            started_at_ms: unix_timestamp_ms(),
        };
        fs::create_dir_all(&config.home_dir).map_err(|_| {
            VibexError::storage(
                "server_state_directory_failed",
                "the runtime state directory could not be created",
            )
        })?;
        let encoded = serde_json::to_vec(&state).map_err(|_| {
            VibexError::storage(
                "server_state_encode_failed",
                "the runtime state could not be encoded",
            )
        })?;
        let path = server_state_path(config);
        write_server_state_atomic(&path, &encoded)?;
        Ok(Self { path, pid })
    }
}

impl Drop for ServerStateGuard {
    fn drop(&mut self) {
        let owned = read_regular_file_bounded(&self.path, SERVER_STATE_MAX_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_slice::<ServerState>(&raw).ok())
            .is_some_and(|state| state.pid == self.pid);
        if owned {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusJson {
    schema_version: &'static str,
    running: bool,
    pid: Option<u32>,
    port: u16,
    version: String,
    home: String,
    health: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_gateway_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    controllable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeInspectJson {
    schema_version: &'static str,
    home: String,
    locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    process_id: Option<u32>,
    active_agent_turns: usize,
    active_terminals: usize,
    connected_clients: usize,
    is_parked: bool,
    can_attach: bool,
    can_yield: bool,
    controllable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_gateway: Option<HomeLocalGatewayRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    supervisor: Option<HomeSupervisorInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeYieldJson {
    schema_version: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inspection: Option<HomeInspectJson>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeGatewayJson {
    schema_version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_kind: Option<String>,
    local_gateway: HomeLocalGatewayRecord,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairingJson {
    schema_version: &'static str,
    server_id: String,
    server_version: &'static str,
    pairing_code: String,
    pairing_link: String,
    tls_certificate_der: Option<String>,
    endpoint: String,
    expires_at_ms: i64,
    /// Present only for a compute-worker code, so a client-code payload is
    /// unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    device_role: Option<&'static str>,
}

impl fmt::Debug for PairingJson {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The code and the link both carry the one-time secret. `--json` writes
        // them to stdout because that is the command's contract, but a debug
        // log must never reproduce them.
        formatter
            .debug_struct("PairingJson")
            .field("schema_version", &self.schema_version)
            .field("server_id", &self.server_id)
            .field("server_version", &self.server_version)
            .field("pairing_code", &"<redacted>")
            .field("pairing_link", &"<redacted>")
            .field(
                "tls_certificate_der",
                &self.tls_certificate_der.as_ref().map(|_| "<redacted>"),
            )
            .field("endpoint", &self.endpoint)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("device_role", &self.device_role)
            .finish()
    }
}

const WORKER_THREAD_STACK_SIZE_BYTES: usize = 8 * 1024 * 1024;

/// Transient SSH transport variables from a launcher or interactive SSH shell
/// that must not persist inside the long-running `vibex-server serve` daemon.
///
/// Retaining them causes ACP agents (for example Antigravity) to select
/// SSH-only file token storage during `session/new` and model-catalog
/// verification while remote browser sign-in (`BrowserLaunchInterceptor`)
/// unsets them and reads/writes the host keyring — looping on
/// `provider_authentication_required`.
const TRANSIENT_SSH_SESSION_ENV_VARS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];

fn should_scrub_transient_ssh_env(command: &Command) -> bool {
    matches!(command, Command::Serve { .. })
}

/// Removes transient SSH session variables from the process environment before
/// `vibex-server serve` creates any worker threads.
///
/// # Safety
/// Must only be called while the process is strictly single-threaded (before
/// constructing the Tokio runtime or spawning background threads).
unsafe fn scrub_transient_ssh_session_env() {
    for key in TRANSIENT_SSH_SESSION_ENV_VARS {
        // SAFETY: caller guarantees single-threaded execution before any worker
        // threads exist.
        unsafe {
            std::env::remove_var(key);
        }
    }
}

fn run_async<F>(future: F) -> Result<(), Box<dyn Error>>
where
    F: std::future::Future<Output = Result<(), Box<dyn Error>>>,
{
    tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(WORKER_THREAD_STACK_SIZE_BYTES)
        .enable_all()
        .build()?
        .block_on(future)
}

fn main() -> Result<(), Box<dyn Error>> {
    configure_allocator();
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    // The delegation broker spawns this same executable once per session that
    // uses sub-agents, so the headless runtime serves delegation from the
    // binary that already owns the agent manager. This dispatch must run
    // before any Tokio runtime is created because the stdio MCP runners build
    // their own single-threaded runtime with `block_on`.
    if arguments.len() == 1 && arguments[0] == "--agent-delegation-mcp" {
        if let Err(error) = vibex_agent::run_delegation_mcp_stdio() {
            eprintln!("Agent delegation MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if arguments.first().map(String::as_str) == Some("--forge-git-credential") {
        if let Err(error) = vibex_agent::run_forge_git_credential_helper(&arguments[1..]) {
            eprintln!("Forge git credential helper failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // The browser MCP stdio sidecar is a stateless bridge to the runtime's own
    // loopback endpoint, so the headless server serves it from the same binary
    // that hosts the endpoint.
    if arguments.len() == 1 && arguments[0] == "--browser-mcp" {
        if let Err(error) = vibex_browser::stdio::run_browser_mcp_stdio() {
            eprintln!("Browser MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // The computer-use helper is spawned by the runtime that owns the desktop
    // session, and a headless deployment on a host with a desktop session is a
    // supported shape. The same binary therefore serves the helper, the stdio
    // bridge and the command line.
    if arguments.len() == 1 && arguments[0] == "--computer-helper" {
        if let Err(error) = vibex_computer::helper::run_helper_from_environment() {
            eprintln!("Computer-use helper failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if arguments.len() == 1 && arguments[0] == vibex_speech::SPEECH_WORKER_ARG {
        if let Err(error) = vibex_speech::run_speech_worker_stdio() {
            eprintln!("Speech worker failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Some(code) = vibex_office::try_run_office_worker_from_env_args() {
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }
    if arguments.len() == 1 && arguments[0] == "--office-mcp" {
        if let Err(error) = vibex_office::run_office_mcp_stdio() {
            eprintln!("Office MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if arguments.len() == 1 && arguments[0] == "--computer-mcp" {
        if let Err(error) = vibex_computer::stdio::run_computer_mcp_stdio() {
            eprintln!("Computer MCP sidecar failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "computer")
    {
        match vibex_computer::cli::run(&arguments[1..]) {
            Ok(output) => {
                println!("{output}");
                return Ok(());
            }
            Err(error) => {
                eprintln!("{error}");
                if let Some(hint) = &error.recovery_hint {
                    eprintln!("{hint}");
                }
                std::process::exit(2);
            }
        }
    }
    if arguments.first().is_some_and(|argument| argument == "im") {
        let command = match im_cli::ImCommand::parse(&arguments[1..]) {
            Ok(command) => command,
            Err(message) => {
                eprintln!("error: {message}");
                eprintln!("run vibex-server --help for the im command list");
                std::process::exit(2);
            }
        };
        let config = headless_config()?;
        config_check(&config)?;
        return run_async(async move {
            if let Err(message) = im_cli::run(&config, command).await {
                eprintln!("error: {message}");
                std::process::exit(2);
            }
            Ok(())
        });
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "operator")
    {
        if arguments[1..]
            .iter()
            .any(|arg| arg == "--help" || arg == "-h")
        {
            operator_cli::print_help();
            return Ok(());
        }
        let command = match operator_cli::OperatorCommand::parse(&arguments[1..]) {
            Ok(command) => command,
            Err(message) => {
                eprintln!("error: {message}");
                eprintln!("run vibex-server --help for the operator command list");
                std::process::exit(2);
            }
        };
        let config = headless_config()?;
        config_check(&config)?;
        return run_async(async move {
            if let Err(message) = operator_cli::run(&config, command).await {
                eprintln!("error: {message}");
                std::process::exit(2);
            }
            Ok(())
        });
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "worker")
    {
        let command = match worker::WorkerCommand::parse(&arguments[1..]) {
            Ok(command) => command,
            Err(error) => {
                eprintln!("error: {}", error.message);
                eprintln!("run vibex-server --help for the worker command list");
                std::process::exit(2);
            }
        };
        return run_async(async move {
            if let Err(error) = worker::run(command).await {
                eprintln!("error_code={}", error.code);
                eprintln!("error: {}", error.message);
                std::process::exit(2);
            }
            Ok(())
        });
    }
    if arguments.first().is_some_and(|argument| argument == "peer") {
        if arguments[1..]
            .iter()
            .any(|arg| arg == "--help" || arg == "-h")
        {
            peer_cli::print_help();
            return Ok(());
        }
        let command = match peer_cli::PeerCommand::parse(&arguments[1..]) {
            Ok(command) => command,
            Err(error) => {
                eprintln!("error_code={}", error.code);
                eprintln!("error: {}", error.message);
                eprintln!("run vibex-server peer --help for the peer command list");
                std::process::exit(2);
            }
        };
        let config = headless_config()?;
        config_check(&config)?;
        return run_async(async move {
            if let Err(error) = peer_cli::run(&config, command).await {
                eprintln!("error_code={}", error.code);
                eprintln!("error: {}", error.message);
                std::process::exit(2);
            }
            Ok(())
        });
    }
    let command = Command::parse(arguments)?;
    if should_scrub_transient_ssh_env(&command) {
        // SAFETY: `main()` has not built the Tokio runtime or spawned any
        // threads yet, so mutating the process environment here is sound.
        unsafe {
            scrub_transient_ssh_session_env();
        }
    }
    match command {
        Command::Help => print_help(),
        Command::Version => println!("vibex-server {VERSION}"),
        Command::ConfigCheck => {
            let config = headless_config()?;
            config_check(&config)?;
            println!("configuration=valid");
            print_config_summary(&config);
        }
        Command::PairingCode {
            permission,
            ttl_ms,
            json,
            compute_worker,
            peer_instance,
        } => {
            let config = headless_config()?;
            config_check(&config)?;
            let (response, device_role) = if compute_worker {
                (
                    create_compute_worker_pairing_code(&config, ttl_ms)?,
                    Some(vibex_core::RemoteDeviceRole::ComputeWorker),
                )
            } else if peer_instance {
                (
                    create_peer_instance_pairing_code(&config, permission, ttl_ms)?,
                    Some(vibex_core::RemoteDeviceRole::PeerInstance),
                )
            } else {
                (create_pairing_code(&config, permission, ttl_ms)?, None)
            };
            let certificate = pinned_certificate_for_config(&config)?;
            if json {
                print_pairing_json(&config, &response, certificate, device_role)?;
            } else {
                print_pairing_entry(&config, None, &response, certificate);
                if compute_worker {
                    println!("role=compute_worker");
                    println!(
                        "pairing_hint=on the worker machine: vibex-server worker pair --link <pairing_link>"
                    );
                } else if peer_instance {
                    println!("role=peer_instance");
                    println!(
                        "pairing_hint=on the peer runtime: vibex-server peer add <pairing_link>"
                    );
                }
                println!("warning=one-time code; it is not stored in plaintext");
            }
        }
        Command::Serve {
            pairing,
            webhook_bind,
        } => run_async(serve(pairing, webhook_bind))?,
        Command::Tui { local } => run_async(tui(local))?,
        Command::Status { json } => status(json)?,
        Command::Stop => stop()?,
        Command::Home(home_cmd) => home_command(home_cmd)?,
        Command::Revoke { device_id, reason } => revoke(&device_id, reason.as_deref())?,
    }
    Ok(())
}

#[derive(Debug)]
enum HomeCommand {
    Inspect {
        json: bool,
    },
    Yield {
        json: bool,
        force: bool,
        requester: String,
        timeout_ms: u64,
    },
    EnsureGateway {
        json: bool,
    },
}

#[derive(Debug)]
enum Command {
    Help,
    Version,
    Serve {
        pairing: bool,
        webhook_bind: Option<SocketAddr>,
    },
    /// Run the character-grid client against this deployment.
    Tui {
        /// Start (or reuse) the in-process runtime instead of attaching to an
        /// already running daemon.
        local: bool,
    },
    Status {
        json: bool,
    },
    Stop,
    Home(HomeCommand),
    PairingCode {
        permission: RemoteDevicePermissionLevel,
        ttl_ms: Option<u32>,
        json: bool,
        /// Mint a code that pairs a compute worker instead of a client. It is
        /// a separate action so a client code can never bind a worker.
        compute_worker: bool,
        /// Mint a code that pairs a peer Vibex runtime for cross-instance Bot
        /// delegation and federation.
        peer_instance: bool,
    },
    Revoke {
        device_id: String,
        reason: Option<String>,
    },
    ConfigCheck,
}

impl Command {
    fn parse(args: Vec<String>) -> Result<Self, VibexError> {
        if args.is_empty() {
            return Ok(Self::Serve {
                pairing: true,
                webhook_bind: None,
            });
        }
        if args.iter().any(|arg| arg == "--help" || arg == "-h") {
            return Ok(Self::Help);
        }
        if args.iter().any(|arg| arg == "--version" || arg == "-V") {
            return Ok(Self::Version);
        }
        let command = args[0].as_str();
        match command {
            "serve" => {
                let webhook_bind = option_value(&args, "--webhook-bind")
                    .map(|value| {
                        value.parse::<SocketAddr>().map_err(|_| {
                            VibexError::validation(
                                "server_webhook_bind_invalid",
                                "--webhook-bind must be a valid socket address, e.g. 127.0.0.1:8788",
                            )
                        })
                    })
                    .transpose()?;
                Ok(Self::Serve {
                    pairing: !args.iter().any(|arg| arg == "--no-pairing"),
                    webhook_bind,
                })
            }
            "status" => Ok(Self::Status {
                json: args.iter().any(|arg| arg == "--json"),
            }),
            "stop" => Ok(Self::Stop),
            "home" => {
                let sub = args.get(1).map(String::as_str).ok_or_else(|| {
                    VibexError::validation(
                        "server_home_subcommand_missing",
                        "home requires a subcommand: inspect, yield, or ensure-gateway",
                    )
                })?;
                let json = args.iter().any(|arg| arg == "--json");
                match sub {
                    "inspect" => Ok(Self::Home(HomeCommand::Inspect { json })),
                    "yield" => {
                        let force = args.iter().any(|arg| arg == "--force");
                        let requester = option_value(&args, "--requester")
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or_else(|| "vibex-server".to_string());
                        let timeout_ms = option_value(&args, "--timeout-ms")
                            .map(|value| {
                                value.parse::<u64>().map_err(|_| {
                                    VibexError::validation(
                                        "server_home_timeout_invalid",
                                        "--timeout-ms must be an unsigned integer",
                                    )
                                })
                            })
                            .transpose()?
                            .unwrap_or(DEFAULT_HOME_YIELD_TIMEOUT_MS);
                        Ok(Self::Home(HomeCommand::Yield {
                            json,
                            force,
                            requester,
                            timeout_ms,
                        }))
                    }
                    "ensure-gateway" => Ok(Self::Home(HomeCommand::EnsureGateway { json })),
                    _ => Err(VibexError::validation(
                        "server_home_subcommand_unknown",
                        "unknown home subcommand; expected inspect, yield, or ensure-gateway",
                    )),
                }
            }
            "tui" => Ok(Self::Tui {
                local: args.iter().any(|arg| arg == "--local"),
            }),
            "config-check" => Ok(Self::ConfigCheck),
            "pairing-code" => {
                let compute_worker = args.iter().any(|arg| arg == "--compute-worker");
                let peer_instance = args.iter().any(|arg| arg == "--peer-instance");
                if compute_worker && peer_instance {
                    return Err(VibexError::validation(
                        "server_pairing_role_conflict",
                        "--compute-worker and --peer-instance cannot be combined",
                    ));
                }
                if compute_worker && option_value(&args, "--permission").is_some() {
                    return Err(VibexError::validation(
                        "server_pairing_permission_conflict",
                        "--permission does not apply to a compute worker code; a worker holds no client permission",
                    ));
                }
                let permission = option_value(&args, "--permission")
                    .map(|value| parse_permission(&value))
                    .transpose()?
                    .unwrap_or(RemoteDevicePermissionLevel::FullControl);
                let ttl_ms = option_value(&args, "--ttl-ms")
                    .map(|value| {
                        value.parse().map_err(|_| {
                            VibexError::validation(
                                "server_ttl_invalid",
                                "--ttl-ms must be an unsigned integer",
                            )
                        })
                    })
                    .transpose()?;
                Ok(Self::PairingCode {
                    permission,
                    ttl_ms,
                    json: args.iter().any(|arg| arg == "--json"),
                    compute_worker,
                    peer_instance,
                })
            }
            "revoke" => {
                let device_id = args.get(1).cloned().ok_or_else(|| {
                    VibexError::validation(
                        "server_device_id_missing",
                        "revoke requires a device id",
                    )
                })?;
                Ok(Self::Revoke {
                    device_id,
                    reason: option_value(&args, "--reason"),
                })
            }
            _ => Err(VibexError::validation(
                "server_command_unknown",
                "unknown vibex-server command; use --help",
            )),
        }
    }
}

struct ServerHomeControlHooks {
    runtime: Arc<DesktopRuntime>,
    tokio_handle: tokio::runtime::Handle,
    application_id: String,
    supervisor: Option<HomeSupervisorInfo>,
    yield_notify: Arc<tokio::sync::Notify>,
    yield_waiters: Arc<StdMutex<Vec<std::sync::mpsc::Sender<()>>>>,
}

impl ServerHomeControlHooks {
    fn build_inspection(&self, activity: HomeRuntimeActivity) -> HomeOwnerInspection {
        let local_gateway = self.runtime.local_gateway_record();
        HomeOwnerInspection {
            instance_id: String::new(),
            owner_kind: HomeOwnerKind::Server,
            application_id: self.application_id.clone(),
            version: VERSION.to_string(),
            process_id: std::process::id(),
            active_agent_turns: activity.active_agent_turns,
            active_terminals: activity.active_terminals,
            connected_clients: activity.connected_clients,
            is_parked: false,
            can_attach: local_gateway.is_some(),
            can_yield: true,
            local_gateway,
            supervisor: self.supervisor.clone(),
        }
    }
}

fn register_yield_waiter(
    yield_waiters: &StdMutex<Vec<std::sync::mpsc::Sender<()>>>,
    tx: std::sync::mpsc::Sender<()>,
) {
    yield_waiters
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(tx);
}

fn notify_yield_waiters(yield_waiters: &StdMutex<Vec<std::sync::mpsc::Sender<()>>>) {
    let waiters: Vec<_> = yield_waiters
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .drain(..)
        .collect();
    for tx in waiters {
        let _ = tx.send(());
    }
}

impl HomeOwnerControlHooks for ServerHomeControlHooks {
    fn inspect(&self) -> HomeOwnerInspection {
        let activity = self.tokio_handle.block_on(self.runtime.activity_summary());
        self.build_inspection(activity)
    }

    fn request_yield(&self, force: bool, _requester: String) -> HomeYieldOutcome {
        let activity = self.tokio_handle.block_on(self.runtime.activity_summary());
        if !force && (activity.active_agent_turns > 0 || activity.connected_clients > 0) {
            return HomeYieldOutcome::Busy {
                inspection: self.build_inspection(activity),
            };
        }
        let (tx, rx) = std::sync::mpsc::channel();
        register_yield_waiter(&self.yield_waiters, tx);
        self.yield_notify.notify_waiters();
        let _ = rx.recv_timeout(Duration::from_secs(12));
        HomeYieldOutcome::Yielded
    }

    fn ensure_local_gateway(&self) -> Result<HomeLocalGatewayRecord, String> {
        self.runtime.local_gateway_record().ok_or_else(|| {
            "headless server does not have an active local gateway listener".to_string()
        })
    }
}

fn supervisor_from_env() -> Option<HomeSupervisorInfo> {
    let kind = std::env::var("VIBEX_SUPERVISOR_KIND")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    let label = std::env::var("VIBEX_SUPERVISOR_LABEL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let auto_restarts = std::env::var("VIBEX_SUPERVISOR_AUTO_RESTARTS")
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes"));
    Some(HomeSupervisorInfo {
        kind,
        label,
        auto_restarts,
    })
}

async fn serve(
    print_pairing: bool,
    webhook_bind: Option<SocketAddr>,
) -> Result<(), Box<dyn Error>> {
    let config = headless_config()?;
    config_check(&config)?;
    let webhook_config = webhook::WebhookServerConfig::from_env_and_args(webhook_bind)?;
    let runtime = DesktopRuntime::start(config.clone()).await?;
    runtime.vibex_use().attach_plugin_tools(
        plugin_tools::ServerPluginAgentToolRuntime::new_with_runtime(
            config.home_dir.clone(),
            config.database_path.clone(),
            tokio::runtime::Handle::current(),
            Arc::clone(&runtime),
        ),
    );
    let peer_pool = peer_pool::ServerPeerPool::new(
        config.home_dir.clone(),
        config.database_path.clone(),
        tokio::runtime::Handle::current(),
        runtime.peer_pool(),
    );
    runtime.attach_peer_pool(peer_pool);
    runtime.start_headless_sidebar_organization_bridge();
    let status = runtime.remote().gateway().status();
    if config.remote_gateway.service.enabled && (!status.running || status.bound_addr.is_none()) {
        let _ = runtime.shutdown().await;
        return Err(VibexError::process(
            "server_gateway_not_listening",
            "headless runtime started without an active remote gateway listener",
        )
        .into());
    }
    let webhook_handle = if let Some(wh_cfg) = webhook_config {
        let has_any_secret = wh_cfg.secrets.has_any_configured();
        match webhook::spawn_webhook_server(wh_cfg, Arc::clone(&runtime)).await {
            Ok(handle) => {
                if !has_any_secret {
                    eprintln!(
                        "webhook_listener=fail_closed hint=set VIBEX_GITHUB_WEBHOOK_SECRET, VIBEX_GITLAB_WEBHOOK_TOKEN, or VIBEX_FORGEJO_WEBHOOK_SECRET"
                    );
                }
                Some(handle)
            }
            Err(error) => {
                let _ = runtime.shutdown().await;
                return Err(error.into());
            }
        }
    } else {
        None
    };
    let port = status
        .bound_addr
        .map(|address| address.port())
        .unwrap_or_else(|| configured_port(&config));
    let state_guard = ServerStateGuard::install(&config, port)?;
    let supervisor = supervisor_from_env();
    let yield_notify = Arc::new(tokio::sync::Notify::new());
    let yield_waiters = Arc::new(StdMutex::new(Vec::<std::sync::mpsc::Sender<()>>::new()));
    let hooks = Arc::new(ServerHomeControlHooks {
        runtime: Arc::clone(&runtime),
        tokio_handle: tokio::runtime::Handle::current(),
        application_id: config.application_id.clone(),
        supervisor: supervisor.clone(),
        yield_notify: Arc::clone(&yield_notify),
        yield_waiters: Arc::clone(&yield_waiters),
    });
    let owner_control = match HomeOwnerControlHandle::install(
        HomeOwnerControlConfig {
            home_dir: config.home_dir.clone(),
            owner_kind: HomeOwnerKind::Server,
            application_id: config.application_id.clone(),
            version: VERSION.to_string(),
            local_gateway: runtime.local_gateway_record(),
            supervisor,
        },
        hooks,
    ) {
        Ok(handle) => {
            runtime.set_home_owner_gateway_publisher(Some(handle.gateway_publisher()));
            Some(handle)
        }
        Err(error) => {
            eprintln!("home_owner_control=unavailable error_code={}", error.code);
            None
        }
    };
    let identity = runtime.remote().gateway().identity()?;
    println!("server_id={}", identity.server_id());
    println!("pid={}", std::process::id());
    println!(
        "server_identity_public_key={}",
        identity.public_key_base64()
    );
    print_bound_endpoint(&config, status.bound_addr);
    if let Ok(op_status) = runtime.operator().status()
        && let Some(op_endpoint) = op_status.endpoint
    {
        println!("operator_endpoint={op_endpoint}");
    }
    if let Some(ref handle) = webhook_handle {
        println!("webhook_endpoint=http://{}", handle.bound_addr);
    }
    if print_pairing {
        match create_pairing_code(&config, RemoteDevicePermissionLevel::FullControl, None) {
            Ok(response) => {
                let certificate = runtime.remote().gateway().pinned_tls_certificate_base64()?;
                print_pairing_entry(&config, status.bound_addr, &response, certificate);
            }
            Err(error) => eprintln!("pairing_code=unavailable error_code={}", error.code),
        }
    }
    println!("runtime=ready");
    let yielded = tokio::select! {
        result = wait_for_shutdown_signal() => {
            result?;
            false
        }
        _ = yield_notify.notified() => true,
    };
    if let Some(handle) = webhook_handle {
        handle.shutdown().await;
    }
    runtime.set_home_owner_gateway_publisher(None);
    runtime.shutdown().await?;
    drop(state_guard);
    if yielded {
        notify_yield_waiters(&yield_waiters);
    }
    // Dropping `owner_control` joins the control worker thread, ensuring any
    // in-flight `yield_home` response flushes cleanly before this process exits.
    drop(owner_control);
    println!("runtime=stopped");
    Ok(())
}

/// Run the character-grid client.
///
/// The home lock permits exactly one runtime per home, so the shape is decided
/// by whether a daemon already owns it:
///
/// * no daemon — start one in this process and serve the interface from the
///   in-process authority seat;
/// * daemon already running — attach to it over loopback with a locally
///   bootstrapped device credential.
///
/// `--local` forces the first shape and fails loudly when the home is taken,
/// which is what a container operator scripting `docker exec` wants.
async fn tui(local: bool) -> Result<(), Box<dyn Error>> {
    let config = headless_config()?;
    config_check(&config)?;
    let request = vibex_client::seat::SeatRequest {
        connect: None,
        home: Some(config.home_dir.clone()),
        channel: None,
        prefer_authority: local,
        // The headless `tui` entry point is not the interactive client that
        // watches for a handover offer, so it never takes a home over.
        take_over: false,
    };
    let seat = vibex_client::seat::Seat::resolve(request).await?;
    let options = vibex_tui::TuiOptions {
        seat: seat.kind,
        runtime_kind: seat.runtime_kind,
        yield_signal: seat.yield_signal.clone(),
        ..vibex_tui::TuiOptions::default()
    };
    let result = vibex_tui::run(seat.facade.clone(), options);
    seat.shutdown().await;
    match result {
        Ok(_) => Ok(()),
        Err(error) => Err(format!("{}: {}", error.code, error.message).into()),
    }
}

async fn wait_for_shutdown_signal() -> Result<(), Box<dyn Error>> {
    #[cfg(unix)]
    {
        let mut terminate = signal::unix::signal(signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = signal::ctrl_c() => result?,
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    signal::ctrl_c().await?;
    Ok(())
}

fn config_check(config: &DesktopRuntimeConfig) -> Result<(), VibexError> {
    if !config.home_dir.is_absolute() {
        return Err(VibexError::validation(
            "server_home_must_be_absolute",
            "VIBEX_HOME or its derived runtime home must be an absolute path",
        ));
    }
    config.validate()
}

fn create_pairing_code(
    config: &DesktopRuntimeConfig,
    permission: RemoteDevicePermissionLevel,
    ttl_ms: Option<u32>,
) -> Result<vibex_core::RemoteCreatePairingCodeResponse, VibexError> {
    std::fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_home_create_failed",
            "headless runtime home could not be created",
        )
    })?;
    let mut connection = open_database(&config.database_path)?;
    apply_migrations(&mut connection)?;
    RemoteTrustService::create_pairing_code(
        &connection,
        RemoteCreatePairingCodeRequest {
            permission_level: permission,
            ttl_ms,
        },
    )
}

/// Mints a code that pairs a compute worker. Only this operator action creates
/// one; the role is stored with the code and the worker cannot choose it.
fn create_compute_worker_pairing_code(
    config: &DesktopRuntimeConfig,
    ttl_ms: Option<u32>,
) -> Result<vibex_core::RemoteCreatePairingCodeResponse, VibexError> {
    std::fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_home_create_failed",
            "headless runtime home could not be created",
        )
    })?;
    let mut connection = open_database(&config.database_path)?;
    apply_migrations(&mut connection)?;
    RemoteTrustService::create_compute_worker_pairing_code(&connection, ttl_ms)
}

/// Mints a code that pairs a peer Vibex runtime for cross-instance Bot
/// delegation and federation.
pub(crate) fn create_peer_instance_pairing_code(
    config: &DesktopRuntimeConfig,
    permission: RemoteDevicePermissionLevel,
    ttl_ms: Option<u32>,
) -> Result<vibex_core::RemoteCreatePairingCodeResponse, VibexError> {
    std::fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_home_create_failed",
            "headless runtime home could not be created",
        )
    })?;
    let mut connection = open_database(&config.database_path)?;
    apply_migrations(&mut connection)?;
    RemoteTrustService::create_peer_instance_pairing_code(&connection, permission, ttl_ms)
}

/// Prints the one-time code together with everything a client needs to reach
/// this runtime: the certificate fingerprint, the copyable `vibex://` pairing
/// link, and a scannable rendering of that link.
///
/// The link is the only channel that carries a self-signed certificate, and it
/// goes from this console to the operator's screen. A client that pairs from it
/// pins the certificate before its first request, so nothing about the trust
/// decision depends on the network.
pub(crate) fn print_pairing_entry(
    config: &DesktopRuntimeConfig,
    bound: Option<SocketAddr>,
    response: &vibex_core::RemoteCreatePairingCodeResponse,
    certificate: Option<String>,
) {
    println!("pairing_code={}", response.pairing_code);
    println!("pairing_expires_at_ms={}", response.pairing.expires_at_ms);
    println!("permission={:?}", response.pairing.permission_level);
    let link = match pairing_link(config, bound, &response.pairing_code, certificate) {
        Ok(link) => link,
        Err(error) => {
            println!("pairing_link=unavailable");
            eprintln!("pairing_link_unavailable={}", error.message);
            return;
        }
    };
    if let Ok(Some(fingerprint)) = link.tls_fingerprint() {
        println!("tls_fingerprint={fingerprint}");
    }
    match link.encode() {
        Ok(encoded) => {
            println!("pairing_link={encoded}");
            println!("pairing_hint=desktop: paste the pairing link; mobile: scan the QR below");
            // Reed-Solomon level L keeps the symbol as small as possible: the
            // code is scanned off a clean screen, not off damaged paper.
            match qrcode::QrCode::with_error_correction_level(
                encoded.as_bytes(),
                qrcode::EcLevel::L,
            ) {
                Ok(code) => {
                    let rendered = code.render::<qrcode::render::unicode::Dense1x2>().build();
                    print!("{rendered}");
                    if !rendered.ends_with('\n') {
                        println!();
                    }
                }
                Err(_) => eprintln!("pairing_qr=unavailable"),
            }
        }
        Err(error) => eprintln!("pairing_link=unavailable error_code={}", error.code),
    }
}

pub(crate) fn print_pairing_json(
    config: &DesktopRuntimeConfig,
    response: &vibex_core::RemoteCreatePairingCodeResponse,
    certificate: Option<String>,
    device_role: Option<vibex_core::RemoteDeviceRole>,
) -> Result<(), VibexError> {
    let link = pairing_link(config, None, &response.pairing_code, certificate)?;
    let encoded_link = link.encode()?;
    let identity = load_remote_identity(config)?;
    let payload = PairingJson {
        schema_version: PAIRING_SCHEMA_VERSION,
        server_id: identity.server_id().to_string(),
        server_version: VERSION,
        pairing_code: response.pairing_code.clone(),
        pairing_link: encoded_link,
        tls_certificate_der: link.tls_certificate_der.clone(),
        endpoint: link.server_url.clone(),
        expires_at_ms: response.pairing.expires_at_ms,
        device_role: device_role.map(|role| role.wire_name()),
    };
    println!(
        "{}",
        serde_json::to_string(&payload).map_err(|_| {
            VibexError::storage(
                "server_pairing_encode_failed",
                "the pairing entry could not be encoded",
            )
        })?
    );
    Ok(())
}

fn pairing_link(
    config: &DesktopRuntimeConfig,
    bound: Option<SocketAddr>,
    pairing_code: &str,
    certificate: Option<String>,
) -> Result<RemotePairingCodeLink, VibexError> {
    let endpoint = advertised_endpoint(config, bound).ok_or_else(|| {
        VibexError::validation(
            "server_pairing_link_endpoint_unavailable",
            "no address is known for the pairing link; set VIBEX_PUBLIC_HOST to the address clients should use",
        )
    })?;
    RemotePairingCodeLink::new(endpoint, pairing_code, certificate)
}

/// Address clients should use, which is not always the bind address: a
/// wildcard bind (`0.0.0.0`) is not dialable, so it falls back to the default
/// route interface.
fn advertised_endpoint(config: &DesktopRuntimeConfig, bound: Option<SocketAddr>) -> Option<String> {
    let scheme = if config.remote_gateway.tls_policy.requires_https() {
        "https"
    } else {
        "http"
    };
    if let Some(candidate) = config
        .remote_gateway
        .pairing_routes
        .direct_candidates
        .first()
    {
        return Some(with_bound_port(&candidate.url, bound));
    }
    let address = bound.or_else(|| config.remote_gateway.service.bind_addr.parse().ok())?;
    let ip = if address.ip().is_unspecified() {
        default_route_ip()?
    } else {
        address.ip()
    };
    let host = match ip {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    };
    Some(format!("{scheme}://{host}:{}", address.port()))
}

/// `VIBEX_PUBLIC_HOST` may omit the port, in which case the listener port is
/// the only sensible default. An explicit port, `443`, and a hostname that is
/// fronted by a proxy on the default port are all left untouched.
fn with_bound_port(url: &str, bound: Option<SocketAddr>) -> String {
    let url = url.trim_end_matches('/');
    let Some(port) = bound.map(|address| address.port()) else {
        return url.to_string();
    };
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let has_explicit_port = match rest.strip_prefix('[') {
        Some(rest) => rest.contains("]:"),
        None => rest.contains(':'),
    };
    if has_explicit_port || port == 443 {
        return url.to_string();
    }
    format!("{scheme}://{rest}:{port}")
}

/// Source address of the default route. A UDP `connect` performs no handshake
/// and sends no packet; it only asks the kernel which address it would use.
fn default_route_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    socket
        .local_addr()
        .ok()
        .map(|address| address.ip())
        .filter(|ip| !ip.is_unspecified())
}

/// Certificate the runtime terminates TLS with when it serves its own pinned
/// certificate. Loading the identity here keeps `pairing-code` working without
/// a running runtime.
pub(crate) fn pinned_certificate_for_config(
    config: &DesktopRuntimeConfig,
) -> Result<Option<String>, VibexError> {
    if config.remote_gateway.tls_policy != vibex_remote::RemoteGatewayTlsPolicy::PinnedCertificate {
        return Ok(None);
    }
    std::fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_home_create_failed",
            "headless runtime home could not be created",
        )
    })?;
    let identity = load_remote_identity(config)?;
    Ok(Some(vibex_remote::pinned_tls_certificate_base64(
        &identity,
    )?))
}

fn load_remote_identity(config: &DesktopRuntimeConfig) -> Result<RemoteIdentity, VibexError> {
    let path = config.home_dir.join("relay/desktop-identity.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| {
            VibexError::storage(
                "server_identity_directory_failed",
                "headless runtime identity directory could not be created",
            )
        })?;
    }
    RemoteIdentityStore::new(path).load_or_create()
}

fn status(json: bool) -> Result<(), VibexError> {
    let config = headless_config()?;
    config_check(&config)?;
    fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_state_directory_failed",
            "the runtime state directory could not be created",
        )
    })?;
    let state = read_server_state(&config)?;
    let state_alive = state
        .as_ref()
        .is_some_and(|state| process_matches(state.pid));
    let lock_held = home_lock_held(&config)?;
    let starting_server_pid = if !state_alive && lock_held {
        read_starting_server_pid(&config)
    } else {
        None
    };
    let (running, pid, port, health) = classify_status(
        state.as_ref(),
        state_alive,
        lock_held,
        starting_server_pid,
        &config,
    );
    let reported_version = if state_alive {
        state
            .as_ref()
            .map(|state| state.version.clone())
            .filter(|version| !version.trim().is_empty())
            .unwrap_or_else(|| VERSION.to_string())
    } else {
        VERSION.to_string()
    };

    let owner = read_live_home_owner(&config.home_dir);
    let owner_kind = owner
        .as_ref()
        .map(|record| record.owner_kind.as_str().to_string());
    let local_gateway_port = owner
        .as_ref()
        .and_then(|record| record.local_gateway.as_ref().map(|gw| gw.port));
    let controllable = owner
        .as_ref()
        .map(|record| record.control_endpoint.is_some());
    let attachable = owner
        .as_ref()
        .map(|record| record.local_gateway.is_some() || record.control_endpoint.is_some());

    if json {
        let payload = StatusJson {
            schema_version: STATUS_SCHEMA_VERSION,
            running,
            pid,
            port,
            version: reported_version,
            home: config.home_dir.to_string_lossy().into_owned(),
            health,
            owner_kind,
            local_gateway_port,
            attachable,
            controllable,
        };
        println!(
            "{}",
            serde_json::to_string(&payload).map_err(|_| {
                VibexError::storage(
                    "server_status_encode_failed",
                    "the runtime status could not be encoded",
                )
            })?
        );
    } else {
        println!("running={running}");
        if let Some(pid) = pid {
            println!("pid={pid}");
        }
        println!("port={port}");
        println!("version={reported_version}");
        println!("home={}", config.home_dir.display());
        println!("health={health}");
        if let Some(kind) = owner_kind {
            println!("owner_kind={kind}");
        }
        if let Some(gw_port) = local_gateway_port {
            println!("local_gateway_port={gw_port}");
        }
        println!(
            "configured_bind={}",
            config.remote_gateway.service.bind_addr
        );
    }
    Ok(())
}

/// Derives `(running, pid, port, health)` from the server state file and home
/// lock.
///
/// While `vibex-server serve` is still starting up, it already holds
/// `.vibex-runtime.lock` (with `applicationId == config.application_id` and its
/// live `processId`), before `ServerStateGuard` writes `server-state.json`;
/// report that window as `health = "starting"` with the live PID so callers
/// keep polling instead of mistaking startup for a lock conflict.
///
/// When `.vibex-runtime.lock` is held by another application (typically the
/// host's own Vibex desktop app), probing `configured_port` can accidentally
/// hit a different `vibex-server` bound to that port for another home and
/// report `health = "ok"` for the wrong directory, so report `port = 0` and
/// `health = "locked"` instead.
fn classify_status(
    state: Option<&ServerState>,
    state_alive: bool,
    lock_held: bool,
    starting_server_pid: Option<u32>,
    config: &DesktopRuntimeConfig,
) -> (bool, Option<u32>, u16, &'static str) {
    if state_alive {
        let pid = state.map(|state| state.pid);
        let port = state
            .map(|state| state.port)
            .unwrap_or_else(|| configured_port(config));
        let health = probe_health(config, port);
        (true, pid, port, health)
    } else if lock_held {
        if let Some(pid) = starting_server_pid {
            (true, Some(pid), configured_port(config), "starting")
        } else {
            (true, None, 0, "locked")
        }
    } else {
        (false, None, configured_port(config), "stopped")
    }
}

fn stop() -> Result<(), VibexError> {
    let config = headless_config()?;
    config_check(&config)?;
    fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_state_directory_failed",
            "the runtime state directory could not be created",
        )
    })?;
    let path = server_state_path(&config);
    let Some(state) = read_server_state(&config)? else {
        if home_lock_held(&config)? {
            return Err(VibexError::conflict(
                "server_pid_missing",
                "the runtime is running but has no state file; stop it from the console that started it",
            ));
        }
        println!("already_stopped=true");
        return Ok(());
    };
    let lock_held = home_lock_held(&config)?;
    if config.acquire_home_lock && !lock_held {
        // Nothing owns this home any more. The state is stale even if the pid
        // still exists: never signal a stranger because of a recycled pid.
        let _ = fs::remove_file(&path);
        println!("already_stopped=true");
        return Ok(());
    }
    if !process_matches(state.pid) {
        if lock_held {
            return Err(VibexError::conflict(
                "server_pid_missing",
                "the runtime owns this home but its state file does not name a matching process",
            ));
        }
        // A crash leaves the state behind; the pid may now belong to something
        // else. Never signal a pid that is not this runtime.
        let _ = fs::remove_file(&path);
        println!("already_stopped=true");
        return Ok(());
    }

    terminate_process(state.pid)?;
    wait_for_exit(state.pid, Duration::from_secs(10));
    if process_matches(state.pid) {
        kill_process(state.pid)?;
        wait_for_exit(state.pid, Duration::from_secs(2));
    }
    if process_matches(state.pid) {
        return Err(VibexError::storage(
            "server_stop_failed",
            "the runtime did not exit after SIGTERM and SIGKILL",
        ));
    }
    let _ = fs::remove_file(&path);
    println!("stopped=true");
    println!("pid={}", state.pid);
    Ok(())
}

fn wait_for_exit(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while process_matches(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
fn terminate_process(pid: u32) -> Result<(), VibexError> {
    signal_process(pid, libc::SIGTERM)
}

#[cfg(unix)]
fn kill_process(pid: u32) -> Result<(), VibexError> {
    signal_process(pid, libc::SIGKILL)
}

#[cfg(unix)]
fn signal_process(pid: u32, signal: i32) -> Result<(), VibexError> {
    let result = unsafe { libc::kill(pid as i32, signal) };
    if result == 0 {
        Ok(())
    } else {
        Err(VibexError::storage(
            "server_signal_failed",
            "the runtime process could not be signalled",
        ))
    }
}

#[cfg(not(unix))]
fn terminate_process(_pid: u32) -> Result<(), VibexError> {
    Err(VibexError::capability(
        "server_stop_unsupported",
        "stopping the runtime is only supported on Unix hosts",
    ))
}

#[cfg(not(unix))]
fn kill_process(_pid: u32) -> Result<(), VibexError> {
    Err(VibexError::capability(
        "server_stop_unsupported",
        "stopping the runtime is only supported on Unix hosts",
    ))
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    pid > 0 && unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[cfg(target_os = "linux")]
fn process_matches(pid: u32) -> bool {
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
    command_is_serve(&arguments)
}

/// A bare `vibex-server` starts `serve` by default; every other subcommand is
/// a client, a sidecar, or a one-shot command that must never be signalled.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn command_is_serve(arguments: &[&[u8]]) -> bool {
    let Some(&executable) = arguments.first() else {
        return false;
    };
    if executable != b"vibex-server" && !executable.ends_with(b"/vibex-server") {
        return false;
    }
    arguments
        .get(1)
        .is_none_or(|command| *command == b"serve".as_slice())
}

/// Parses unquoted `ps -o command=` output without splitting space-containing
/// executable paths such as `/Applications/Vibex Desktop.app/Contents/MacOS/vibex-server`.
#[cfg_attr(any(target_os = "linux", not(unix)), allow(dead_code))]
fn ps_command_is_serve(command_line: &str) -> bool {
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

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
const PS_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
const PS_PROBE_MAX_STDOUT_BYTES: usize = 64 * 1024;
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
const PS_PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn run_bounded_probe_command(
    mut command: std::process::Command,
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Option<String> {
    use std::io::{self, Read as _};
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
        .name("vibex-ps-probe".to_string())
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
                    .min(PS_PROBE_POLL_INTERVAL);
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

/// macOS has no `/proc`; `ps` is the portable way to read the command line
/// back before signalling a pid.
#[cfg(all(unix, not(target_os = "linux")))]
fn process_matches(pid: u32) -> bool {
    if !process_is_alive(pid) {
        return false;
    }
    let mut command = std::process::Command::new("ps");
    command.args(["-p", &pid.to_string(), "-o", "command="]);
    let Some(command_line) =
        run_bounded_probe_command(command, PS_PROBE_TIMEOUT, PS_PROBE_MAX_STDOUT_BYTES)
    else {
        return false;
    };
    ps_command_is_serve(&command_line)
}

#[cfg(not(unix))]
fn process_matches(_pid: u32) -> bool {
    false
}

fn server_state_path(config: &DesktopRuntimeConfig) -> PathBuf {
    config.home_dir.join(SERVER_STATE_FILE)
}

fn read_server_state(config: &DesktopRuntimeConfig) -> Result<Option<ServerState>, VibexError> {
    let path = server_state_path(config);
    match read_regular_file_bounded(&path, SERVER_STATE_MAX_BYTES) {
        Ok(raw) => match serde_json::from_slice(&raw) {
            Ok(state) => Ok(Some(state)),
            Err(_) => {
                // A truncated state file must not wedge the CLI; the next
                // `serve` recreates it.
                let _ = fs::remove_file(&path);
                Ok(None)
            }
        },
        Err(BoundedReadError::NotFound) => Ok(None),
        Err(BoundedReadError::TooLarge) => {
            // An oversized regular state file is corrupt and removed so the next
            // `serve` recreates it; symlinks and directories are never unlinked here.
            let _ = fs::remove_file(&path);
            Ok(None)
        }
        Err(BoundedReadError::NotRegularFile | BoundedReadError::Io(_)) => {
            Err(VibexError::storage(
                "server_state_read_failed",
                "the runtime state file could not be read",
            ))
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeLockOwner {
    application_id: String,
    process_id: u32,
}

fn home_lock_held(config: &DesktopRuntimeConfig) -> Result<bool, VibexError> {
    if !config.acquire_home_lock {
        return Ok(false);
    }
    Ok(!home_lock_is_free(&config.home_dir))
}

/// Returns the PID recorded in `.vibex-runtime.lock` when the lock is held by a
/// live `vibex-server serve` instance for this runtime's application id.
fn read_starting_server_pid(config: &DesktopRuntimeConfig) -> Option<u32> {
    let raw = read_regular_file_bounded(
        &config.home_dir.join(DESKTOP_RUNTIME_LOCK_FILE),
        SERVER_STATE_MAX_BYTES,
    )
    .ok()?;
    let owner: HomeLockOwner = serde_json::from_slice(&raw).ok()?;
    if owner.application_id == config.application_id && process_matches(owner.process_id) {
        Some(owner.process_id)
    } else {
        None
    }
}

fn configured_port(config: &DesktopRuntimeConfig) -> u16 {
    config
        .remote_gateway
        .service
        .bind_addr
        .parse::<SocketAddr>()
        .map(|address| address.port())
        .unwrap_or(0)
}

fn probe_health(config: &DesktopRuntimeConfig, port: u16) -> &'static str {
    if port == 0 {
        return "unreachable";
    }
    let bind_ip = config
        .remote_gateway
        .service
        .bind_addr
        .parse::<SocketAddr>()
        .ok()
        .map(|address| address.ip());
    let ip = match bind_ip {
        Some(IpAddr::V4(ip)) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        Some(IpAddr::V6(ip)) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        Some(ip) => ip,
        None => IpAddr::V4(Ipv4Addr::LOCALHOST),
    };
    match TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(500)) {
        Ok(_) => "ok",
        Err(_) => "unreachable",
    }
}

fn revoke(device_id: &str, reason: Option<&str>) -> Result<(), VibexError> {
    let config = DesktopRuntimeConfig::headless_from_environment()?;
    let mut connection = open_database(&config.database_path)?;
    apply_migrations(&mut connection)?;
    let device_id = vibex_core::DeviceId::parse(device_id.to_string())?;
    let device = RemoteTrustService::revoke_device(
        &connection,
        vibex_core::RemoteRevokeDeviceRequest {
            device_id,
            reason: reason.map(str::to_string),
        },
    )?;
    println!("revoked_device={}", device.device_id);
    Ok(())
}

fn print_config_summary(config: &DesktopRuntimeConfig) {
    println!("home={}", config.home_dir.display());
    println!("database={}", config.database_path.display());
    println!("bind={}", config.remote_gateway.service.bind_addr);
    println!(
        "deployment={}",
        config.remote_gateway.deployment_mode.wire_name()
    );
    println!("tls={}", config.remote_gateway.tls_policy.wire_name());
    let mut operator_cfg = vibex_core::OperatorConfig::default();
    if vibex_desktop_runtime::apply_operator_env_overrides(&mut operator_cfg).is_ok() {
        println!("operator_enabled={}", operator_cfg.enabled);
        println!(
            "operator_bind={}:{}",
            operator_cfg.listen_host, operator_cfg.listen_port
        );
    }
}

fn print_bound_endpoint(config: &DesktopRuntimeConfig, bound: Option<SocketAddr>) {
    let scheme = if config.remote_gateway.tls_policy.requires_https() {
        "https"
    } else {
        "http"
    };
    println!(
        "endpoint={scheme}://{}",
        bound.map(|addr| addr.to_string()).unwrap_or_else(|| config
            .remote_gateway
            .service
            .bind_addr
            .clone())
    );
}

fn option_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
}

/// Headless configuration with the delegation sidecar defaulted to this
/// binary, which serves `--agent-delegation-mcp` itself. Deployments can still
/// override the executable through `VIBEX_DELEGATION_SIDECAR_COMMAND`.
fn headless_config() -> Result<DesktopRuntimeConfig, VibexError> {
    let mut config = DesktopRuntimeConfig::headless_from_environment()?;
    if config.delegation_sidecar_command.is_none() {
        config.delegation_sidecar_command = std::env::current_exe().ok();
    }
    Ok(config)
}

fn parse_permission(value: &str) -> Result<RemoteDevicePermissionLevel, VibexError> {
    match value {
        "read-only" | "readonly" => Ok(RemoteDevicePermissionLevel::ReadOnly),
        "approve-only" | "approve" => Ok(RemoteDevicePermissionLevel::ApproveOnly),
        "full-control" | "full" => Ok(RemoteDevicePermissionLevel::FullControl),
        _ => Err(VibexError::validation(
            "server_permission_invalid",
            "permission must be read-only, approve-only, or full-control",
        )),
    }
}

fn home_command(command: HomeCommand) -> Result<(), VibexError> {
    let config = headless_config()?;
    config_check(&config)?;
    fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_state_directory_failed",
            "the runtime state directory could not be created",
        )
    })?;
    match command {
        HomeCommand::Inspect { json } => home_inspect(&config, json),
        HomeCommand::Yield {
            json,
            force,
            requester,
            timeout_ms,
        } => home_yield(&config, json, force, &requester, timeout_ms),
        HomeCommand::EnsureGateway { json } => home_ensure_gateway(&config, json),
    }
}

fn read_lock_owner_metadata(config: &DesktopRuntimeConfig) -> Option<HomeLockOwner> {
    let raw = read_regular_file_bounded(
        &config.home_dir.join(DESKTOP_RUNTIME_LOCK_FILE),
        SERVER_STATE_MAX_BYTES,
    )
    .ok()?;
    serde_json::from_slice::<HomeLockOwner>(&raw).ok()
}

fn infer_owner_kind_from_application_id(application_id: &str) -> &'static str {
    if application_id.contains("server") {
        "server"
    } else if application_id.contains("tui") {
        "tui"
    } else if application_id.contains("desktop") {
        "desktop"
    } else {
        "unknown"
    }
}

fn synthesized_server_gateway(
    config: &DesktopRuntimeConfig,
    port: u16,
) -> Option<HomeLocalGatewayRecord> {
    if port == 0 {
        return None;
    }
    let tls_policy = config.remote_gateway.tls_policy;
    let scheme = if tls_policy.requires_https() {
        "https"
    } else {
        "http"
    };
    Some(HomeLocalGatewayRecord {
        endpoint: format!("{scheme}://127.0.0.1:{port}"),
        port,
        tls_mode: tls_policy.wire_name().to_string(),
        pinned_certificate: tls_policy == vibex_remote::RemoteGatewayTlsPolicy::PinnedCertificate,
    })
}

fn inspect_from_live_owner(
    home_display: String,
    inspection: HomeOwnerInspection,
) -> HomeInspectJson {
    let can_attach = inspection.can_attach || inspection.local_gateway.is_some();
    HomeInspectJson {
        schema_version: HOME_INSPECT_SCHEMA_VERSION,
        home: home_display,
        locked: true,
        owner_kind: Some(inspection.owner_kind.as_str().to_string()),
        version: Some(inspection.version),
        process_id: Some(inspection.process_id),
        active_agent_turns: inspection.active_agent_turns,
        active_terminals: inspection.active_terminals,
        connected_clients: inspection.connected_clients,
        is_parked: inspection.is_parked,
        can_attach,
        can_yield: inspection.can_yield,
        controllable: true,
        local_gateway: inspection.local_gateway,
        supervisor: inspection.supervisor,
    }
}

fn build_home_inspect_json(config: &DesktopRuntimeConfig) -> Result<HomeInspectJson, VibexError> {
    let home_display = config.home_dir.to_string_lossy().into_owned();
    if let Ok(inspection) = inspect_home_owner(&config.home_dir) {
        return Ok(inspect_from_live_owner(home_display, inspection));
    }
    let lock_held = home_lock_held(config)?;
    if !lock_held {
        return Ok(HomeInspectJson {
            schema_version: HOME_INSPECT_SCHEMA_VERSION,
            home: home_display,
            locked: false,
            owner_kind: None,
            version: None,
            process_id: None,
            active_agent_turns: 0,
            active_terminals: 0,
            connected_clients: 0,
            is_parked: false,
            can_attach: false,
            can_yield: false,
            controllable: false,
            local_gateway: None,
            supervisor: None,
        });
    }
    if let Some(record) = read_live_home_owner(&config.home_dir) {
        return Ok(HomeInspectJson {
            schema_version: HOME_INSPECT_SCHEMA_VERSION,
            home: home_display,
            locked: true,
            owner_kind: Some(record.owner_kind.as_str().to_string()),
            version: Some(record.version),
            process_id: Some(record.process_id),
            active_agent_turns: 0,
            active_terminals: 0,
            connected_clients: 0,
            is_parked: false,
            can_attach: record.local_gateway.is_some(),
            can_yield: false,
            controllable: false,
            local_gateway: record.local_gateway,
            supervisor: record.supervisor,
        });
    }
    if let Some(state) = read_server_state(config)?
        && process_matches(state.pid)
    {
        let gateway = (probe_health(config, state.port) == "ok")
            .then(|| synthesized_server_gateway(config, state.port))
            .flatten();
        return Ok(HomeInspectJson {
            schema_version: HOME_INSPECT_SCHEMA_VERSION,
            home: home_display,
            locked: true,
            owner_kind: Some("server".to_string()),
            version: Some(state.version),
            process_id: Some(state.pid),
            active_agent_turns: 0,
            active_terminals: 0,
            connected_clients: 0,
            is_parked: false,
            can_attach: gateway.is_some(),
            can_yield: true,
            controllable: false,
            local_gateway: gateway,
            supervisor: None,
        });
    }
    let lock_owner = read_lock_owner_metadata(config);
    Ok(HomeInspectJson {
        schema_version: HOME_INSPECT_SCHEMA_VERSION,
        home: home_display,
        locked: true,
        owner_kind: lock_owner
            .as_ref()
            .map(|owner| infer_owner_kind_from_application_id(&owner.application_id).to_string()),
        version: None,
        process_id: lock_owner.map(|owner| owner.process_id),
        active_agent_turns: 0,
        active_terminals: 0,
        connected_clients: 0,
        is_parked: false,
        can_attach: false,
        can_yield: false,
        controllable: false,
        local_gateway: None,
        supervisor: None,
    })
}

fn home_inspect(config: &DesktopRuntimeConfig, json: bool) -> Result<(), VibexError> {
    let payload = build_home_inspect_json(config)?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&payload).map_err(|_| {
                VibexError::storage(
                    "server_home_inspect_encode_failed",
                    "home inspection payload could not be encoded",
                )
            })?
        );
    } else {
        println!("locked={}", payload.locked);
        if let Some(kind) = &payload.owner_kind {
            println!("owner_kind={kind}");
        }
        if let Some(version) = &payload.version {
            println!("version={version}");
        }
        if let Some(pid) = payload.process_id {
            println!("process_id={pid}");
        }
        println!("active_agent_turns={}", payload.active_agent_turns);
        println!("active_terminals={}", payload.active_terminals);
        println!("connected_clients={}", payload.connected_clients);
        println!("can_attach={}", payload.can_attach);
        println!("can_yield={}", payload.can_yield);
        println!("controllable={}", payload.controllable);
        if let Some(gateway) = &payload.local_gateway {
            println!("local_gateway_port={}", gateway.port);
            println!("local_gateway_endpoint={}", gateway.endpoint);
        }
    }
    Ok(())
}

fn emit_home_yield_result(json: bool, payload: &HomeYieldJson) -> Result<(), VibexError> {
    if json {
        println!(
            "{}",
            serde_json::to_string(payload).map_err(|_| {
                VibexError::storage(
                    "server_home_yield_encode_failed",
                    "home yield response could not be encoded",
                )
            })?
        );
    } else {
        println!("status={}", payload.status);
        if let Some(reason) = &payload.reason {
            println!("reason={reason}");
        }
    }
    Ok(())
}

fn home_yield(
    config: &DesktopRuntimeConfig,
    json: bool,
    force: bool,
    requester: &str,
    timeout_ms: u64,
) -> Result<(), VibexError> {
    if !home_lock_held(config)? {
        return emit_home_yield_result(
            json,
            &HomeYieldJson {
                schema_version: HOME_YIELD_SCHEMA_VERSION,
                status: "already_free",
                reason: None,
                inspection: None,
            },
        );
    }
    let timeout = Duration::from_millis(timeout_ms.max(1_000));
    let home_display = config.home_dir.to_string_lossy().into_owned();
    if read_live_home_owner(&config.home_dir)
        .and_then(|record| record.control_endpoint)
        .is_some()
    {
        match request_home_yield(&config.home_dir, force, requester, timeout)? {
            HomeYieldOutcome::Yielded => {
                if !wait_for_home_lock_free(&config.home_dir, timeout) {
                    return Err(VibexError::conflict(
                        "server_home_yield_timeout",
                        "the current home owner acknowledged yield but did not release the lock in time",
                    ));
                }
                return emit_home_yield_result(
                    json,
                    &HomeYieldJson {
                        schema_version: HOME_YIELD_SCHEMA_VERSION,
                        status: "yielded",
                        reason: None,
                        inspection: None,
                    },
                );
            }
            HomeYieldOutcome::Busy { inspection } => {
                return emit_home_yield_result(
                    json,
                    &HomeYieldJson {
                        schema_version: HOME_YIELD_SCHEMA_VERSION,
                        status: "busy",
                        reason: Some(
                            "the current home owner has active work; pass --force to take over"
                                .to_string(),
                        ),
                        inspection: Some(inspect_from_live_owner(home_display, inspection)),
                    },
                );
            }
            HomeYieldOutcome::Rejected { reason } => {
                return emit_home_yield_result(
                    json,
                    &HomeYieldJson {
                        schema_version: HOME_YIELD_SCHEMA_VERSION,
                        status: "rejected",
                        reason: Some(reason),
                        inspection: None,
                    },
                );
            }
        }
    }

    // Legacy fallback: a verified older `vibex-server` without a control channel
    // can still be asked to exit cleanly via SIGTERM.
    if let Some(state) = read_server_state(config)?
        && process_matches(state.pid)
    {
        terminate_process(state.pid)?;
        if wait_for_home_lock_free(&config.home_dir, timeout) {
            return emit_home_yield_result(
                json,
                &HomeYieldJson {
                    schema_version: HOME_YIELD_SCHEMA_VERSION,
                    status: "yielded",
                    reason: None,
                    inspection: None,
                },
            );
        }
        return Err(VibexError::conflict(
            "server_home_yield_timeout",
            "the legacy server did not release the home lock in time",
        ));
    }

    emit_home_yield_result(
        json,
        &HomeYieldJson {
            schema_version: HOME_YIELD_SCHEMA_VERSION,
            status: "rejected",
            reason: Some(
                "the current home owner does not expose a cooperative control channel".to_string(),
            ),
            inspection: Some(build_home_inspect_json(config)?),
        },
    )
}

fn home_ensure_gateway(config: &DesktopRuntimeConfig, json: bool) -> Result<(), VibexError> {
    let owner = read_live_home_owner(&config.home_dir);
    let owner_kind = owner
        .as_ref()
        .map(|record| record.owner_kind.as_str().to_string());
    let local_gateway = if let Some(record) = &owner {
        if record.control_endpoint.is_some() {
            request_ensure_local_gateway(&config.home_dir)?
        } else if let Some(gateway) = record.local_gateway.clone() {
            gateway
        } else {
            return Err(VibexError::conflict(
                "server_home_gateway_unavailable",
                "the current home owner has no local gateway and no control channel",
            ));
        }
    } else if let Some(state) = read_server_state(config)?
        && process_matches(state.pid)
        && probe_health(config, state.port) == "ok"
        && let Some(gateway) = synthesized_server_gateway(config, state.port)
    {
        gateway
    } else {
        return Err(VibexError::conflict(
            "server_home_gateway_unavailable",
            "no running home owner exposes an attachable local gateway",
        ));
    };

    if json {
        let payload = HomeGatewayJson {
            schema_version: HOME_GATEWAY_SCHEMA_VERSION,
            owner_kind,
            local_gateway,
        };
        println!(
            "{}",
            serde_json::to_string(&payload).map_err(|_| {
                VibexError::storage(
                    "server_home_gateway_encode_failed",
                    "home gateway response could not be encoded",
                )
            })?
        );
    } else {
        if let Some(kind) = owner_kind {
            println!("owner_kind={kind}");
        }
        println!("local_gateway_port={}", local_gateway.port);
        println!("local_gateway_endpoint={}", local_gateway.endpoint);
        println!("tls_mode={}", local_gateway.tls_mode);
        println!("pinned_certificate={}", local_gateway.pinned_certificate);
    }
    Ok(())
}

fn print_help() {
    println!("vibex-server {VERSION}");
    println!(
        "Usage: vibex-server [serve|status|stop|home|pairing-code|revoke|config-check|tui|worker|peer]"
    );
    println!("  --agent-delegation-mcp                run the Agent delegation MCP stdio sidecar");
    println!("  --browser-mcp                         run the embedded browser MCP stdio sidecar");
    println!(
        "  --computer-helper                     run the computer-use engine helper (spawned by the runtime)"
    );
    println!("  --computer-mcp                        run the computer-use MCP stdio sidecar");
    println!("  --office-mcp                          run the Office document MCP stdio sidecar");
    println!("  computer <command>                    drive the desktop of a running runtime");
    println!("  serve [--no-pairing] [--webhook-bind ADDR]");
    println!("                                       run the authoritative headless runtime");
    println!("  pairing-code [--permission full-control] [--ttl-ms N] [--json]");
    println!("                                       mint a one-time code plus its pairing link");
    println!("  pairing-code --compute-worker [--ttl-ms N] [--json]");
    println!("                                       mint a code that pairs a compute worker only");
    println!("  pairing-code --peer-instance [--permission full-control] [--ttl-ms N] [--json]");
    println!("                                       mint a code that pairs a peer Vibex runtime");
    println!("  status [--json]                      report runtime state and loopback health");
    println!("  stop                                 stop the runtime owned by this home");
    println!("  home inspect [--json]                inspect who owns VIBEX_HOME and its activity");
    println!("  home yield [--force] [--requester NAME] [--timeout-ms N] [--json]");
    println!(
        "                                       ask the current home owner to release the lock"
    );
    println!(
        "  home ensure-gateway [--json]         ensure the current owner exposes a loopback gateway"
    );
    println!("  revoke DEVICE_ID [--reason TEXT]     revoke a paired device");
    worker::print_help();
    peer_cli::print_help();
    im_cli::print_help();
    operator_cli::print_help();
    println!("  config-check                          validate VIBEX_* deployment settings");
    println!("  tui [--local]                        run the terminal client; attaches to a");
    println!(
        "                                        running daemon, or hosts the runtime with --local"
    );
    println!("Environment: VIBEX_HOME, VIBEX_DB_PATH, VIBEX_BIND_ADDR, VIBEX_DEPLOYMENT_MODE,");
    println!("  VIBEX_PUBLIC_HOST, VIBEX_ALLOWED_HOSTS, VIBEX_ALLOWED_ORIGINS, VIBEX_TLS_MODE,");
    println!("  VIBEX_TLS_CERT_FILE, VIBEX_TLS_KEY_FILE, VIBEX_OPERATOR_*, VIBEX_WEBHOOK_BIND,");
    println!(
        "  VIBEX_GITHUB_WEBHOOK_SECRET, VIBEX_GITLAB_WEBHOOK_TOKEN, VIBEX_FORGEJO_WEBHOOK_SECRET,"
    );
    println!("  and VIBEX_*_LIMIT settings.");
    println!("VIBEX_TLS_MODE=pinned_certificate serves a self-signed certificate derived from the");
    println!("  runtime identity, so no CA is needed on the client; VIBEX_PUBLIC_HOST should then");
    println!("  name the address clients reach, for example 192.168.1.10:8765.");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairing_payload() -> PairingJson {
        PairingJson {
            schema_version: PAIRING_SCHEMA_VERSION,
            server_id: "server-test".to_string(),
            server_version: VERSION,
            pairing_code: "123-456-789".to_string(),
            pairing_link: "vibex://pair#/code/secret".to_string(),
            tls_certificate_der: Some("certificate".to_string()),
            endpoint: "https://127.0.0.1:8765".to_string(),
            expires_at_ms: 42,
            device_role: None,
        }
    }

    #[test]
    fn pairing_json_debug_hides_the_one_time_secret() {
        let debug = format!("{:?}", pairing_payload());
        assert!(!debug.contains("123-456-789"));
        assert!(!debug.contains("vibex://pair"));
        assert!(debug.contains("server-test"));
    }

    #[test]
    fn status_json_has_the_stable_schema() {
        let payload = StatusJson {
            schema_version: STATUS_SCHEMA_VERSION,
            running: true,
            pid: Some(7),
            port: 8765,
            version: VERSION.to_string(),
            home: "/tmp/vibex".to_string(),
            health: "ok",
            owner_kind: None,
            local_gateway_port: None,
            attachable: None,
            controllable: None,
        };
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&payload).unwrap()).unwrap();
        assert_eq!(value["schemaVersion"], "vibex-server-status.v1");
        assert_eq!(value["running"], true);
        assert_eq!(value["pid"], 7);
        assert_eq!(value["port"], 8765);
        assert_eq!(value["health"], "ok");
        assert!(value.get("ownerKind").is_none());
    }

    #[test]
    fn a_bare_server_process_counts_as_serve() {
        assert!(command_is_serve(&[b"vibex-server".as_slice()]));
        assert!(command_is_serve(&[
            b"/opt/vibex-server".as_slice(),
            b"serve".as_slice(),
            b"--no-pairing".as_slice()
        ]));
        assert!(command_is_serve(&[
            b"/Applications/Vibex Desktop.app/Contents/MacOS/vibex-server".as_slice()
        ]));
        assert!(!command_is_serve(&[
            b"/opt/vibex-server".as_slice(),
            b"tui".as_slice()
        ]));
        assert!(!command_is_serve(&[
            b"/opt/vibex-server".as_slice(),
            b"--help".as_slice()
        ]));
        assert!(!command_is_serve(&[
            b"/usr/bin/not-vibex-server".as_slice(),
            b"serve".as_slice()
        ]));
        assert!(!command_is_serve(&[b"not-vibex-server".as_slice()]));
        assert!(!command_is_serve(&[
            b"/opt/vibex-server-helper".as_slice(),
            b"serve".as_slice()
        ]));
    }

    #[test]
    fn ps_command_is_serve_handles_macos_paths_with_spaces_and_boundaries() {
        assert!(ps_command_is_serve("vibex-server"));
        assert!(ps_command_is_serve("vibex-server serve --no-pairing"));
        assert!(ps_command_is_serve(
            "/Applications/Vibex Desktop.app/Contents/MacOS/vibex-server"
        ));
        assert!(ps_command_is_serve(
            "/Applications/Vibex Desktop.app/Contents/MacOS/vibex-server serve"
        ));
        assert!(ps_command_is_serve(
            "  /Applications/Vibex Desktop.app/Contents/MacOS/vibex-server serve --no-pairing\n"
        ));
        assert!(ps_command_is_serve(
            "/opt/vibex-server/bin/vibex-server serve"
        ));
        assert!(!ps_command_is_serve(
            "/Users/Jane Doe/bin/vibex-server status"
        ));
        assert!(!ps_command_is_serve(
            "/usr/local/bin/not-vibex-server serve"
        ));
        assert!(!ps_command_is_serve("not-vibex-server serve"));
        assert!(!ps_command_is_serve(
            "/Applications/Vibex Desktop.app/Contents/MacOS/vibex-server-helper serve"
        ));
        assert!(!ps_command_is_serve("cat /opt/vibex-server"));
        assert!(!ps_command_is_serve("/bin/sh -c /opt/vibex-server serve"));
        assert!(!ps_command_is_serve(
            "/opt/vibex-server --config /etc/vibex-server"
        ));
    }

    #[test]
    fn a_locked_home_without_a_live_server_state_reports_locked_not_ok() {
        let config = DesktopRuntimeConfig::isolated_preview(
            std::env::temp_dir().join("vibex-server-status-test"),
        );
        let (running, pid, port, health) = classify_status(None, false, true, None, &config);
        assert!(running);
        assert_eq!(pid, None);
        assert_eq!(port, 0);
        assert_eq!(health, "locked");

        let (running, pid, port, health) = classify_status(None, false, true, Some(4242), &config);
        assert!(running);
        assert_eq!(pid, Some(4242));
        assert_eq!(port, configured_port(&config));
        assert_eq!(health, "starting");

        let (running, pid, port, health) = classify_status(None, false, false, None, &config);
        assert!(!running);
        assert_eq!(pid, None);
        assert_eq!(port, configured_port(&config));
        assert_eq!(health, "stopped");
    }

    #[test]
    fn compute_worker_pairing_code_is_its_own_action() {
        assert!(matches!(
            Command::parse(vec!["pairing-code".to_string()]).unwrap(),
            Command::PairingCode {
                compute_worker: false,
                ..
            }
        ));
        assert!(matches!(
            Command::parse(vec![
                "pairing-code".to_string(),
                "--compute-worker".to_string(),
                "--json".to_string()
            ])
            .unwrap(),
            Command::PairingCode {
                compute_worker: true,
                json: true,
                ..
            }
        ));
        let conflict = Command::parse(vec![
            "pairing-code".to_string(),
            "--compute-worker".to_string(),
            "--permission".to_string(),
            "full-control".to_string(),
        ])
        .unwrap_err();
        assert_eq!(conflict.code, "server_pairing_permission_conflict");
    }

    #[test]
    fn peer_instance_pairing_code_parses_and_rejects_compute_worker_conflict() {
        assert!(matches!(
            Command::parse(vec![
                "pairing-code".to_string(),
                "--peer-instance".to_string(),
                "--json".to_string(),
            ])
            .unwrap(),
            Command::PairingCode {
                compute_worker: false,
                peer_instance: true,
                json: true,
                ..
            }
        ));
        let conflict = Command::parse(vec![
            "pairing-code".to_string(),
            "--compute-worker".to_string(),
            "--peer-instance".to_string(),
        ])
        .unwrap_err();
        assert_eq!(conflict.code, "server_pairing_role_conflict");
    }

    #[test]
    fn command_parsing_accepts_json_and_stop() {
        assert!(matches!(
            Command::parse(vec!["status".to_string(), "--json".to_string()]).unwrap(),
            Command::Status { json: true }
        ));
        assert!(matches!(
            Command::parse(vec!["stop".to_string()]).unwrap(),
            Command::Stop
        ));
        assert!(matches!(
            Command::parse(vec!["pairing-code".to_string(), "--json".to_string()]).unwrap(),
            Command::PairingCode { json: true, .. }
        ));
        assert!(matches!(
            Command::parse(vec![
                "home".to_string(),
                "inspect".to_string(),
                "--json".to_string()
            ])
            .unwrap(),
            Command::Home(HomeCommand::Inspect { json: true })
        ));
        assert!(matches!(
            Command::parse(vec![
                "home".to_string(),
                "yield".to_string(),
                "--force".to_string(),
                "--requester".to_string(),
                "ssh-remote".to_string(),
                "--timeout-ms".to_string(),
                "9000".to_string(),
                "--json".to_string(),
            ])
            .unwrap(),
            Command::Home(HomeCommand::Yield {
                json: true,
                force: true,
                timeout_ms: 9000,
                ..
            })
        ));
        assert!(matches!(
            Command::parse(vec![
                "home".to_string(),
                "ensure-gateway".to_string(),
                "--json".to_string()
            ])
            .unwrap(),
            Command::Home(HomeCommand::EnsureGateway { json: true })
        ));
    }

    #[test]
    fn server_state_guard_install_writes_atomically_with_private_permissions() {
        let temp = tempfile::tempdir().unwrap();
        let home_dir = temp.path().join("home");
        let config = DesktopRuntimeConfig::isolated_preview(home_dir.clone());
        let state_path = server_state_path(&config);

        {
            let _guard = ServerStateGuard::install(&config, 8765).unwrap();
            let raw = fs::read(&state_path).unwrap();
            let parsed: ServerState = serde_json::from_slice(&raw).unwrap();
            assert_eq!(parsed.pid, std::process::id());
            assert_eq!(parsed.port, 8765);
            assert_eq!(parsed.version, VERSION);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = fs::metadata(&state_path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "server-state.json must be owner-only 0600");
            }

            let leftovers: Vec<_> = fs::read_dir(&home_dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
                .collect();
            assert!(
                leftovers.is_empty(),
                "unexpected temp files left behind: {leftovers:?}"
            );
        }

        assert!(
            !state_path.exists(),
            "dropping ServerStateGuard should clean up its own server-state.json"
        );
    }

    #[cfg(unix)]
    #[test]
    fn server_state_atomic_write_refuses_to_traverse_planted_tmp_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let temp = tempfile::tempdir().unwrap();
        let home_dir = temp.path().join("home");
        fs::create_dir_all(&home_dir).unwrap();
        let victim = temp.path().join("victim.txt");
        fs::write(&victim, b"untouched").unwrap();

        let state_path = home_dir.join(SERVER_STATE_FILE);
        let pid = std::process::id();
        let planted_tmp = home_dir.join(format!(".{SERVER_STATE_FILE}.tmp.{pid}.0"));
        symlink(&victim, &planted_tmp).unwrap();

        let counter = AtomicU64::new(0);
        write_server_state_atomic_with_counter(&state_path, br#"{"ok":true}"#, &counter).unwrap();

        assert_eq!(
            fs::read(&victim).unwrap(),
            b"untouched",
            "planted .tmp symlink target must never be modified"
        );
        assert_eq!(fs::read(&state_path).unwrap(), br#"{"ok":true}"#);
        let mode = fs::metadata(&state_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(
            counter.load(Ordering::Relaxed) >= 2,
            "create_new retry loop should have skipped the planted seq=0 symlink"
        );

        // If every retry slot is occupied by a symlink, fail cleanly without
        // modifying any target or leaving new files behind.
        let blocked_dir = temp.path().join("blocked");
        fs::create_dir_all(&blocked_dir).unwrap();
        for seq in 0..64u64 {
            let slot = blocked_dir.join(format!(".{SERVER_STATE_FILE}.tmp.{pid}.{seq}"));
            symlink(&victim, &slot).unwrap();
        }
        let blocked_state = blocked_dir.join(SERVER_STATE_FILE);
        let err = write_server_state_atomic_with_counter(
            &blocked_state,
            br#"{"ok":false}"#,
            &AtomicU64::new(0),
        )
        .unwrap_err();
        assert_eq!(err.code, "server_state_write_failed");
        assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        assert!(!blocked_state.exists());
    }

    #[test]
    fn server_state_guard_cleans_up_temp_file_when_rename_fails() {
        let temp = tempfile::tempdir().unwrap();
        let home_dir = temp.path().join("home");
        let config = DesktopRuntimeConfig::isolated_preview(home_dir.clone());
        let state_path = server_state_path(&config);
        fs::create_dir_all(&state_path).unwrap();

        let err = match ServerStateGuard::install(&config, 8765) {
            Ok(_) => panic!("installing over a directory must fail"),
            Err(err) => err,
        };
        assert_eq!(err.code, "server_state_commit_failed");

        let leftovers: Vec<_> = fs::read_dir(&home_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "rename failure must clean up temporary sibling files: {leftovers:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bounded_probe_command_captures_normal_output_and_feeds_ps_matcher() {
        let mut command = std::process::Command::new("/bin/sh");
        command.args([
            "-c",
            "printf '/Applications/Vibex Desktop.app/Contents/MacOS/vibex-server serve\\n'",
        ]);
        let stdout =
            run_bounded_probe_command(command, PS_PROBE_TIMEOUT, PS_PROBE_MAX_STDOUT_BYTES)
                .expect("normal probe command must succeed");
        assert!(ps_command_is_serve(&stdout));

        let mut failing = std::process::Command::new("/bin/sh");
        failing.args(["-c", "printf 'vibex-server serve\\n'; exit 1"]);
        assert!(
            run_bounded_probe_command(failing, PS_PROBE_TIMEOUT, PS_PROBE_MAX_STDOUT_BYTES)
                .is_none(),
            "non-zero exit must return None"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bounded_probe_command_caps_and_drains_oversized_stdout_without_sigpipe() {
        let temp = tempfile::tempdir().unwrap();
        let sentinel = temp.path().join("completed");
        let mut command = std::process::Command::new("/bin/sh");
        // Write 256 KiB (> 64 KiB cap and larger than typical pipe buffers)
        // before creating the sentinel file; if the reader closed early, the
        // writer would fail with SIGPIPE before touching the sentinel.
        command.args([
            "-c",
            &format!(
                "dd if=/dev/zero bs=1024 count=256 2>/dev/null | tr '\\0' 'a' && printf ok > \"{}\"",
                sentinel.display()
            ),
        ]);
        let stdout =
            run_bounded_probe_command(command, PS_PROBE_TIMEOUT, PS_PROBE_MAX_STDOUT_BYTES)
                .expect("oversized stdout must be drained cleanly without blocking or SIGPIPE");
        assert_eq!(stdout.len(), PS_PROBE_MAX_STDOUT_BYTES);
        assert!(stdout.bytes().all(|byte| byte == b'a'));
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "ok");
    }

    #[cfg(unix)]
    #[test]
    fn bounded_probe_command_kills_and_reaps_hung_process_on_timeout() {
        let temp = tempfile::tempdir().unwrap();
        let pid_file = temp.path().join("hung.pid");
        let mut command = std::process::Command::new("/bin/sh");
        command.args([
            "-c",
            &format!(
                "printf '%s\\n' \"$$\" > \"{}\"; exec sleep 30",
                pid_file.display()
            ),
        ]);

        let started = Instant::now();
        let output = run_bounded_probe_command(
            command,
            Duration::from_millis(250),
            PS_PROBE_MAX_STDOUT_BYTES,
        );
        let elapsed = started.elapsed();

        assert!(output.is_none(), "hung probe command must time out to None");
        assert!(
            elapsed < Duration::from_secs(2),
            "hung probe command should terminate promptly on timeout (took {elapsed:?})"
        );

        let pid: u32 = fs::read_to_string(&pid_file)
            .expect("hung child should have recorded its PID")
            .trim()
            .parse()
            .expect("valid PID");
        assert!(
            !process_is_alive(pid),
            "timed-out probe child {pid} must be killed and reaped"
        );
    }

    #[test]
    fn yield_waiters_mutex_recovers_after_poison() {
        let waiters = Arc::new(StdMutex::new(Vec::<std::sync::mpsc::Sender<()>>::new()));
        let (tx1, rx1) = std::sync::mpsc::channel();
        register_yield_waiter(&waiters, tx1);

        let poisoned_ref = Arc::clone(&waiters);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_ref.lock().unwrap();
            panic!("intentional yield_waiters poison");
        })
        .join();
        assert!(waiters.is_poisoned());

        let (tx2, rx2) = std::sync::mpsc::channel();
        register_yield_waiter(&waiters, tx2);
        notify_yield_waiters(&waiters);

        assert!(rx1.try_recv().is_ok(), "pre-poison waiter must be notified");
        assert!(
            rx2.try_recv().is_ok(),
            "post-poison waiter must be notified"
        );
    }

    #[test]
    fn read_server_state_rejects_symlinks_and_dirs_and_cleans_oversized_regular_files() {
        let temp = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_preview(temp.path());
        fs::create_dir_all(&config.home_dir).unwrap();
        let state_path = server_state_path(&config);

        // Missing file returns Ok(None).
        assert!(read_server_state(&config).unwrap().is_none());

        // Valid regular state file loads cleanly.
        let valid_state = ServerState {
            pid: 4242,
            port: 8791,
            version: VERSION.to_string(),
            started_at_ms: 1_700_000_000_000,
        };
        let valid_bytes = serde_json::to_vec(&valid_state).unwrap();
        fs::write(&state_path, &valid_bytes).unwrap();
        let loaded = read_server_state(&config)
            .unwrap()
            .expect("valid state must load");
        assert_eq!(loaded.pid, 4242);
        assert_eq!(loaded.port, 8791);

        // Oversized regular file is treated as corrupt and cleaned up.
        fs::write(&state_path, vec![b' '; SERVER_STATE_MAX_BYTES as usize + 1]).unwrap();
        assert!(read_server_state(&config).unwrap().is_none());
        assert!(
            !state_path.exists(),
            "oversized regular state file should be removed"
        );

        // Directory at state path returns storage error and is NOT removed.
        fs::create_dir(&state_path).unwrap();
        let dir_err = read_server_state(&config).expect_err("directory must fail");
        assert_eq!(dir_err.code, "server_state_read_failed");
        assert!(state_path.is_dir(), "directory must not be unlinked");
        fs::remove_dir(&state_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let target = temp.path().join("target-state.json");
            fs::write(&target, &valid_bytes).unwrap();
            symlink(&target, &state_path).unwrap();

            let link_err = read_server_state(&config).expect_err("symlink must fail");
            assert_eq!(link_err.code, "server_state_read_failed");
            assert!(
                fs::symlink_metadata(&state_path)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "symlink must not be unlinked by read_server_state"
            );
            assert_eq!(fs::read(&target).unwrap(), valid_bytes);

            // Dropping ServerStateGuard must not remove a symlink replacement either.
            let guard = ServerStateGuard {
                path: state_path.clone(),
                pid: 4242,
            };
            drop(guard);
            assert!(
                fs::symlink_metadata(&state_path)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "ServerStateGuard::drop must not remove a symlink"
            );
        }
    }

    #[test]
    fn read_lock_owner_metadata_rejects_symlinks_and_oversized_files() {
        let temp = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_preview(temp.path());
        fs::create_dir_all(&config.home_dir).unwrap();
        let lock_path = config.home_dir.join(DESKTOP_RUNTIME_LOCK_FILE);

        let valid_lock = br#"{"applicationId":"vibex-server","processId":12345}"#;
        fs::write(&lock_path, valid_lock).unwrap();
        let owner = read_lock_owner_metadata(&config).expect("valid lock file loads");
        assert_eq!(owner.application_id, "vibex-server");
        assert_eq!(owner.process_id, 12345);

        // Oversized lock file is rejected without reading unbounded data.
        fs::write(&lock_path, vec![b' '; SERVER_STATE_MAX_BYTES as usize + 1]).unwrap();
        assert!(read_lock_owner_metadata(&config).is_none());
        fs::remove_file(&lock_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let target = temp.path().join("target-lock.json");
            fs::write(&target, valid_lock).unwrap();
            symlink(&target, &lock_path).unwrap();
            assert!(
                read_lock_owner_metadata(&config).is_none(),
                "symlinked lock file must be rejected"
            );
        }
    }

    #[test]
    fn serve_command_scrubs_transient_ssh_session_env_while_tui_preserves_it() {
        assert_eq!(
            TRANSIENT_SSH_SESSION_ENV_VARS,
            ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        );
        assert!(should_scrub_transient_ssh_env(
            &Command::parse(Vec::new()).unwrap()
        ));
        assert!(should_scrub_transient_ssh_env(
            &Command::parse(vec!["serve".to_string(), "--no-pairing".to_string()]).unwrap()
        ));
        for args in [
            vec!["tui".to_string()],
            vec!["tui".to_string(), "--local".to_string()],
            vec!["status".to_string(), "--json".to_string()],
            vec!["stop".to_string()],
            vec!["config-check".to_string()],
        ] {
            let cmd = Command::parse(args).unwrap();
            assert!(
                !should_scrub_transient_ssh_env(&cmd),
                "non-serve command {cmd:?} must keep SSH env intact"
            );
        }
    }
}
