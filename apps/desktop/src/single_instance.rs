//! One desktop window per runtime home.
//!
//! The runtime home lock (`.vibex-runtime.lock`) already makes a second runtime
//! owner impossible, but it fails *after* the second shell has opened its own
//! window: the reader gets a "local runtime could not start" screen reporting
//! `desktop_runtime_home_locked` instead of the Vibex they were already using.
//! Opening Vibex again is a request to *see* that window, so the shell answers
//! it before it builds anything:
//!
//! * the first launch takes `<home>/.vibex-desktop-shell.lock`, binds a
//!   loopback activation listener, and records its address and a per-launch
//!   token in `<home>/.vibex-desktop-shell.json` (owner-only);
//! * every later launch finds the lock taken, asks the recorded listener to
//!   come forward, waits for the acknowledgement, and exits without opening a
//!   window.
//!
//! The port and token travel through that private file rather than a fixed
//! port, so the three channels (preview / RC / stable) never contend, and
//! another local user cannot drive the running window.
//!
//! The lock is advisory and process-scoped, so a crashed shell releases it
//! without cleanup and the next launch simply becomes the primary. A stale
//! record that outlives a crash is ignored: a launch that cannot reach the
//! listener starts normally, and the runtime's own retry and error screen then
//! explain the home it could not take.
//!
//! A home owned by something that is not this desktop shell — the TUI in
//! authority mode, or `vibex-server` — is *not* this module's business: the
//! shell lock is free, the launch continues, and the runtime still reports
//! `desktop_runtime_home_locked` with the screen that explains it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc as tokio_mpsc;
use uuid::Uuid;
use vibex_core::unix_timestamp_ms;
use vibex_desktop_runtime::DesktopRuntimeConfig;

/// The shell-wide lock a live workbench holds for its lifetime.
pub const SHELL_LOCK_FILE: &str = ".vibex-desktop-shell.lock";
/// The record a later launch reads to reach the live shell.
pub const SHELL_ENDPOINT_FILE: &str = ".vibex-desktop-shell.json";
const ENDPOINT_SCHEMA_VERSION: &str = "vibex-desktop-shell.v1";
const ACTIVATION_SCHEMA_VERSION: &str = "vibex-desktop-shell-activation.v1";
/// How long one activation round trip may take. The listener is bound before
/// the record is published, so a healthy shell answers almost at once.
const ACTIVATION_TIMEOUT: Duration = Duration::from_millis(750);
const ACTIVATION_ATTEMPTS: u32 = 8;
const ACTIVATION_RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_ACTIVATION_LINE_BYTES: u64 = 4 * 1024;
const MAX_SHELL_ENDPOINT_BYTES: usize = 64 * 1024;
/// Bound concurrent activation handlers so idle local sockets cannot
/// head-of-line-block a legitimate second launch or spawn unbounded threads.
const MAX_CONCURRENT_ACTIVATION_CLIENTS: usize = 8;
const LISTENER_WAKE_TIMEOUT: Duration = Duration::from_millis(50);

static ENDPOINT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// What this launch should do about the home it was started for.
#[derive(Debug)]
pub enum LaunchClaim {
    /// No other shell owns the home: this process is the workbench, and it
    /// answers later launches through the returned handle.
    Primary(ShellClaim),
    /// Another live shell owns the home and has been asked to come forward.
    /// This process must exit without a window.
    Attached,
    /// Launch without claiming the home: the single-instance escape hatch is
    /// set, or the live shell could not be reached and the runtime's own home
    /// lock has to explain itself instead.
    Unguarded,
}

/// The primary shell's ownership of one runtime home.
///
/// Keeping the claim separate from the GPUI global (which just holds it alive)
/// is what lets a test exercise the launch decision without starting an
/// application.
#[derive(Debug)]
pub struct ShellClaim {
    endpoint: ShellEndpoint,
    endpoint_path: PathBuf,
    /// Held for the lifetime of the shell; the kernel releases the lock when
    /// the process exits, including after a crash.
    lock: File,
    activations: tokio_mpsc::UnboundedReceiver<()>,
    activation_listener: ActivationListener,
}

