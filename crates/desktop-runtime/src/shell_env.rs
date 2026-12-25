//! Cross-platform host shell environment and `PATH` capture for GUI and headless launches.
//!
//! When a desktop application is launched from Finder, Spotlight, a desktop
//! launcher, or a Windows shortcut, its inherited environment often omits
//! toolchains and native CLI settings configured in shell profiles (Homebrew,
//! nvm, fnm, Volta, mise, uv, Cargo, Scoop, pnpm, vendor-managed CLI
//! directories, custom `CODEX_HOME`/`CLAUDE_CONFIG_DIR`, API keys, or proxy
//! variables). Capturing a sanitized login-shell environment snapshot once at
//! startup lets Vibex discover user-installed Agent CLIs and read local native
//! credential hints without requiring manual configuration.

use std::collections::{BTreeMap, HashSet};
use std::env;
#[cfg(unix)]
use std::io::{self, Read as _};
#[cfg(unix)]
use std::os::unix::io::AsRawFd as _;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::{Arc, Condvar, Mutex};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
use command_group::{CommandGroup as _, GroupChild};
use tokio::sync::watch;
use vibex_core::ShellEnvSource;

#[cfg(unix)]
const SHELL_ENV_MARKER_START: &str = "__VIBEX_ENV_START__";
#[cfg(unix)]
const SHELL_ENV_MARKER_END: &str = "__VIBEX_ENV_END__";
#[cfg(unix)]
const SHELL_CAPTURE_TIMEOUT: Duration = Duration::from_secs(4);
#[cfg(unix)]
const SHELL_POST_EXIT_DRAIN_GRACE: Duration = Duration::from_millis(250);
#[cfg(unix)]
const SHELL_REAP_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(unix)]
const SHELL_REAP_POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(unix)]
const SHELL_STDOUT_POLL_INTERVAL_MS: libc::c_int = 15;
#[cfg(unix)]
const MAX_SHELL_ENV_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

const SESSION_NOISE_ENV_KEYS: &[&str] = &[
    "_",
    "SHLVL",
    "PWD",
    "OLDPWD",
    "PS1",
    "PS2",
    "PS3",
    "PS4",
    "PROMPT",
    "PROMPT_COMMAND",
    "RPROMPT",
    "ITERM_SESSION_ID",
    "TERM_SESSION_ID",
    "WINDOWID",
    "SECURITYSESSIONID",
    "__CF_USER_TEXT_ENCODING",
];

/// Sanitized snapshot of the user's host login shell environment and executable
/// search paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostShellEnvSnapshot {
    pub source: ShellEnvSource,
    pub search_paths: Vec<PathBuf>,
    pub vars: BTreeMap<String, String>,
}

impl HostShellEnvSnapshot {
    /// Builds a fallback snapshot directly from the current process environment.
    pub fn from_process_env() -> Self {
        let mut vars = BTreeMap::new();
        for (key, value) in env::vars() {
            if !is_noise_or_appimage_env_key(&key) {
                vars.insert(key, value);
            }
        }
        let search_paths = extract_search_paths_from_vars(&vars);
        Self {
            source: ShellEnvSource::FallbackProcessEnv,
            search_paths,
            vars,
        }
    }

    /// Looks up an environment variable in the captured snapshot.
    /// On Windows, falls back to ASCII case-insensitive matching.
    pub fn get(&self, key: &str) -> Option<&str> {
        if let Some(value) = self.vars.get(key) {
            return Some(value.as_str());
        }
        #[cfg(windows)]
        {
            self.vars
                .iter()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
                .map(|(_, value)| value.as_str())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// Returns `true` when `key` is present with a non-whitespace value.
    pub fn has_non_empty(&self, key: &str) -> bool {
        self.get(key)
            .map(str::trim)
            .is_some_and(|value| !value.is_empty())
    }
}

static HOST_SHELL_ENV_SNAPSHOT: OnceLock<RwLock<Option<HostShellEnvSnapshot>>> = OnceLock::new();
static HOST_SHELL_ENV_WATCH: OnceLock<watch::Sender<Option<HostShellEnvSnapshot>>> =
    OnceLock::new();

fn snapshot_lock() -> &'static RwLock<Option<HostShellEnvSnapshot>> {
    HOST_SHELL_ENV_SNAPSHOT.get_or_init(|| RwLock::new(None))
}

fn snapshot_watch() -> &'static watch::Sender<Option<HostShellEnvSnapshot>> {
    HOST_SHELL_ENV_WATCH.get_or_init(|| {
        let (tx, _rx) = watch::channel(None);
        tx
    })
}

