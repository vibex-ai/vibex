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
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use tokio::sync::watch;
use vibex_core::ShellEnvSource;

#[cfg(unix)]
const SHELL_ENV_MARKER_START: &str = "__VIBEX_ENV_START__";
#[cfg(unix)]
const SHELL_ENV_MARKER_END: &str = "__VIBEX_ENV_END__";
#[cfg(unix)]
const SHELL_CAPTURE_TIMEOUT: Duration = Duration::from_secs(4);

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

fn store_host_shell_env_snapshot(snapshot: HostShellEnvSnapshot) {
    vibex_config_switch::set_host_shell_search_paths(snapshot.search_paths.clone());
    vibex_config_switch::set_host_shell_env_vars(snapshot.vars.clone());
    vibex_git::set_host_shell_env(snapshot.search_paths.clone(), snapshot.vars.clone());
    if let Ok(mut guard) = snapshot_lock().write() {
        *guard = Some(snapshot.clone());
    }
    let _ = snapshot_watch().send(Some(snapshot));
}

/// Returns the cached host shell environment snapshot if capture has completed,
/// or a fallback snapshot constructed from the current process environment.
pub fn host_shell_env_snapshot() -> HostShellEnvSnapshot {
    if let Ok(guard) = snapshot_lock().read()
        && let Some(snapshot) = guard.as_ref()
    {
        return snapshot.clone();
    }
    HostShellEnvSnapshot::from_process_env()
}

/// Waits up to `timeout` for the background host shell environment capture to
/// finish, returning the captured snapshot (or the current process fallback on
/// timeout or in unit tests).
pub async fn wait_for_host_shell_env_snapshot(timeout: Duration) -> HostShellEnvSnapshot {
    if let Ok(guard) = snapshot_lock().read()
        && let Some(snapshot) = guard.as_ref()
    {
        return snapshot.clone();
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
fn run_shell_env_probe(shell: &str, flags: &[&str]) -> Option<BTreeMap<String, String>> {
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

    // Strip AppImage variables so the login shell does not inherit AppImage
    // loader overrides when launched from a Linux AppImage bundle.
    for key in ["APPDIR", "APPIMAGE", "OWD", "LD_LIBRARY_PATH"] {
        if env::var_os("APPIMAGE").is_some() {
            command.env_remove(key);
        }
    }

    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + SHELL_CAPTURE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }

    let output = child.wait_with_output().ok()?;
    parse_marked_nul_env(&output.stdout)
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
}