/// RAII handle for the loopback activation accept thread so both normal
/// `ShellClaim` drops and `write_endpoint` failures shut the listener down
/// cleanly without leaking the thread or loopback port.
#[derive(Debug)]
struct ActivationListener {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ActivationListener {
    fn spawn(
        listener: TcpListener,
        token: String,
        sender: tokio_mpsc::UnboundedSender<()>,
    ) -> io::Result<Self> {
        let addr = listener.local_addr()?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_for_thread = Arc::clone(&shutdown);
        let thread = std::thread::Builder::new()
            .name("vibex-shell-activation".to_string())
            .spawn(move || {
                serve_activations(listener, token, sender, shutdown_for_thread, addr);
            })?;
        Ok(Self {
            addr,
            shutdown,
            thread: Some(thread),
        })
    }

    fn shutdown(&mut self) {
        let was_shutdown = self.shutdown.swap(true, Ordering::AcqRel);
        let Some(thread) = self.thread.take() else {
            return;
        };
        if !was_shutdown {
            if wake_activation_listener(self.addr) {
                let _ = thread.join();
            }
        } else {
            let _ = thread.join();
        }
    }
}

impl Drop for ActivationListener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn wake_activation_listener(addr: SocketAddr) -> bool {
    match TcpStream::connect_timeout(&addr, LISTENER_WAKE_TIMEOUT) {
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

struct ClientSlotGuard {
    active: Arc<AtomicUsize>,
}

impl ClientSlotGuard {
    fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                if current < MAX_CONCURRENT_ACTIVATION_CLIENTS {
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

impl Drop for ClientSlotGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Where the live shell answers, as later launches read it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellEndpoint {
    schema_version: String,
    application_id: String,
    process_id: u32,
    port: u16,
    token: String,
    started_at_ms: i64,
}

/// One launch asking the live shell to come forward.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivationRequest {
    schema_version: String,
    token: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivationResponse {
    schema_version: String,
    status: String,
}

impl ActivationResponse {
    fn new(status: &str) -> Self {
        Self {
            schema_version: ACTIVATION_SCHEMA_VERSION.to_string(),
            status: status.to_string(),
        }
    }
}

impl ShellClaim {
    fn claim(config: &DesktopRuntimeConfig) -> io::Result<Option<Self>> {
        fs::create_dir_all(&config.home_dir)?;
        let lock = open_private(&config.home_dir.join(SHELL_LOCK_FILE))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let endpoint = ShellEndpoint {
            schema_version: ENDPOINT_SCHEMA_VERSION.to_string(),
            application_id: config.application_id.clone(),
            process_id: std::process::id(),
            port: listener.local_addr()?.port(),
            token: new_token(),
            started_at_ms: unix_timestamp_ms(),
        };
        // The listener is answering before the record exists, so a launch that
        // reads the record never dials a port nobody is listening on.
        let (sender, activations) = tokio_mpsc::unbounded_channel();
        let activation_listener =
            ActivationListener::spawn(listener, endpoint.token.clone(), sender)?;

        let endpoint_path = config.home_dir.join(SHELL_ENDPOINT_FILE);
        // Publishing the record is what lets the next launch find this window,
        // so a shell that cannot publish it must not pretend to be the primary:
        // returning the error drops both the activation listener and the lock.
        write_endpoint(&endpoint_path, &endpoint)?;
        Ok(Some(Self {
            endpoint,
            endpoint_path,
            lock,
            activations,
            activation_listener,
        }))
    }

    fn take_activations(&mut self) -> tokio_mpsc::UnboundedReceiver<()> {
        std::mem::replace(&mut self.activations, tokio_mpsc::unbounded_channel().1)
    }
}

impl Drop for ShellClaim {
    fn drop(&mut self) {
        // A successor may already have replaced the record before this shell
        // shut down; only a non-symlink regular file matching both our token
        // and the opened file identity is unlinked.
        remove_owned_endpoint_if_matching(&self.endpoint_path, &self.endpoint.token);
        self.activation_listener.shutdown();
        let _ = self.lock.unlock();
    }
}

fn read_regular_file_nofollow_bounded(
    path: &Path,
    max_bytes: usize,
) -> io::Result<(Vec<u8>, fs::Metadata)> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "shell endpoint must be a regular file",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }

    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "shell endpoint must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (meta.dev(), meta.ino()) != (lstat.dev(), lstat.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "shell endpoint changed during open",
            ));
        }
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shell endpoint exceeds size limit",
        ));
    }

    let initial_cap = meta.len().min(max_bytes as u64) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shell endpoint exceeds size limit",
        ));
    }
    Ok((bytes, meta))
}