fn read_cached_snapshot(
    lock: &RwLock<Option<HostShellEnvSnapshot>>,
) -> Option<HostShellEnvSnapshot> {
    lock.read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn write_cached_snapshot(
    lock: &RwLock<Option<HostShellEnvSnapshot>>,
    snapshot: HostShellEnvSnapshot,
) {
    *lock
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(snapshot);
}

fn store_host_shell_env_snapshot(snapshot: HostShellEnvSnapshot) {
    vibex_config_switch::set_host_shell_search_paths(snapshot.search_paths.clone());
    vibex_config_switch::set_host_shell_env_vars(snapshot.vars.clone());
    vibex_git::set_host_shell_env(snapshot.search_paths.clone(), snapshot.vars.clone());
    write_cached_snapshot(snapshot_lock(), snapshot.clone());
    let _ = snapshot_watch().send(Some(snapshot));
}

/// Returns the cached host shell environment snapshot if capture has completed,
/// or a fallback snapshot constructed from the current process environment.
pub fn host_shell_env_snapshot() -> HostShellEnvSnapshot {
    if let Some(snapshot) = read_cached_snapshot(snapshot_lock()) {
        return snapshot;
    }
    HostShellEnvSnapshot::from_process_env()
}

/// Waits up to `timeout` for the background host shell environment capture to
/// finish, returning the captured snapshot (or the current process fallback on
/// timeout or in unit tests).
pub async fn wait_for_host_shell_env_snapshot(timeout: Duration) -> HostShellEnvSnapshot {
    if let Some(snapshot) = read_cached_snapshot(snapshot_lock()) {
        return snapshot;
    }
    if cfg!(test) {
        return HostShellEnvSnapshot::from_process_env();
    }
    let mut rx = snapshot_watch().subscribe();
    if let Some(snapshot) = rx.borrow().clone() {
        return snapshot;
    }
    let _ = tokio::time::timeout(timeout, async move {
        while rx.borrow().is_none() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
    host_shell_env_snapshot()
}

/// Captures the host shell environment snapshot, stores it globally, and
/// registers executable search paths with `vibex-config-switch`.
pub fn capture_and_register_host_shell_env(headless: bool) -> HostShellEnvSnapshot {
    let snapshot = capture_host_shell_env_snapshot(headless);
    store_host_shell_env_snapshot(snapshot.clone());
    snapshot
}

/// Captures host executable search directories and registers them with
/// `vibex_config_switch::set_host_shell_search_paths`.
pub fn capture_and_register_host_shell_search_paths(headless: bool) -> Vec<PathBuf> {
    capture_and_register_host_shell_env(headless).search_paths
}

/// Triggers a one-time background login-shell environment capture so GUI
/// launches discover user-installed Agent CLIs and native env configuration
/// without blocking startup.
pub fn ensure_host_shell_search_paths_captured_async(headless: bool) {
    static CAPTURED: std::sync::Once = std::sync::Once::new();
    CAPTURED.call_once(|| {
        if cfg!(test) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("vibex-shell-env-probe".to_string())
            .spawn(move || {
                let _ = capture_and_register_host_shell_env(headless);
            });
    });
}

/// Captures host shell environment and search paths without mutating global
/// state.
pub fn capture_host_shell_env_snapshot(headless: bool) -> HostShellEnvSnapshot {
    #[cfg(unix)]
    {
        capture_unix_shell_env(headless)
    }
    #[cfg(windows)]
    {
        let _ = headless;
        capture_windows_shell_env()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = headless;
        HostShellEnvSnapshot::from_process_env()
    }
}

/// Captures host executable search directories without mutating process state.
pub fn capture_host_shell_search_paths(headless: bool) -> Vec<PathBuf> {
    capture_host_shell_env_snapshot(headless).search_paths
}

fn is_noise_or_appimage_env_key(key: &str) -> bool {
    if key.is_empty() || SESSION_NOISE_ENV_KEYS.contains(&key) {
        return true;
    }
    if env::var_os("APPIMAGE").is_some()
        && matches!(key, "APPDIR" | "APPIMAGE" | "OWD" | "LD_LIBRARY_PATH")
    {
        return true;
    }
    false
}

fn extract_search_paths_from_vars(vars: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut collected = Vec::new();
    let mut seen = HashSet::new();
    if let Some(raw_path) = vars.get("PATH").or_else(|| {
        vars.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value)
    }) {
        extend_unique_paths(&mut collected, &mut seen, raw_path);
    }
    collected
}

fn extend_unique_paths(collected: &mut Vec<PathBuf>, seen: &mut HashSet<String>, raw_path: &str) {
    let appdir = env::var_os("APPDIR").map(PathBuf::from);
    for dir in env::split_paths(raw_path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if let Some(appdir_root) = appdir.as_ref()
            && dir.starts_with(appdir_root)
        {
            continue;
        }
        let dedup_key = if cfg!(windows) {
            dir.to_string_lossy().to_ascii_lowercase()
        } else {
            dir.to_string_lossy().into_owned()
        };
        if seen.insert(dedup_key) {
            collected.push(dir);
        }
    }
}

#[cfg(unix)]
fn capture_unix_shell_env(headless: bool) -> HostShellEnvSnapshot {
    let shell = env::var("SHELL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && Path::new(value).is_file())
        .unwrap_or_else(|| "/bin/sh".to_string());

    let mut merged_vars = BTreeMap::new();
    let mut search_paths = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut captured_from_login_shell = false;

    // Always try a non-interactive login shell first: it never blocks on
    // interactive prompt frameworks or TTY reads.
    if let Some(probe_vars) = run_shell_env_probe(&shell, &["-l", "-c"]) {
        captured_from_login_shell = true;
        if let Some(raw_path) = probe_vars.get("PATH") {
            extend_unique_paths(&mut search_paths, &mut seen_paths, raw_path);
        }
        merged_vars.extend(probe_vars);
    }

    // In desktop GUI mode, some shells only populate nvm/fnm/volta/brew or
    // exported tokens in interactive rc files (`.zshrc` / `.bashrc`). Run an
    // interactive login probe with stdin detached and a strict timeout when
    // not running headless.
    let skip_interactive = headless
        || env::var("VIBEX_HEADLESS")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if !skip_interactive
        && is_interactive_shell_candidate(&shell)
        && let Some(probe_vars) = run_shell_env_probe(&shell, &["-i", "-l", "-c"])
    {
        captured_from_login_shell = true;
        if let Some(raw_path) = probe_vars.get("PATH") {
            extend_unique_paths(&mut search_paths, &mut seen_paths, raw_path);
        }
        merged_vars.extend(probe_vars);
    }

    if !captured_from_login_shell {
        return HostShellEnvSnapshot::from_process_env();
    }

    // Ensure current process PATH entries are retained as a lower-priority tail
    // in case the parent environment injected custom bins.
    if let Some(process_path) = env::var_os("PATH") {
        extend_unique_paths(
            &mut search_paths,
            &mut seen_paths,
            &process_path.to_string_lossy(),
        );
    }

    if let Ok(joined) = env::join_paths(&search_paths) {
        merged_vars.insert("PATH".to_string(), joined.to_string_lossy().into_owned());
    }

    HostShellEnvSnapshot {
        source: ShellEnvSource::LoginShell,
        search_paths,
        vars: merged_vars,
    }
}

#[cfg(unix)]
fn is_interactive_shell_candidate(shell: &str) -> bool {
    let name = Path::new(shell)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    matches!(name, "zsh" | "bash" | "fish" | "ksh" | "mksh")
}

#[cfg(unix)]
struct StdoutDrainState {
    buf: Vec<u8>,
    payload_start: Option<usize>,
    saw_end_marker: bool,
    eof: bool,
}

#[cfg(unix)]
impl StdoutDrainState {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            payload_start: None,
            saw_end_marker: false,
            eof: false,
        }
    }

    /// Appends up to `max_bytes` total buffered bytes while incrementally
    /// detecting `SHELL_ENV_MARKER_START` followed by `SHELL_ENV_MARKER_END`.
    /// Returns `true` on the transition where `saw_end_marker` becomes `true`.
    fn push_chunk(&mut self, chunk: &[u8], max_bytes: usize) -> bool {
        let prev_len = self.buf.len();
        let remaining = max_bytes.saturating_sub(prev_len);
        let to_copy = chunk.len().min(remaining);
        if to_copy == 0 {
            return false;
        }
        self.buf.extend_from_slice(&chunk[..to_copy]);
        if self.saw_end_marker {
            return false;
        }

        let start_marker = SHELL_ENV_MARKER_START.as_bytes();
        if self.payload_start.is_none() {
            let search_from = prev_len.saturating_sub(start_marker.len().saturating_sub(1));
            if let Some(rel) = find_subslice(&self.buf[search_from..], start_marker) {
                self.payload_start = Some(search_from + rel + start_marker.len());
            }
        }

        if let Some(payload_start) = self.payload_start {
            let end_marker = SHELL_ENV_MARKER_END.as_bytes();
            let search_from = prev_len
                .saturating_sub(end_marker.len().saturating_sub(1))
                .max(payload_start);
            if find_subslice(&self.buf[search_from..], end_marker).is_some() {
                self.saw_end_marker = true;
                return true;
            }
        }

        false
    }
}

#[cfg(unix)]
fn build_shell_env_probe_command(shell: &str, flags: &[&str]) -> Command {
    let script =
        format!("printf '{SHELL_ENV_MARKER_START}'; env -0; printf '{SHELL_ENV_MARKER_END}'");

    let mut command = Command::new(shell);
    command
        .args(flags)
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("TERM", "dumb");

    // Strip AppImage mount-local paths and launcher markers so the login shell
    // does not inherit AppImage loader overrides (`LD_LIBRARY_PATH`,
    // `XDG_DATA_DIRS`, `QT_PLUGIN_PATH`, `PYTHONHOME`, etc.) when launched
    // from a Linux AppImage bundle.
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    let sanitized_by_appdir = cfg!(target_os = "linux")
        && env::var_os("APPDIR")
            .map(PathBuf::from)
            .is_some_and(|dir| dir.is_absolute());
    if !sanitized_by_appdir && env::var_os("APPIMAGE").is_some() {
        for key in ["APPDIR", "APPIMAGE", "OWD", "LD_LIBRARY_PATH"] {
            command.env_remove(key);
        }
    }

    command
}

#[cfg(unix)]
fn run_shell_env_probe(shell: &str, flags: &[&str]) -> Option<BTreeMap<String, String>> {
    let command = build_shell_env_probe_command(shell, flags);
    run_shell_env_probe_command(command, SHELL_CAPTURE_TIMEOUT, SHELL_POST_EXIT_DRAIN_GRACE)
}

#[cfg(unix)]
fn run_shell_env_probe_command(
    mut command: Command,
    timeout: Duration,
    post_exit_drain_grace: Duration,
) -> Option<BTreeMap<String, String>> {
    let mut child = command.group_spawn().ok()?;
    let pgid = libc::pid_t::try_from(child.id()).ok();
    let Some(stdout) = child.inner().stdout.take() else {
        kill_and_reap_process_group(&mut child, pgid);
        return None;
    };

    let drain_state = Arc::new((Mutex::new(StdoutDrainState::new()), Condvar::new()));
    let stop_reader = Arc::new(AtomicBool::new(false));
    let reader_state = Arc::clone(&drain_state);
    let reader_stop = Arc::clone(&stop_reader);
    let Ok(reader_handle) = std::thread::Builder::new()
        .name("vibex-shell-env-stdout".to_string())
        .spawn(move || {
            drain_stdout_bounded(
                stdout,
                reader_state,
                reader_stop,
                MAX_SHELL_ENV_OUTPUT_BYTES,
            );
        })
    else {
        kill_and_reap_process_group(&mut child, pgid);
        return None;
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    kill_and_reap_process_group(&mut child, pgid);
                    stop_reader.store(true, Ordering::Release);
                    let _ = reader_handle.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(15).min(remaining));
            }
            Err(_) => {
                kill_and_reap_process_group(&mut child, pgid);
                stop_reader.store(true, Ordering::Release);
                let _ = reader_handle.join();
                return None;
            }
        }
    }

    let (lock, cvar) = &*drain_state;
    let drain_deadline = Instant::now() + post_exit_drain_grace;
    let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while !guard.eof && !guard.saw_end_marker {
        let remaining = drain_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (next_guard, wait_result) = cvar
            .wait_timeout(guard, remaining)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard = next_guard;
        if wait_result.timed_out() {
            break;
        }
    }
    stop_reader.store(true, Ordering::Release);
    let captured = std::mem::take(&mut guard.buf);
    drop(guard);
    let _ = reader_handle.join();

    parse_marked_nul_env(&captured)
}