fn remove_owned_endpoint_if_matching(path: &Path, expected_token: &str) {
    let Ok((raw, opened_meta)) = read_regular_file_nofollow_bounded(path, MAX_SHELL_ENDPOINT_BYTES)
    else {
        return;
    };
    let Ok(endpoint) = serde_json::from_slice::<ShellEndpoint>(&raw) else {
        return;
    };
    if endpoint.token != expected_token {
        return;
    }
    let Ok(current_lstat) = fs::symlink_metadata(path) else {
        return;
    };
    if current_lstat.file_type().is_symlink() || !current_lstat.is_file() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (current_lstat.dev(), current_lstat.ino()) != (opened_meta.dev(), opened_meta.ino()) {
            return;
        }
    }
    #[cfg(not(unix))]
    let _ = opened_meta;
    let _ = fs::remove_file(path);
}

/// Claims this launch for the shell that owns `config.home_dir`.
pub fn claim_launch(config: &DesktopRuntimeConfig) -> LaunchClaim {
    if !single_instance_enabled() {
        return LaunchClaim::Unguarded;
    }
    match ShellClaim::claim(config) {
        Ok(Some(claim)) => LaunchClaim::Primary(claim),
        Ok(None) => match notify_with(
            &config.home_dir,
            ACTIVATION_ATTEMPTS,
            ACTIVATION_RETRY_DELAY,
        ) {
            NotifyOutcome::Activated => LaunchClaim::Attached,
            // Something holds the lock but will not take a request from us. A
            // silent no-op would leave the reader with nothing at all, so this
            // falls back to the normal launch and its explanation.
            NotifyOutcome::Unreachable => {
                eprintln!(
                    "vibex-desktop: the running Vibex shell did not answer its activation \
                     channel; opening this launch instead"
                );
                LaunchClaim::Unguarded
            }
        },
        Err(error) => {
            // A home that cannot hold the shell lock is a home the runtime is
            // about to report on anyway; the window must still open so that
            // report is visible.
            eprintln!("vibex-desktop: single-instance launch handling unavailable: {error}");
            LaunchClaim::Unguarded
        }
    }
}

/// Keeps the claim for the process lifetime and forwards every activation
/// request to the running workbench.
pub fn install(mut claim: ShellClaim, cx: &mut App) {
    let activations = claim.take_activations();
    cx.set_global(ShellClaimGlobal { _claim: claim });
    cx.spawn(async move |cx| {
        let mut activations = activations;
        while activations.recv().await.is_some() {
            cx.update(crate::system_tray::handle_second_launch);
        }
    })
    .detach();
}

/// The claim lives in a global so the lock and the record stay held for as long
/// as the process does, without threading a handle through every call site.
struct ShellClaimGlobal {
    _claim: ShellClaim,
}

impl Global for ShellClaimGlobal {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotifyOutcome {
    /// The live shell accepted the request and is coming forward.
    Activated,
    /// No live shell answered within the attempt budget.
    Unreachable,
}

fn notify_with(home: &Path, attempts: u32, delay: Duration) -> NotifyOutcome {
    let path = home.join(SHELL_ENDPOINT_FILE);
    let mut unanswered = 0;
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(delay);
        }
        let endpoint = match read_endpoint(&path) {
            Ok(Some(endpoint)) => endpoint,
            // The primary publishes the record right after taking the lock; a
            // launch that arrives a moment early simply tries again.
            Ok(None) => continue,
            Err(()) => return NotifyOutcome::Unreachable,
        };
        match send_activation(&endpoint) {
            Ok(true) => return NotifyOutcome::Activated,
            // Either the record was replaced under us or the port is dead. A
            // fresh read and one more try covers both; a third failure would
            // only keep the reader waiting on a shell that cannot answer.
            Ok(false) | Err(_) => {
                unanswered += 1;
                if unanswered >= 2 {
                    return NotifyOutcome::Unreachable;
                }
            }
        }
    }
    NotifyOutcome::Unreachable
}

fn read_endpoint(path: &Path) -> Result<Option<ShellEndpoint>, ()> {
    let (raw, _meta) = match read_regular_file_nofollow_bounded(path, MAX_SHELL_ENDPOINT_BYTES) {
        Ok(result) => result,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let endpoint: ShellEndpoint = serde_json::from_slice(&raw).map_err(|_| ())?;
    if endpoint.schema_version != ENDPOINT_SCHEMA_VERSION || endpoint.port == 0 {
        return Err(());
    }
    Ok(Some(endpoint))
}

fn send_activation(endpoint: &ShellEndpoint) -> io::Result<bool> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, ACTIVATION_TIMEOUT)?;
    stream.set_read_timeout(Some(ACTIVATION_TIMEOUT))?;
    stream.set_write_timeout(Some(ACTIVATION_TIMEOUT))?;
    let request = ActivationRequest {
        schema_version: ACTIVATION_SCHEMA_VERSION.to_string(),
        token: endpoint.token.clone(),
    };
    serde_json::to_writer(&mut stream, &request)?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let line = read_bounded_line(&mut reader)?;
    let response: ActivationResponse = serde_json::from_str(&line)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "malformed activation answer"))?;
    if response.schema_version != ACTIVATION_SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected activation answer schema",
        ));
    }
    Ok(response.status == "accepted")
}

fn serve_activations(
    listener: TcpListener,
    token: String,
    sender: tokio_mpsc::UnboundedSender<()>,
    shutdown: Arc<AtomicBool>,
    listen_addr: SocketAddr,
) {
    let active_clients = Arc::new(AtomicUsize::new(0));
    loop {
        if shutdown.load(Ordering::Acquire) || sender.is_closed() {
            break;
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if shutdown.load(Ordering::Acquire) || sender.is_closed() {
                    break;
                }
                continue;
            }
        };
        if shutdown.load(Ordering::Acquire) || sender.is_closed() {
            break;
        }
        let Some(slot) = ClientSlotGuard::try_acquire(&active_clients) else {
            drop(stream);
            continue;
        };
        let token = token.clone();
        let sender = sender.clone();
        let shutdown_for_worker = Arc::clone(&shutdown);
        let _ = std::thread::Builder::new()
            .name("vibex-shell-activation-client".to_string())
            .spawn(move || {
                let _slot = slot;
                if !serve_activation(stream, &token, &sender) {
                    // The workbench dropped the receiver: nothing can be brought
                    // forward anymore, so shut down and wake the accept loop.
                    if !shutdown_for_worker.swap(true, Ordering::AcqRel) {
                        let _ = wake_activation_listener(listen_addr);
                    }
                }
            });
    }
}

/// Answers one connection. Returns false only when the shell is going away.
fn serve_activation(
    mut stream: TcpStream,
    token: &str,
    sender: &tokio_mpsc::UnboundedSender<()>,
) -> bool {
    let _ = stream.set_read_timeout(Some(ACTIVATION_TIMEOUT));
    let _ = stream.set_write_timeout(Some(ACTIVATION_TIMEOUT));
    let authorized = read_activation_token(&stream).is_some_and(|candidate| {
        // Constant-time comparison: the token is as good as a password for
        // whoever can reach this loopback port.
        candidate.len() == token.len()
            && candidate
                .bytes()
                .zip(token.bytes())
                .fold(0u8, |difference, (candidate, expected)| {
                    difference | (candidate ^ expected)
                })
                == 0
    });
    if !authorized {
        let _ = write_activation_response(&mut stream, "rejected");
        return !sender.is_closed();
    }
    let queued = sender.send(()).is_ok();
    let _ = write_activation_response(&mut stream, if queued { "accepted" } else { "rejected" });
    queued
}