#[cfg(unix)]
fn drain_stdout_bounded(
    mut stdout: std::process::ChildStdout,
    drain_state: Arc<(Mutex<StdoutDrainState>, Condvar)>,
    stop: Arc<AtomicBool>,
    max_bytes: usize,
) {
    let (lock, cvar) = &*drain_state;
    let fd = stdout.as_raw_fd();
    let mut chunk = [0_u8; 8 * 1024];

    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }

        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pollfd` points to one valid stack-allocated descriptor entry.
        let ready = unsafe { libc::poll(&mut pollfd, 1, SHELL_STDOUT_POLL_INTERVAL_MS) };
        if ready == 0 {
            continue;
        }
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.eof = true;
            cvar.notify_all();
            break;
        }

        if pollfd.revents & libc::POLLNVAL != 0 {
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.eof = true;
            cvar.notify_all();
            break;
        }

        if pollfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
            continue;
        }

        match stdout.read(&mut chunk) {
            Ok(0) => {
                let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.eof = true;
                cvar.notify_all();
                break;
            }
            Ok(read) => {
                let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if guard.push_chunk(&chunk[..read], max_bytes) {
                    cvar.notify_all();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.eof = true;
                cvar.notify_all();
                break;
            }
        }
    }
}

#[cfg(unix)]
fn kill_and_reap_process_group(child: &mut GroupChild, pgid: Option<libc::pid_t>) {
    let _ = child.kill();
    let _ = child.wait();
    if let Some(pgid) = pgid {
        let deadline = Instant::now() + SHELL_REAP_TIMEOUT;
        while Instant::now() < deadline {
            // SAFETY: signal 0 only checks whether any process in `-pgid` still exists.
            let alive = unsafe { libc::kill(-pgid, 0) } == 0
                || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
            if !alive {
                break;
            }
            std::thread::sleep(SHELL_REAP_POLL_INTERVAL);
        }
    }
}

#[cfg(unix)]
fn parse_marked_nul_env(stdout: &[u8]) -> Option<BTreeMap<String, String>> {
    let start_marker = SHELL_ENV_MARKER_START.as_bytes();
    let end_marker = SHELL_ENV_MARKER_END.as_bytes();
    let start_pos = find_subslice(stdout, start_marker)? + start_marker.len();
    let remainder = &stdout[start_pos..];
    let end_pos = find_subslice(remainder, end_marker)?;
    let payload = &remainder[..end_pos];

    let mut vars = BTreeMap::new();
    for entry in payload.split(|byte| *byte == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(eq_pos) = entry.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let key = String::from_utf8_lossy(&entry[..eq_pos]).into_owned();
        if is_noise_or_appimage_env_key(&key) {
            continue;
        }
        let value = String::from_utf8_lossy(&entry[eq_pos + 1..]).into_owned();
        vars.insert(key, value);
    }

    (!vars.is_empty()).then_some(vars)
}

#[cfg(unix)]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(windows)]
fn capture_windows_shell_env() -> HostShellEnvSnapshot {
    let mut vars = BTreeMap::new();
    for (key, value) in env::vars() {
        if !is_noise_or_appimage_env_key(&key) {
            vars.insert(key, value);
        }
    }

    let mut collected = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |dir: PathBuf| {
        if dir.as_os_str().is_empty() {
            return;
        }
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            collected.push(dir);
        }
    };

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            push(dir);
        }
    }
    if let Some(appdata) = env::var_os("APPDATA").map(PathBuf::from) {
        push(appdata.join("npm"));
        push(appdata.join("pnpm"));
    }
    if let Some(local_appdata) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        push(local_appdata.join("pnpm"));
        push(local_appdata.join("Volta").join("bin"));
    }
    if let Some(home) = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
    {
        push(home.join(".cargo").join("bin"));
        push(home.join("scoop").join("shims"));
        push(home.join(".local").join("bin"));
        push(home.join(".claude").join("local"));
        push(home.join(".opencode").join("bin"));
        push(home.join(".gemini").join("antigravity-cli").join("bin"));
    }
    if let Some(program_files) = env::var_os("ProgramFiles").map(PathBuf::from) {
        push(program_files.join("Git").join("cmd"));
        push(program_files.join("Git").join("usr").join("bin"));
    }

    if let Ok(joined) = env::join_paths(&collected) {
        vars.insert("PATH".to_string(), joined.to_string_lossy().into_owned());
    }

    HostShellEnvSnapshot {
        source: ShellEnvSource::LoginShell,
        search_paths: collected,
        vars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn parse_marked_nul_env_ignores_banner_noise_and_strips_session_vars() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"Welcome to zsh!\n");
        raw.extend_from_slice(SHELL_ENV_MARKER_START.as_bytes());
        raw.extend_from_slice(b"PATH=/opt/homebrew/bin:/usr/local/bin\0");
        raw.extend_from_slice(b"ANTHROPIC_BASE_URL=https://gateway.example.com\0");
        raw.extend_from_slice(b"SHLVL=3\0");
        raw.extend_from_slice(b"PWD=/tmp/noisy\0");
        raw.extend_from_slice(b"_=/usr/bin/env\0");
        raw.extend_from_slice(b"MULTILINE=line1\nline2\0");
        raw.extend_from_slice(SHELL_ENV_MARKER_END.as_bytes());
        raw.extend_from_slice(b"\nbye\n");

        let vars = parse_marked_nul_env(&raw).expect("valid marked env payload");
        assert_eq!(
            vars.get("PATH").map(String::as_str),
            Some("/opt/homebrew/bin:/usr/local/bin")
        );
        assert_eq!(
            vars.get("ANTHROPIC_BASE_URL").map(String::as_str),
            Some("https://gateway.example.com")
        );
        assert_eq!(
            vars.get("MULTILINE").map(String::as_str),
            Some("line1\nline2")
        );
        assert!(!vars.contains_key("SHLVL"));
        assert!(!vars.contains_key("PWD"));
        assert!(!vars.contains_key("_"));
        assert_eq!(parse_marked_nul_env(b"no markers here"), None);
    }

    #[test]
    fn extend_unique_paths_deduplicates_preserving_order() {
        let mut collected = Vec::new();
        let mut seen = HashSet::new();
        let raw = if cfg!(windows) {
            r"C:\Tools\bin;C:\Cargo\bin;c:\tools\bin;"
        } else {
            "/opt/homebrew/bin:/usr/local/bin:/opt/homebrew/bin:"
        };
        extend_unique_paths(&mut collected, &mut seen, raw);
        assert_eq!(collected.len(), 2);
    }

    #[test]
    fn fallback_snapshot_tags_fallback_source() {
        let snapshot = HostShellEnvSnapshot::from_process_env();
        assert_eq!(snapshot.source, ShellEnvSource::FallbackProcessEnv);
    }

    #[test]
    fn snapshot_lock_helpers_recover_from_poison() {
        let lock = std::sync::Arc::new(RwLock::new(None));
        let poison = std::sync::Arc::clone(&lock);
        let _ = std::thread::spawn(move || {
            let _guard = poison.write().unwrap();
            panic!("poison shell env snapshot lock");
        })
        .join();
        assert!(lock.is_poisoned());

        let snapshot = HostShellEnvSnapshot::from_process_env();
        write_cached_snapshot(&lock, snapshot.clone());
        assert_eq!(read_cached_snapshot(&lock), Some(snapshot));
    }

    #[cfg(unix)]
    struct PidCleanupGuard(Option<libc::pid_t>);

    #[cfg(unix)]
    impl Drop for PidCleanupGuard {
        fn drop(&mut self) {
            if let Some(pid) = self.0.take() {
                // SAFETY: terminating our own test helper grandchild on cleanup.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    #[cfg(unix)]
    fn unix_pid_is_gone_or_zombie(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only probes whether `pid` exists.
        if unsafe { libc::kill(pid, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Ok(stat) => stat
                    .rsplit_once(") ")
                    .and_then(|(_, rest)| rest.chars().next())
                    .is_some_and(|state| matches!(state, 'Z' | 'X')),
                Err(_) => false,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    #[cfg(unix)]
    #[test]
    fn stdout_drain_state_detects_split_markers_and_caps_buffer() {
        let mut payload = Vec::new();
        payload.extend_from_slice(b"banner\n");
        payload.extend_from_slice(SHELL_ENV_MARKER_START.as_bytes());
        payload.extend_from_slice(b"KEY=VALUE\0");
        payload.extend_from_slice(SHELL_ENV_MARKER_END.as_bytes());
        payload.extend_from_slice(b"trailing");

        let mut state = StdoutDrainState::new();
        let mut saw_transition = false;
        for chunk in payload.chunks(3) {
            if state.push_chunk(chunk, 1024) {
                saw_transition = true;
            }
        }
        assert!(saw_transition);
        assert!(state.saw_end_marker);
        let parsed = parse_marked_nul_env(&state.buf).expect("split markers should parse");
        assert_eq!(parsed.get("KEY").map(String::as_str), Some("VALUE"));

        let mut capped = StdoutDrainState::new();
        capped.push_chunk(&[b'a'; 128], 64);
        assert_eq!(capped.buf.len(), 64);
    }

    #[cfg(unix)]
    #[test]
    fn shell_env_probe_drains_large_environment_exceeding_os_pipe_buffer() {
        let mut command = build_shell_env_probe_command("/bin/sh", &["-c"]);
        let value_chunk = "v".repeat(24 * 1024);
        // 8 * 24 KiB = 192 KiB, well above Linux/macOS 16-64 KiB pipe buffers.
        for index in 0..8 {
            command.env(format!("VIBEX_LARGE_ENV_{index}"), &value_chunk);
        }

        let started = Instant::now();
        let vars = run_shell_env_probe_command(
            command,
            Duration::from_secs(4),
            SHELL_POST_EXIT_DRAIN_GRACE,
        )
        .expect("large environment should not deadlock pipe");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "large environment probe took too long: {:?}",
            started.elapsed()
        );
        for index in 0..8 {
            let key = format!("VIBEX_LARGE_ENV_{index}");
            assert_eq!(
                vars.get(&key).map(String::as_str),
                Some(value_chunk.as_str()),
                "missing or truncated {key}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn shell_env_probe_returns_promptly_when_background_grandchild_holds_stdout() {
        let temp_dir = tempfile::tempdir().unwrap();
        let pid_file = temp_dir.path().join("bg.pid");
        let pid_file_str = pid_file.to_string_lossy().replace('\'', "'\\''");
        let script = format!(
            "sleep 30 <&- >&1 & echo $! > '{pid_file_str}'; \
             printf '{SHELL_ENV_MARKER_START}'; env -0; printf '{SHELL_ENV_MARKER_END}'"
        );

        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("VIBEX_BG_DAEMON_SENTINEL", "captured_without_hang");

        let started = Instant::now();
        let vars = run_shell_env_probe_command(
            command,
            Duration::from_secs(4),
            SHELL_POST_EXIT_DRAIN_GRACE,
        );
        let elapsed = started.elapsed();

        let bg_pid = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|raw| raw.trim().parse::<libc::pid_t>().ok());
        let _cleanup = PidCleanupGuard(bg_pid);

        let vars = vars.expect("probe should parse markers even while daemon holds stdout");
        assert_eq!(
            vars.get("VIBEX_BG_DAEMON_SENTINEL").map(String::as_str),
            Some("captured_without_hang")
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "probe hung waiting on background grandchild stdout: {elapsed:?}"
        );

        // Also verify post-exit drain grace bounds exit when no end marker was emitted.
        let pid_file_no_marker = temp_dir.path().join("bg-nomarker.pid");
        let pid_file_no_marker_str = pid_file_no_marker.to_string_lossy().replace('\'', "'\\''");
        let script_no_marker =
            format!("sleep 30 <&- >&1 & echo $! > '{pid_file_no_marker_str}'; exit 0");
        let mut command_no_marker = Command::new("/bin/sh");
        command_no_marker
            .args(["-c", &script_no_marker])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let started_no_marker = Instant::now();
        let result_no_marker = run_shell_env_probe_command(
            command_no_marker,
            Duration::from_secs(4),
            Duration::from_millis(120),
        );
        let elapsed_no_marker = started_no_marker.elapsed();

        let bg_pid_no_marker = std::fs::read_to_string(&pid_file_no_marker)
            .ok()
            .and_then(|raw| raw.trim().parse::<libc::pid_t>().ok());
        let _cleanup_no_marker = PidCleanupGuard(bg_pid_no_marker);

        assert!(result_no_marker.is_none());
        assert!(
            elapsed_no_marker < Duration::from_secs(2),
            "post-exit drain grace failed to bound open stdout: {elapsed_no_marker:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn shell_env_probe_timeout_kills_entire_process_group() {
        let temp_dir = tempfile::tempdir().unwrap();
        let pid_file = temp_dir.path().join("grandchild.pid");
        let pid_file_str = pid_file.to_string_lossy().replace('\'', "'\\''");
        let script = format!("sleep 30 <&- & echo $! > '{pid_file_str}'; wait");

        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let started = Instant::now();
        let result = run_shell_env_probe_command(
            command,
            Duration::from_millis(350),
            SHELL_POST_EXIT_DRAIN_GRACE,
        );
        let elapsed = started.elapsed();

        assert!(result.is_none(), "timed-out probe must return None");
        assert!(
            elapsed < Duration::from_secs(2),
            "timed-out probe took too long to kill and reap: {elapsed:?}"
        );

        let grandchild_pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .expect("grandchild pid file should have been written before timeout")
            .trim()
            .parse()
            .expect("valid grandchild pid");
        let _cleanup = PidCleanupGuard(Some(grandchild_pid));

        let wait_deadline = Instant::now() + Duration::from_secs(1);
        let mut gone = false;
        while Instant::now() < wait_deadline {
            if unix_pid_is_gone_or_zombie(grandchild_pid) {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            gone,
            "grandchild {grandchild_pid} survived process-group timeout kill"
        );
    }
}