fn read_activation_token(stream: &TcpStream) -> Option<String> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let line = read_bounded_line(&mut reader).ok()?;
    let request: ActivationRequest = serde_json::from_str(&line).ok()?;
    (request.schema_version == ACTIVATION_SCHEMA_VERSION).then_some(request.token)
}

/// Reads one newline-terminated line, refusing to buffer more than a request
/// can legitimately take.
fn read_bounded_line(reader: &mut BufReader<TcpStream>) -> io::Result<String> {
    let mut line = String::new();
    let read = reader
        .take(MAX_ACTIVATION_LINE_BYTES)
        .read_line(&mut line)?;
    if read == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(line)
}

fn write_activation_response(stream: &mut TcpStream, status: &str) -> io::Result<()> {
    serde_json::to_writer(&mut *stream, &ActivationResponse::new(status))?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn write_endpoint(path: &Path, endpoint: &ShellEndpoint) -> io::Result<()> {
    let bytes = serde_json::to_vec(endpoint).map_err(io::Error::other)?;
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
        // The rename is what publishes the record; syncing the directory keeps
        // it there across a crash, which is exactly when it is read again.
        let _ = File::open(parent).and_then(|directory| directory.sync_all());
    }
    Ok(())
}

fn create_unique_private_temp(path: &Path) -> io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = ENDPOINT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!("{SHELL_ENDPOINT_FILE}.tmp.{pid}.{seq}"));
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
        "could not allocate unique shell endpoint temp file",
    ))
}

/// Puts `source` at `destination`, replacing any earlier record.
#[cfg(not(target_os = "windows"))]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

/// Windows `rename` refuses to replace an existing destination, so the record
/// from the previous run is removed first. A launch that reads the gap simply
/// sees no record yet and tries again.
#[cfg(target_os = "windows")]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::remove_file(destination) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(source, destination)
}

/// Opens `path` for reading and writing without truncating it: the lock file is
/// a token whose contents never matter, and recreating it would drop the lock.
fn open_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    open_private_with(options, path)
}

#[cfg_attr(not(unix), allow(unused_mut))]
fn open_private_with(mut options: OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // `mode` only applies to a file this call created; a record or lock
        // left by an older run keeps its own bits until this reset.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn new_token() -> String {
    format!("{}-{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Whether this launch should still defer to a running shell.
///
/// The escape hatch exists for development and for a harness that needs two
/// independent shells on one home; the product default is one window per home.
fn single_instance_enabled() -> bool {
    enabled_from(std::env::var("VIBEX_DESKTOP_SINGLE_INSTANCE").ok())
}

fn enabled_from(value: Option<String>) -> bool {
    match value {
        Some(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(home: &Path) -> DesktopRuntimeConfig {
        DesktopRuntimeConfig::isolated_test(home)
    }

    fn wait_for_activation(receiver: &mut tokio_mpsc::UnboundedReceiver<()>) -> bool {
        for _ in 0..200 {
            if receiver.try_recv().is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn the_first_launch_owns_the_home_and_the_next_one_defers() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let first = ShellClaim::claim(&config)
            .expect("take the shell lock")
            .expect("the home starts unowned");
        assert!(
            ShellClaim::claim(&config)
                .expect("probe the shell lock")
                .is_none(),
            "a second launch must not become a second window"
        );
        drop(first);
        assert!(
            ShellClaim::claim(&config)
                .expect("reclaim the shell lock")
                .is_some(),
            "the lock must be released when the shell exits"
        );
    }

    #[test]
    fn separate_homes_are_separate_shells() {
        let directory = tempfile::tempdir().unwrap();
        let preview = config(&directory.path().join("preview"));
        let stable = config(&directory.path().join("stable"));
        let _preview = ShellClaim::claim(&preview).unwrap().unwrap();
        let _stable = ShellClaim::claim(&stable).unwrap().unwrap();
    }

    #[test]
    fn a_second_launch_brings_the_first_shell_forward() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let mut primary = ShellClaim::claim(&config).unwrap().unwrap();
        let mut activations = primary.take_activations();

        assert_eq!(
            notify_with(directory.path(), 4, Duration::from_millis(20)),
            NotifyOutcome::Activated
        );
        assert!(
            wait_for_activation(&mut activations),
            "the live shell must be told to come forward"
        );
        assert_eq!(
            notify_with(directory.path(), 1, Duration::ZERO),
            NotifyOutcome::Activated,
            "a later launch is answered too"
        );
        assert!(wait_for_activation(&mut activations));
    }

    /// The listener answers before the workbench exists, so a launch during
    /// startup is queued rather than refused.
    #[test]
    fn an_activation_arriving_before_the_workbench_is_queued() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let mut primary = ShellClaim::claim(&config).unwrap().unwrap();
        assert_eq!(
            notify_with(directory.path(), 1, Duration::ZERO),
            NotifyOutcome::Activated
        );
        let mut activations = primary.take_activations();
        assert!(wait_for_activation(&mut activations));
    }

    #[test]
    fn a_request_without_the_token_never_reaches_the_shell() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let mut primary = ShellClaim::claim(&config).unwrap().unwrap();
        let mut activations = primary.take_activations();

        let record = directory.path().join(SHELL_ENDPOINT_FILE);
        let endpoint: ShellEndpoint =
            serde_json::from_str(&fs::read_to_string(record).unwrap()).unwrap();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
        let mut stream = TcpStream::connect_timeout(&address, ACTIVATION_TIMEOUT).unwrap();
        stream.set_read_timeout(Some(ACTIVATION_TIMEOUT)).unwrap();
        let request = ActivationRequest {
            schema_version: ACTIVATION_SCHEMA_VERSION.to_string(),
            token: "not the token".to_string(),
        };
        serde_json::to_writer(&mut stream, &request).unwrap();
        stream.write_all(b"\n").unwrap();
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).unwrap();
        assert!(answer.contains("rejected"), "answer was {answer:?}");
        assert!(
            !wait_for_activation(&mut activations),
            "an unauthenticated request must not move the window"
        );
    }

    #[test]
    fn a_stale_record_times_out_instead_of_hanging() {
        let directory = tempfile::tempdir().unwrap();
        // Bind a port and give it back: the record now names nobody, the way a
        // crashed shell leaves it.
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let endpoint = ShellEndpoint {
            schema_version: ENDPOINT_SCHEMA_VERSION.to_string(),
            application_id: "dev.vibex.desktop.test".to_string(),
            process_id: 0,
            port,
            token: new_token(),
            started_at_ms: 0,
        };
        write_endpoint(&directory.path().join(SHELL_ENDPOINT_FILE), &endpoint).unwrap();
        assert_eq!(
            notify_with(directory.path(), 2, Duration::from_millis(10)),
            NotifyOutcome::Unreachable
        );
        // A crashed shell released the lock with it, so the next launch is the
        // primary and simply replaces the record the dead listener left behind.
        assert!(
            matches!(
                claim_launch(&config(directory.path())),
                LaunchClaim::Primary(_)
            ),
            "a stale record must not stop the next launch from opening a window"
        );
    }

    #[test]
    fn a_launch_on_an_owned_home_attaches_and_the_record_is_private() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let LaunchClaim::Primary(_primary) = claim_launch(&config) else {
            panic!("the first launch must own the home");
        };
        assert!(
            matches!(claim_launch(&config), LaunchClaim::Attached),
            "the second launch must not open a window"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(directory.path().join(SHELL_ENDPOINT_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the activation token is a secret");
        }
    }

    #[test]
    fn the_escape_hatch_disables_the_claim() {
        assert!(enabled_from(None));
        assert!(enabled_from(Some("1".to_string())));
        for disabled in ["0", "false", "no", "off", " OFF "] {
            assert!(
                !enabled_from(Some(disabled.to_string())),
                "{disabled:?} must start an independent shell"
            );
        }
    }

    #[test]
    fn the_entry_point_claims_the_shell_before_it_opens_a_window() {
        let entry_point = include_str!("main.rs");
        let claim = entry_point
            .find("app::claim_workbench_launch()")
            .expect("the workbench launch must claim the shell");
        let open = entry_point
            .find("app::open_workbench_window(cx)")
            .expect("the workbench launch must open its window");
        assert!(
            claim < open,
            "a launch has to know whether it is the primary before it builds a window"
        );
        assert!(
            entry_point.contains("single_instance::install("),
            "the primary shell must keep its activation listener alive"
        );
        let attached = entry_point
            .find("LaunchClaim::Attached =>")
            .expect("the attached branch must exist");
        assert!(
            entry_point[attached..open].contains("return;"),
            "a launch that attached to the live shell must exit without a window"
        );
    }

    fn tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect()
    }

    #[test]
    fn idle_local_sockets_do_not_head_of_line_block_second_launch() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let mut primary = ShellClaim::claim(&config).unwrap().unwrap();
        let mut activations = primary.take_activations();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, primary.endpoint.port));

        // Open multiple idle TCP connections that never send a newline.
        let mut idle_sockets = Vec::new();
        for _ in 0..4 {
            let stream = TcpStream::connect_timeout(&addr, ACTIVATION_TIMEOUT).unwrap();
            idle_sockets.push(stream);
        }

        // A legitimate second launch must still succeed promptly rather than
        // waiting behind 4 * ACTIVATION_TIMEOUT.
        let started = std::time::Instant::now();
        assert_eq!(
            notify_with(directory.path(), 1, Duration::ZERO),
            NotifyOutcome::Activated
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "legitimate activation was delayed by idle sockets: {:?}",
            started.elapsed()
        );
        assert!(wait_for_activation(&mut activations));
        drop(idle_sockets);
    }

    #[test]
    fn dropping_shell_claim_shuts_down_listener_port_and_leaves_no_tmp_files() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        let claim = ShellClaim::claim(&config).unwrap().unwrap();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, claim.endpoint.port));
        assert!(
            tmp_entries(directory.path()).is_empty(),
            "endpoint write must leave zero temp files behind"
        );

        drop(claim);

        assert!(
            !directory.path().join(SHELL_ENDPOINT_FILE).exists(),
            "dropping primary claim must remove its endpoint record"
        );
        assert!(
            TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_err(),
            "listener port must be closed immediately after ShellClaim drops"
        );
        assert!(
            tmp_entries(directory.path()).is_empty(),
            "zero temp files may remain after ShellClaim drop"
        );
    }

    #[test]
    fn write_endpoint_failure_cleans_up_temp_files_and_releases_lock() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(directory.path());
        // Pre-create a directory at the endpoint path so replace_file fails.
        let blocker = directory.path().join(SHELL_ENDPOINT_FILE);
        fs::create_dir(&blocker).unwrap();

        let result = ShellClaim::claim(&config);
        assert!(
            result.is_err(),
            "claim must fail when endpoint file cannot be published"
        );
        assert!(
            tmp_entries(directory.path()).is_empty(),
            "failed write_endpoint must clean up its unique temp file"
        );

        // Removing the blocker must allow a fresh claim immediately (lock and
        // listener from the failed attempt were released cleanly).
        fs::remove_dir(&blocker).unwrap();
        let reclaimed = ShellClaim::claim(&config).unwrap();
        assert!(reclaimed.is_some());
        drop(reclaimed);
    }

    #[test]
    fn read_endpoint_bounds_size_and_rejects_symlinks_dirs_and_fifos() {
        let directory = tempfile::tempdir().unwrap();
        let endpoint_path = directory.path().join(SHELL_ENDPOINT_FILE);
        assert!(read_endpoint(&endpoint_path).unwrap().is_none());

        let valid = ShellEndpoint {
            schema_version: ENDPOINT_SCHEMA_VERSION.to_string(),
            application_id: "dev.vibex.desktop.test".to_string(),
            process_id: std::process::id(),
            port: 12345,
            token: new_token(),
            started_at_ms: 1,
        };
        write_endpoint(&endpoint_path, &valid).unwrap();
        assert_eq!(
            read_endpoint(&endpoint_path).unwrap().unwrap().token,
            valid.token
        );

        // Oversized (> 64 KiB) endpoint is rejected.
        let oversized = directory.path().join("oversized.json");
        let file = File::create(&oversized).unwrap();
        file.set_len((MAX_SHELL_ENDPOINT_BYTES as u64) + 1).unwrap();
        assert!(read_endpoint(&oversized).is_err());

        // Directory is rejected.
        let dir_endpoint = directory.path().join("endpoint-dir");
        fs::create_dir(&dir_endpoint).unwrap();
        assert!(read_endpoint(&dir_endpoint).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            use std::process::Command;

            let symlink_endpoint = directory.path().join("endpoint-link.json");
            symlink(&endpoint_path, &symlink_endpoint).unwrap();
            assert!(read_endpoint(&symlink_endpoint).is_err());

            let fifo_endpoint = directory.path().join("endpoint.fifo");
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo_endpoint)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(read_endpoint(&fifo_endpoint).is_err());
        }
    }

    #[test]
    fn dropping_shell_claim_never_unlinks_symlinks_directories_or_oversized_files() {
        // Directory replacement is never unlinked or failed on drop.
        {
            let directory = tempfile::tempdir().unwrap();
            let claim = ShellClaim::claim(&config(directory.path()))
                .unwrap()
                .unwrap();
            let endpoint_path = directory.path().join(SHELL_ENDPOINT_FILE);
            fs::remove_file(&endpoint_path).unwrap();
            fs::create_dir(&endpoint_path).unwrap();
            drop(claim);
            assert!(
                endpoint_path.is_dir(),
                "ShellClaim::drop must never remove a directory"
            );
        }

        // Oversized replacement file (> 64 KiB) is ignored safely and not unlinked.
        {
            let directory = tempfile::tempdir().unwrap();
            let claim = ShellClaim::claim(&config(directory.path()))
                .unwrap()
                .unwrap();
            let endpoint_path = directory.path().join(SHELL_ENDPOINT_FILE);
            let file = File::create(&endpoint_path).unwrap();
            file.set_len((MAX_SHELL_ENDPOINT_BYTES as u64) + 1).unwrap();
            drop(claim);
            assert!(
                endpoint_path.is_file(),
                "ShellClaim::drop must not unlink an oversized non-matching endpoint file"
            );
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            use std::process::Command;

            // Symlink pointing to a file containing the EXACT matching claim JSON must
            // neither unlink the symlink nor unlink its target.
            let directory = tempfile::tempdir().unwrap();
            let claim = ShellClaim::claim(&config(directory.path()))
                .unwrap()
                .unwrap();
            let endpoint_path = directory.path().join(SHELL_ENDPOINT_FILE);
            let copied_target = directory.path().join("referent.json");
            fs::copy(&endpoint_path, &copied_target).unwrap();
            fs::remove_file(&endpoint_path).unwrap();
            symlink(&copied_target, &endpoint_path).unwrap();

            drop(claim);

            let lstat = fs::symlink_metadata(&endpoint_path)
                .expect("symlink at endpoint_path must remain intact");
            assert!(lstat.file_type().is_symlink());
            assert!(
                copied_target.is_file(),
                "referent file must remain untouched"
            );

            // FIFO replacement must not hang or unlink on drop.
            let fifo_dir = tempfile::tempdir().unwrap();
            let fifo_claim = ShellClaim::claim(&config(fifo_dir.path()))
                .unwrap()
                .unwrap();
            let fifo_endpoint = fifo_dir.path().join(SHELL_ENDPOINT_FILE);
            fs::remove_file(&fifo_endpoint).unwrap();
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo_endpoint)
                    .status()
                    .unwrap()
                    .success()
            );
            drop(fifo_claim);
            assert!(
                fs::symlink_metadata(&fifo_endpoint).is_ok(),
                "FIFO at endpoint_path must not be unlinked"
            );
        }
    }
}
